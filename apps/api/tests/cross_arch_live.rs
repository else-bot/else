//! A computer restored on a host of another CPU architecture, recovered
//! with real Microsandbox VMs. Needs `ELSE_LIVE_VM=1` and Docker, which
//! fetches the image built for the other architecture; nothing of that
//! architecture runs, so no emulation is involved.

mod common;

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use common::TestApp;
use else_api::computers::runtime::{Msb, host_arch};
use else_api::computers::{Acquire, ComputerConfig, ComputerManager, ComputerRuntime, Spec};
use uuid::Uuid;

/// `python:3.12-slim`, a multi-arch index, as a pinned computer image is.
const INDEX: &str = "docker.io/library/python@sha256:5b5fe805d367f8f5a359ded6ab2652b7f9a206453ee6ee789c0045ba6ec15016";

fn live() -> bool {
    std::env::var("ELSE_LIVE_VM").as_deref() == Ok("1")
}

fn run(program: &str, args: &[&str], msb_home: Option<&Path>) {
    let mut command = std::process::Command::new(program);
    command.args(args);
    if let Some(home) = msb_home {
        command.env("MSB_HOME", home);
    }
    let out = command.output().unwrap();
    assert!(
        out.status.success(),
        "{program} {args:?}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
}

fn sha256(path: &Path) -> String {
    use sha2::Digest;
    hex::encode(sha2::Sha256::digest(std::fs::read(path).unwrap()))
}

fn config() -> ComputerConfig {
    ComputerConfig {
        image: INDEX.into(),
        idle_after: Duration::ZERO,
        max_cpus: 2,
        max_memory_mib: 2 * (2048 + 256),
        ..ComputerConfig::default()
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_computer_from_another_architecture_moves_to_this_one_from_its_disk() {
    if !live()
        || std::process::Command::new("docker")
            .arg("version")
            .output()
            .is_err()
    {
        eprintln!("SKIPPED: set ELSE_LIVE_VM=1, with Docker installed, to boot real VMs");
        return;
    }
    let foreign = match host_arch() {
        "amd64" => "arm64",
        _ => "amd64",
    };
    let dir = tempfile::tempdir().unwrap();
    let image_tar = dir.path().join("foreign.tar");
    let platform = format!("linux/{foreign}");
    run(
        "docker",
        &["pull", "-q", "--platform", &platform, INDEX],
        None,
    );
    let tar = image_tar.to_str().unwrap();
    run(
        "docker",
        &["save", "--platform", &platform, "-o", tar, INDEX],
        None,
    );

    // The old host: its image cache holds the index built for `foreign`.
    let old_dir = dir.path().join("old");
    let old = Arc::new(Msb::detect(&old_dir, None).expect("msb installed"));
    run(
        "msb",
        &["load", "--quiet", "-i", tar, "-t", INDEX],
        Some(&old_dir.join("microsandbox")),
    );
    let app = TestApp::installed().await;
    let bot: Uuid = app.create_bot("Moved").await.parse().unwrap();
    let manager = ComputerManager::new(app.db.pool.clone(), old.clone(), config());
    manager.reconcile_startup().await.unwrap();
    let (lease, name) = match manager.acquire(bot, "turn:seed").await.unwrap() {
        Acquire::Ready {
            lease_id,
            runtime_name,
            ..
        } => (lease_id, runtime_name),
        other => panic!("not ready: {other:?}"),
    };
    let seed = dir.path().join("seed");
    std::fs::create_dir_all(seed.join("elsebot/notes")).unwrap();
    std::fs::write(seed.join("elsebot/notes/todo.txt"), "carried over\n").unwrap();
    run(
        "msb",
        &[
            "copy",
            "--quiet",
            seed.join("elsebot").to_str().unwrap(),
            &format!("{name}:/home/elsebot"),
        ],
        Some(&old_dir.join("microsandbox")),
    );
    manager.release(lease).await.unwrap();
    drop(manager);
    old.stop(&name).await.unwrap();
    let archive = dir.path().join("computer.msb");
    old.export_disk(&name, &archive, true).await.unwrap();
    assert_eq!(
        else_api::backup::restore::archive_arch(&archive)
            .unwrap()
            .as_deref(),
        Some(foreign)
    );

    // The new host restores the disk, which brings the foreign image with it.
    let new_dir = dir.path().join("new");
    let new = Arc::new(Msb::detect(&new_dir, None).unwrap());
    let spec = Spec {
        name: name.clone(),
        image: INDEX.into(),
        cpus: 1,
        memory_mib: 1024,
        max_cpus: 1,
        max_memory_mib: 1024,
        network: "public".into(),
        ports: Vec::new(),
        files: Vec::new(),
        mounts: Vec::new(),
        disk: None,
        disk_bytes: None,
    };
    new.restore_disk(&archive, &spec).await.unwrap();
    new.start(&name).await.unwrap();
    let broken = new
        .exec(&name, "/bin/sh", &["-c", "true"], Duration::from_secs(60))
        .await;
    assert!(
        broken
            .as_ref()
            .is_err_and(|e| e.to_string().contains("Exec format error"))
            || broken.as_ref().is_ok_and(|o| o.status != Some(0)),
        "the restored computer's programs do not run here: {broken:?}"
    );
    new.stop(&name).await.unwrap();
    let (disk, _) = new.root_disk(&name).await.unwrap();
    let before = sha256(&disk);
    let mut conn = app.db.pool.acquire().await.unwrap();
    else_api::computers::restore_passive(&mut conn, &[bot])
        .await
        .unwrap();
    drop(conn);

    let manager = ComputerManager::new(app.db.pool.clone(), new.clone(), config());
    manager.reconcile_startup().await.unwrap();
    let report = manager.upgrade_from_disk(bot, None, None).await.unwrap();
    assert_eq!(
        (report.from_runtime_name.as_str(), report.to_image.as_str()),
        (name.as_str(), INDEX)
    );
    let lease = match manager.acquire(bot, "turn:after").await.unwrap() {
        Acquire::Ready {
            lease_id,
            runtime_name,
            ..
        } => {
            assert_eq!(runtime_name, report.to_runtime_name);
            lease_id
        }
        other => panic!("not ready: {other:?}"),
    };
    let out = manager
        .exec(
            lease,
            "sh",
            &["-c", "cat /home/elsebot/notes/todo.txt; uname -m"],
            Duration::from_secs(60),
        )
        .await
        .unwrap();
    assert_eq!(
        (out.status, out.stdout.as_str()),
        (
            Some(0),
            format!("carried over\n{}\n", std::env::consts::ARCH).as_str()
        )
    );
    manager.release(lease).await.unwrap();
    assert_eq!(sha256(&disk), before, "the old disk is never written");
    let names: Vec<PathBuf> = std::fs::read_dir(new_dir.join("microsandbox/sandboxes"))
        .unwrap()
        .map(|e| e.unwrap().file_name().into())
        .collect();
    assert!(
        names.contains(&PathBuf::from(&name)),
        "the old computer is kept: {names:?}"
    );
    assert!(
        !names
            .iter()
            .any(|n| n.to_string_lossy().ends_with("-reader")),
        "the reader is removed: {names:?}"
    );
}
