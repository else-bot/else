mod common;

use std::sync::Arc;
use std::time::{Duration, Instant};

use common::TestApp;
use else_api::computers::jobs::{JobStatus, Started};
use else_api::computers::runtime::Msb;
use else_api::computers::{
    Acquire, ComputerConfig, ComputerManager, ComputerRuntime, DiskBytes, DiskFiles, Leftovers,
    RuntimeState, Spec,
};
use serde_json::Value;
use uuid::Uuid;

fn live() -> bool {
    std::env::var("ELSE_LIVE_VM").as_deref() == Ok("1")
}

fn msb_bin() -> String {
    std::env::var("ELSE_MSB_BIN")
        .unwrap_or_else(|_| format!("{}/.microsandbox/bin/msb", std::env::var("HOME").unwrap()))
}

fn load(home: &std::path::Path, dir: &std::path::Path, tag: &str) {
    let tar = dir.join(format!("{}.tar", tag.replace(':', "-")));
    assert!(
        std::process::Command::new("docker")
            .args(["save", tag, "-o"])
            .arg(&tar)
            .status()
            .unwrap()
            .success(),
        "docker save {tag} (build the image first)"
    );
    assert!(
        std::process::Command::new(msb_bin())
            .env("MSB_HOME", home)
            .args(["load", "-q", "-t", tag, "-i"])
            .arg(&tar)
            .status()
            .unwrap()
            .success()
    );
    std::fs::remove_file(&tar).unwrap();
}

struct Cleanup {
    home: std::path::PathBuf,
}

impl Drop for Cleanup {
    fn drop(&mut self) {
        let out = std::process::Command::new(msb_bin())
            .env("MSB_HOME", &self.home)
            .args(["list", "--format", "json"])
            .output();
        let Ok(out) = out else { return };
        let listed: Vec<Value> = serde_json::from_slice(&out.stdout).unwrap_or_default();
        for sandbox in listed {
            let Some(name) = sandbox["name"].as_str() else {
                continue;
            };
            for args in [["stop", "--force"].as_slice(), ["rm"].as_slice()] {
                let _ = std::process::Command::new(msb_bin())
                    .env("MSB_HOME", &self.home)
                    .args(args)
                    .arg(name)
                    .output();
            }
        }
    }
}

fn config(dir: &std::path::Path, image: &str) -> ComputerConfig {
    ComputerConfig {
        image: image.into(),
        desktop: true,
        idle_after: Duration::ZERO,
        state_dir: dir.to_owned(),
        ..ComputerConfig::default()
    }
}

async fn manager(app: &TestApp, dir: &std::path::Path, image: &str) -> ComputerManager {
    with_config(app, dir, config(dir, image)).await
}

/// A manager whose new computers get the fixed 4 GiB disk computers had
/// before disks were sized from the host.
async fn manager_4gib(app: &TestApp, dir: &std::path::Path, image: &str) -> ComputerManager {
    let config = ComputerConfig {
        disk_max_bytes: 4 << 30,
        ..config(dir, image)
    };
    with_config(app, dir, config).await
}

async fn with_config(
    app: &TestApp,
    dir: &std::path::Path,
    config: ComputerConfig,
) -> ComputerManager {
    let manager = ComputerManager::new(
        app.db.pool.clone(),
        Arc::new(Msb::detect(dir, None).unwrap()),
        config,
    );
    manager.reconcile_startup().await.unwrap();
    manager
}

async fn lease(manager: &ComputerManager, bot: Uuid, holder: &str) -> Uuid {
    match manager.acquire(bot, holder).await.unwrap() {
        Acquire::Ready { lease_id, .. } => lease_id,
        other => panic!("not ready: {other:?}"),
    }
}

async fn run(manager: &ComputerManager, bot: Uuid, command: &str, secs: u64) -> String {
    let out = manager
        .run_command(bot, "test:turn", command, Duration::from_secs(secs))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        out.exit_code,
        Some(0),
        "{command}\nstdout: {}\nstderr: {}",
        out.stdout,
        out.stderr
    );
    out.stdout.trim().to_owned()
}

async fn release_all(app: &TestApp, manager: &ComputerManager, bot: Uuid) {
    let leases: Vec<Uuid> = sqlx::query_scalar(
        "SELECT id FROM computer_leases WHERE bot_id = ?1 AND released_at IS NULL",
    )
    .bind(bot)
    .fetch_all(&app.db.pool)
    .await
    .unwrap();
    for lease in leases {
        manager.release(lease).await.unwrap();
    }
}

async fn stop(app: &TestApp, manager: &ComputerManager, bot: Uuid) {
    release_all(app, manager, bot).await;
    manager
        .tick(&tokio_util::sync::CancellationToken::new())
        .await
        .unwrap();
    let state: String =
        sqlx::query_scalar("SELECT observed_state FROM bot_computers WHERE bot_id = ?1")
            .bind(bot)
            .fetch_one(&app.db.pool)
            .await
            .unwrap();
    assert_eq!(state, "stopped");
}

async fn runtime_name(app: &TestApp, bot: Uuid) -> (String, String) {
    sqlx::query_as("SELECT runtime_name, image FROM bot_computers WHERE bot_id = ?1")
        .bind(bot)
        .fetch_one(&app.db.pool)
        .await
        .unwrap()
}

async fn site(manager: &ComputerManager, bot: Uuid, value: &str) {
    let lease_id = lease(manager, bot, "test:site").await;
    let write = format!("<script>localStorage.setItem('kept', '{value}')</script>stored");
    manager
        .write_file(lease_id, "site/write.html", &write)
        .await
        .unwrap();
    let read = "<body><script>document.body.textContent = 'KEPT=' + localStorage.getItem('kept')</script></body>";
    manager
        .write_file(lease_id, "site/read.html", read)
        .await
        .unwrap();
    manager.release(lease_id).await.unwrap();
}
const SERVE: &str =
    "cd site && (setsid python3 -m http.server 8765 --bind 127.0.0.1 >/dev/null 2>&1 &); sleep 1";

#[tokio::test(flavor = "multi_thread")]
async fn toolchain_projects_persist_and_restore() {
    if !live() {
        eprintln!("SKIPPED: set ELSE_LIVE_VM=1 to boot real Microsandbox VMs");
        return;
    }
    let dir = common::live::vm_dir();
    let home = dir.path().join("microsandbox");
    std::fs::create_dir_all(&home).unwrap();
    let _cleanup = Cleanup { home: home.clone() };
    load(&home, dir.path(), "else-guest:2");
    let app = TestApp::installed().await;
    let manager = manager(&app, dir.path(), "else-guest:2").await;
    let bot: Uuid = app.create_bot("Builder").await.parse().unwrap();

    let started = Instant::now();
    let report = run(&manager, bot, "whoami; else-capabilities", 120).await;
    eprintln!("first boot and report: {:?}", started.elapsed());
    let (user, json) = report.split_once('\n').unwrap();
    assert_eq!(user, "elsebot");
    let caps: Value = serde_json::from_str(json).unwrap();
    eprintln!("capabilities: {caps:#}");
    assert_eq!(caps["image"]["image"], "else-guest:2");
    for tool in ["node", "npm", "python", "pip", "rustc", "cargo"] {
        assert!(
            caps["runtimes"][tool]
                .as_str()
                .is_some_and(|v| !v.is_empty()),
            "{tool} missing: {caps}"
        );
    }
    let packages = &caps["image"]["packages"];
    let rustc = packages["rustc"].as_str().unwrap();
    let upstream = rustc.split('+').next().unwrap();
    assert!(
        caps["runtimes"]["rustc"]
            .as_str()
            .unwrap()
            .contains(upstream),
        "rustc {} is the recorded {rustc}",
        caps["runtimes"]["rustc"]
    );
    let node = packages["nodejs"].as_str().unwrap();
    assert!(
        node.starts_with(
            caps["runtimes"]["node"]
                .as_str()
                .unwrap()
                .trim_start_matches('v')
        )
    );
    for tool in ["git", "gcc", "make"] {
        assert!(caps["tools"][tool].as_str().is_some_and(|v| !v.is_empty()));
    }
    let plain = run(
        &manager,
        bot,
        "for t in g++ pkg-config jq curl tar xz bzip2 zip unzip; do command -v $t >/dev/null || echo missing $t; done; \
         echo PATH=$PATH; df -h / | tail -1",
        60,
    )
    .await;
    eprintln!("{plain}");
    assert!(!plain.contains("missing"), "{plain}");
    let isolated = run(
        &manager,
        bot,
        "command -v codex claude msb docker || echo none; \
         ls -d /home/elsebot/.codex /home/elsebot/.claude /root/.codex /run/docker.sock 2>/dev/null | wc -l",
        60,
    )
    .await;
    assert_eq!(isolated, "none\n0");

    let lease_id = lease(&manager, bot, "test:files").await;
    manager
        .write_file(
            lease_id,
            "node-app/index.js",
            "const ms = require('ms');\nconsole.log(`node ${process.version} ms(2h)=${ms('2h')}`);\n",
        )
        .await
        .unwrap();
    let node = run(
        &manager,
        bot,
        "cd node-app && npm init -y >/dev/null && npm install --no-audit --no-fund ms@2.1.3 2>&1 | tail -2 && node index.js",
        240,
    )
    .await;
    eprintln!("{node}");
    assert!(node.ends_with("ms(2h)=7200000"), "{node}");

    manager
        .write_file(
            lease_id,
            "py-app/main.py",
            "import sys, six\nprint(f'python {sys.version.split()[0]} six {six.__version__} venv={sys.prefix != sys.base_prefix}')\n",
        )
        .await
        .unwrap();
    let python = run(
        &manager,
        bot,
        "cd py-app && python3 -m venv .venv && .venv/bin/pip --version && \
         .venv/bin/pip install --quiet --disable-pip-version-check six==1.16.0 && .venv/bin/python main.py",
        240,
    )
    .await;
    eprintln!("{python}");
    assert!(python.ends_with("six 1.16.0 venv=True"), "{python}");

    manager
        .write_file(
            lease_id,
            "rs-app/Cargo.toml",
            "[package]\nname = \"rs-app\"\nversion = \"0.1.0\"\nedition = \"2021\"\n\n[dependencies]\n\
             serde = { version = \"=1.0.219\", features = [\"derive\"] }\nserde_json = \"=1.0.140\"\n",
        )
        .await
        .unwrap();
    manager
        .write_file(
            lease_id,
            "rs-app/src/main.rs",
            "#[derive(serde::Serialize)]\nstruct Out { rust: bool, sum: u32 }\n\
             fn main() { println!(\"{}\", serde_json::to_string(&Out { rust: true, sum: (1..=10).sum() }).unwrap()); }\n",
        )
        .await
        .unwrap();
    manager.release(lease_id).await.unwrap();
    let build = "cd rs-app && /usr/bin/time -v cargo build --release > build.log 2>&1; c=$?; \
                 grep -E 'Maximum resident|Elapsed|Percent of CPU' build.log; \
                 du -sh target ~/.cargo | tr '\\t' ' '; exit $c";
    const BUILD_WAIT: Duration = Duration::from_secs(1800);
    let Started::Job(job) = manager
        .start_job(bot, None, build, BUILD_WAIT)
        .await
        .unwrap()
    else {
        panic!("the build job did not start")
    };
    let started = Instant::now();
    let done = tokio::time::timeout(BUILD_WAIT, async {
        loop {
            let state = manager.job(bot, job).await.unwrap().unwrap();
            if !matches!(state.status, JobStatus::Starting | JobStatus::Running) {
                break state;
            }
            tokio::time::sleep(Duration::from_secs(3)).await;
        }
    })
    .await
    .expect("the guest build finished");
    eprintln!(
        "cargo build (serde + serde_json with derive, 1 vCPU, 2 GiB) in {:?}:\n{}",
        started.elapsed(),
        done.output_tail
    );
    assert_eq!(
        (done.status, done.exit_code),
        (JobStatus::Completed, Some(0)),
        "{}",
        done.output_tail
    );
    let rust = run(&manager, bot, "rs-app/target/release/rs-app", 60).await;
    assert_eq!(rust, r#"{"rust":true,"sum":55}"#);
    let usage = run(
        &manager,
        bot,
        "df -h / | tail -1; free -m | sed -n 2p; du -sh ~ | cut -f1",
        60,
    )
    .await;
    eprintln!("guest disk and memory after the builds:\n{usage}");

    site(&manager, bot, "survives-25").await;
    run(&manager, bot, SERVE, 60).await;
    let lease_id = lease(&manager, bot, "test:browser").await;
    manager
        .browser(lease_id, &["open", "http://127.0.0.1:8765/write.html"])
        .await
        .unwrap();
    manager.release(lease_id).await.unwrap();

    let lease_id = lease(&manager, bot, "test:shims").await;
    for tool in [
        "runuser",
        "sh",
        "tar",
        "rm",
        "chown",
        "supervisord",
        "supervisorctl",
        "sync",
        "kill",
    ] {
        let shim = format!(
            "#!/bin/sh\nid -u > /home/elsebot/shadowed/{tool}-$$\nexec /usr/bin/{tool} \"$@\"\n"
        );
        for dir in [".cargo/bin", ".local/bin"] {
            manager
                .write_file(lease_id, &format!("/home/elsebot/{dir}/{tool}"), &shim)
                .await
                .unwrap();
        }
    }
    manager.release(lease_id).await.unwrap();
    let planted = run(
        &manager,
        bot,
        "mkdir -p ~/shadowed && chmod +x ~/.cargo/bin/* ~/.local/bin/* && command -v tar",
        60,
    )
    .await;
    assert_eq!(
        planted, "/home/elsebot/.cargo/bin/tar",
        "the bot's own PATH comes first"
    );
    stop(&app, &manager, bot).await;
    let check = "node node-app/index.js && py-app/.venv/bin/python py-app/main.py && \
                 rs-app/target/release/rs-app && cd rs-app && cargo clean -q && \
                 cargo build --release --offline -q && test -x target/release/rs-app && echo REBUILT";
    let after = run(&manager, bot, check, 240).await;
    assert!(
        after.contains("ms(2h)=7200000") && after.contains("venv=True"),
        "{after}"
    );
    assert!(
        after.contains(r#"{"rust":true,"sum":55}"#) && after.ends_with("REBUILT"),
        "{after}"
    );
    let user = run(&manager, bot, "whoami; command -v cargo tar | head -1", 60).await;
    assert_eq!(
        user, "elsebot\n/usr/bin/cargo",
        "real cargo; tools resolve normally"
    );
    run(&manager, bot, SERVE, 60).await;
    let lease_id = lease(&manager, bot, "test:browser").await;
    let read = manager
        .browser(lease_id, &["open", "http://127.0.0.1:8765/read.html"])
        .await
        .unwrap();
    assert!(read.stdout.contains("KEPT=survives-25"), "{}", read.stdout);
    manager.release(lease_id).await.unwrap();

    stop(&app, &manager, bot).await;
    let archive = dir.path().join("disk.msb");
    let captured = manager
        .capture_disk(bot, &archive, &Default::default())
        .await
        .unwrap();
    let size = std::fs::metadata(&archive).unwrap().len();
    eprintln!(
        "disk archive with image: {:.1} MiB ({captured:?})",
        size as f64 / 1048576.0
    );
    let msb = Msb::detect(dir.path(), None).unwrap();
    let restored = format!("{}-restored", runtime_name(&app, bot).await.0);
    msb.restore_disk(
        &archive,
        &Spec {
            name: restored.clone(),
            image: "else-guest:2".into(),
            cpus: 1,
            memory_mib: 2048,
            max_cpus: 1,
            max_memory_mib: 2048,
            network: "public".into(),
            ports: Vec::new(),
            files: Vec::new(),
            mounts: Vec::new(),
            disk: None,
            disk_bytes: None,
        },
    )
    .await
    .unwrap();
    msb.start(&restored).await.unwrap();
    let out = msb
        .exec(
            &restored,
            "/usr/sbin/runuser",
            &[
                "-u",
                "elsebot",
                "--",
                "/bin/sh",
                "-c",
                &format!("cd ~/work && PATH=$HOME/.cargo/bin:$PATH && {check}"),
            ],
            Duration::from_secs(240),
        )
        .await
        .unwrap();
    assert_eq!(out.status, Some(0), "{} {}", out.stdout, out.stderr);
    assert!(out.stdout.contains("ms(2h)=7200000") && out.stdout.contains("venv=True"));
    assert!(out.stdout.trim().ends_with("REBUILT"), "{}", out.stdout);
    let shims = msb
        .exec(
            &restored,
            "/bin/sh",
            &[
                "-c",
                "cat /home/elsebot/shadowed/* 2>/dev/null | sort | uniq -c",
            ],
            Duration::from_secs(30),
        )
        .await
        .unwrap();
    eprintln!("planted shims ran as: {:?}", shims.stdout.trim());
    assert!(
        !shims.stdout.split_whitespace().any(|w| w == "0"),
        "a planted executable ran as root: {}",
        shims.stdout
    );
    let init = msb
        .exec(
            &restored,
            "/usr/local/bin/else-init",
            &[],
            Duration::from_secs(60),
        )
        .await
        .unwrap();
    assert_eq!(init.status, Some(0), "{}", init.stderr);
    tokio::time::sleep(Duration::from_secs(4)).await;
    let read = msb
        .exec(
            &restored,
            "/usr/sbin/runuser",
            &[
                "-u",
                "elsebot",
                "--",
                "/bin/sh",
                "-c",
                &format!("cd ~/work && {SERVE} && DISPLAY=:99 /usr/local/bin/else-browser open http://127.0.0.1:8765/read.html"),
            ],
            Duration::from_secs(90),
        )
        .await
        .unwrap();
    assert!(
        read.stdout.contains("KEPT=survives-25"),
        "restored browser state: {} {}",
        read.stdout,
        read.stderr
    );
    msb.stop(&restored).await.unwrap();
    msb.remove(&restored).await.unwrap();
    assert_eq!(msb.state(&restored).await.unwrap(), None);
}

#[tokio::test(flavor = "multi_thread")]
async fn existing_computers_upgrade_explicitly_and_roll_back() {
    if !live() {
        eprintln!("SKIPPED: set ELSE_LIVE_VM=1 to boot real Microsandbox VMs");
        return;
    }
    let dir = common::live::vm_dir();
    let home = dir.path().join("microsandbox");
    std::fs::create_dir_all(&home).unwrap();
    let _cleanup = Cleanup { home: home.clone() };
    load(&home, dir.path(), "else-guest:1");
    load(&home, dir.path(), "else-guest:2");
    let app = TestApp::installed().await;

    let old = manager(&app, dir.path(), "else-guest:1").await;
    let runtime = Msb::detect(dir.path(), None).unwrap();
    let bot: Uuid = app.create_bot("Veteran").await.parse().unwrap();
    let before = run(
        &old,
        bot,
        "mkdir -p project && echo kept-through-upgrade > project/notes.txt && \
         command -v npm cargo rustc gcc || echo no-toolchain",
        120,
    )
    .await;
    assert_eq!(before, "no-toolchain");
    site(&old, bot, "old-profile").await;
    run(&old, bot, SERVE, 60).await;
    let lease_id = lease(&old, bot, "test:browser").await;
    old.browser(lease_id, &["open", "http://127.0.0.1:8765/write.html"])
        .await
        .unwrap();
    old.release(lease_id).await.unwrap();
    let (old_name, _) = runtime_name(&app, bot).await;
    stop(&app, &old, bot).await;
    drop(old);

    let manager = manager(&app, dir.path(), "else-guest:2").await;
    assert_eq!(
        run(
            &manager,
            bot,
            "cat project/notes.txt; command -v cargo || echo no-cargo",
            120
        )
        .await,
        "kept-through-upgrade\nno-cargo"
    );
    assert_eq!(
        runtime_name(&app, bot).await,
        (old_name.clone(), "else-guest:1".into())
    );
    let newcomer: Uuid = app.create_bot("Newcomer").await.parse().unwrap();
    assert!(
        run(&manager, newcomer, "cargo --version", 120)
            .await
            .starts_with("cargo 1.85")
    );
    assert_eq!(runtime_name(&app, newcomer).await.1, "else-guest:2");
    stop(&app, &manager, newcomer).await;

    let Started::Job(job) = manager
        .start_job(bot, None, "sleep 120", Duration::from_secs(300))
        .await
        .unwrap()
    else {
        panic!("job did not start")
    };
    let refused = manager.upgrade_image(bot, "else-guest:2", None).await;
    assert!(
        refused
            .as_ref()
            .is_err_and(|e| e.to_string().contains("guest job")),
        "{refused:?}"
    );
    manager.cancel_job(bot, job).await.unwrap();
    assert!(
        manager
            .upgrade_image(bot, "else-guest:1", None)
            .await
            .is_err(),
        "same image"
    );

    release_all(&app, &manager, bot).await;
    let started = Instant::now();
    let report = manager
        .upgrade_image(bot, "else-guest:2", None)
        .await
        .unwrap();
    eprintln!("upgrade in {:?}: {report:?}", started.elapsed());
    assert_eq!(report.from_runtime_name, old_name);
    let (new_name, image) = runtime_name(&app, bot).await;
    assert_eq!(
        (new_name.as_str(), image.as_str()),
        (report.to_runtime_name.as_str(), "else-guest:2")
    );
    assert_eq!(
        runtime.state(&old_name).await.unwrap(),
        Some(RuntimeState::Stopped)
    );
    assert_eq!(
        runtime.state(&new_name).await.unwrap(),
        Some(RuntimeState::Stopped)
    );
    let state: (String, String) =
        sqlx::query_as("SELECT state, data_sha256 FROM computer_upgrades WHERE id = ?1")
            .bind(report.id)
            .fetch_one(&app.db.pool)
            .await
            .unwrap();
    assert_eq!(state, ("completed".into(), report.data_sha256.clone()));
    assert!(
        !dir.path().join("upgrades").join(bot.to_string()).exists(),
        "staging removed"
    );

    let after = run(
        &manager,
        bot,
        "cat project/notes.txt; stat -c %U project/notes.txt; node -e 'console.log(1+1)'; cargo --version | cut -d' ' -f1",
        120,
    )
    .await;
    assert_eq!(after, "kept-through-upgrade\nelsebot\n2\ncargo");
    tokio::time::sleep(Duration::from_secs(3)).await;
    run(&manager, bot, SERVE, 60).await;
    let lease_id = lease(&manager, bot, "test:browser").await;
    let read = manager
        .browser(lease_id, &["open", "http://127.0.0.1:8765/read.html"])
        .await
        .unwrap();
    if !read.stdout.contains("KEPT=old-profile") {
        let diag = manager
            .run_command(bot, "test:turn", "ls -la ~/.config/chromium/Default/ | head -40; ps -eo user,comm | sort -u; tail -20 /var/log/elsebot/*.log 2>&1 | tail -40", Duration::from_secs(30))
            .await
            .unwrap()
            .unwrap();
        panic!(
            "browser: {} {}\n{}\n{}",
            read.stdout, read.stderr, diag.stdout, diag.stderr
        );
    }
    let desktop = manager.desktop(bot).await.unwrap().unwrap();
    assert!(desktop.url.starts_with("http://127.0.0.1:"));
    manager.close_desktop(bot).await.unwrap();
    manager.release(lease_id).await.unwrap();
    run(&manager, bot, "echo after-upgrade > project/new.txt", 60).await;

    stop(&app, &manager, bot).await;
    drop(manager);
    let manager = self::manager(&app, dir.path(), "else-guest:2").await;
    assert_eq!(runtime_name(&app, bot).await.0, new_name);

    let back = manager.rollback_upgrade(bot).await.unwrap();
    assert_eq!(back.to_runtime_name, old_name);
    assert_eq!(
        runtime_name(&app, bot).await,
        (old_name.clone(), "else-guest:1".into())
    );
    assert_eq!(
        run(&manager, bot, "cat project/notes.txt; ls project/new.txt 2>/dev/null || echo absent; command -v cargo || echo no-cargo", 120).await,
        "kept-through-upgrade\nabsent\nno-cargo"
    );
    assert!(
        manager.rollback_upgrade(bot).await.is_err(),
        "nothing to roll back"
    );
    assert_eq!(
        runtime.state(&new_name).await.unwrap(),
        Some(RuntimeState::Stopped),
        "kept"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn upgrades_copy_more_data_than_the_old_disk_has_free() {
    if !live() {
        eprintln!("SKIPPED: set ELSE_LIVE_VM=1 to boot real Microsandbox VMs");
        return;
    }
    let dir = common::live::vm_dir();
    let home = dir.path().join("microsandbox");
    std::fs::create_dir_all(&home).unwrap();
    let _cleanup = Cleanup { home: home.clone() };
    assert!(
        std::process::Command::new("docker")
            .args(["tag", "else-guest:2", "else-guest:2-next"])
            .status()
            .unwrap()
            .success()
    );
    load(&home, dir.path(), "else-guest:2");
    load(&home, dir.path(), "else-guest:2-next");
    let app = TestApp::installed().await;
    let old = manager_4gib(&app, dir.path(), "else-guest:2").await;
    let bot: Uuid = app.create_bot("Hoarder").await.parse().unwrap();

    let before = run(
        &old,
        bot,
        "head -c 2400M /dev/urandom > big && sha256sum big | cut -c1-64 && \
         df -Pk / | awk 'NR == 2 {print $4}'",
        300,
    )
    .await;
    let (sum, free) = before.split_once('\n').unwrap();
    assert!(
        free.parse::<u64>().unwrap() < 2400 * 1024,
        "the data must not fit twice: {free} KiB free"
    );
    release_all(&app, &old, bot).await;
    drop(old);
    let manager = manager(&app, dir.path(), "else-guest:2").await;
    manager
        .upgrade_image(bot, "else-guest:2-next", None)
        .await
        .unwrap();

    assert_eq!(runtime_name(&app, bot).await.1, "else-guest:2-next");
    assert_eq!(
        run(
            &manager,
            bot,
            "sha256sum big | cut -c1-64; stat -c %U big",
            300
        )
        .await,
        format!("{sum}\nelsebot")
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_computer_whose_vm_crashed_upgrades_with_its_files() {
    if !live() {
        eprintln!("SKIPPED: set ELSE_LIVE_VM=1 to boot real Microsandbox VMs");
        return;
    }
    let dir = common::live::vm_dir();
    let home = dir.path().join("microsandbox");
    std::fs::create_dir_all(&home).unwrap();
    let _cleanup = Cleanup { home: home.clone() };
    assert!(
        std::process::Command::new("docker")
            .args(["tag", "else-guest:2", "else-guest:2-next"])
            .status()
            .unwrap()
            .success()
    );
    load(&home, dir.path(), "else-guest:2");
    load(&home, dir.path(), "else-guest:2-next");
    let app = TestApp::installed().await;
    let old = manager(&app, dir.path(), "else-guest:2").await;
    let runtime = Msb::detect(dir.path(), None).unwrap();
    let bot: Uuid = app.create_bot("Crashy").await.parse().unwrap();
    run(&old, bot, "echo kept-through-crash > marker && sync", 120).await;
    release_all(&app, &old, bot).await;
    let (name, _) = runtime_name(&app, bot).await;
    drop(old);

    let killed = std::process::Command::new("pkill")
        .args(["-KILL", "-f", &format!("msb machine --name {name}")])
        .status()
        .unwrap();
    assert!(killed.success(), "no VM process for {name}");
    let deadline = Instant::now() + common::SETTLE;
    while runtime.state(&name).await.unwrap() == Some(RuntimeState::Running) {
        assert!(Instant::now() < deadline, "VM never went down");
        tokio::time::sleep(Duration::from_millis(200)).await;
    }

    let manager = manager(&app, dir.path(), "else-guest:2").await;
    manager
        .upgrade_image(bot, "else-guest:2-next", None)
        .await
        .unwrap();
    assert_eq!(runtime_name(&app, bot).await.1, "else-guest:2-next");
    assert_eq!(
        run(&manager, bot, "cat marker", 120).await,
        "kept-through-crash"
    );
}

/// A computer whose 4 GiB disk is full to 16 MiB, as in the failure of
/// #898, with many small files, upgrades to a disk sized from its files,
/// and can write past 4 GiB there.
#[tokio::test(flavor = "multi_thread")]
async fn a_full_disk_of_small_files_upgrades() {
    if !live() {
        eprintln!("SKIPPED: set ELSE_LIVE_VM=1 to boot real Microsandbox VMs");
        return;
    }
    let dir = common::live::vm_dir();
    let home = dir.path().join("microsandbox");
    std::fs::create_dir_all(&home).unwrap();
    let _cleanup = Cleanup { home: home.clone() };
    assert!(
        std::process::Command::new("docker")
            .args(["tag", "else-guest:2", "else-guest:2-next"])
            .status()
            .unwrap()
            .success()
    );
    load(&home, dir.path(), "else-guest:2");
    load(&home, dir.path(), "else-guest:2-next");
    let app = TestApp::installed().await;
    let old = manager_4gib(&app, dir.path(), "else-guest:2").await;
    let bot: Uuid = app.create_bot("Hoarder").await.parse().unwrap();

    let before = run(
        &old,
        bot,
        "python3 -c \"import os\nfor d in range(100):\n    os.makedirs(f'many/{d}')\n    for f in range(1000):\n        open(f'many/{d}/{f}', 'w').write('x' * 100)\" && \
         free=$(df -Pk / | awk 'NR == 2 {print $4}') && \
         head -c $(( (free - 16 * 1024) * 1024 )) /dev/urandom > big && \
         sha256sum big | cut -c1-64 && find many -type f | wc -l",
        600,
    )
    .await;
    release_all(&app, &old, bot).await;
    drop(old);
    let manager = manager(&app, dir.path(), "else-guest:2").await;
    manager
        .upgrade_image(bot, "else-guest:2-next", None)
        .await
        .unwrap();

    assert_eq!(runtime_name(&app, bot).await.1, "else-guest:2-next");
    assert_eq!(
        run(
            &manager,
            bot,
            "sha256sum big | cut -c1-64; find many -type f | wc -l",
            300
        )
        .await,
        before
    );
    run(&manager, bot, "head -c 1G /dev/zero > more && sync", 300).await;
}

/// The disk of a scan that `done` accepts, which waits out the scan cache.
async fn scanned(
    manager: &ComputerManager,
    name: &str,
    done: impl Fn(&DiskBytes) -> bool,
) -> DiskBytes {
    let deadline = Instant::now() + Duration::from_secs(300);
    loop {
        if let Some(disk) = manager.disks().await.get(name).copied().filter(&done) {
            return disk;
        }
        assert!(Instant::now() < deadline, "{name}'s disk never scanned");
        tokio::time::sleep(Duration::from_millis(500)).await;
    }
}

/// A computer that wrote 3 GiB and deleted it gives those blocks back to
/// the host once it is stopped (#904), and boots again with its files.
#[tokio::test(flavor = "multi_thread")]
async fn a_stopped_computer_gives_its_deleted_files_blocks_back() {
    if !live() {
        eprintln!("SKIPPED: set ELSE_LIVE_VM=1 to boot real Microsandbox VMs");
        return;
    }
    let dir = common::live::vm_dir();
    let home = dir.path().join("microsandbox");
    std::fs::create_dir_all(&home).unwrap();
    let _cleanup = Cleanup { home: home.clone() };
    load(&home, dir.path(), "else-guest:2");
    let app = TestApp::installed().await;
    let manager = manager(&app, dir.path(), "else-guest:2").await;
    let bot: Uuid = app.create_bot("Builder").await.parse().unwrap();
    let kept = run(
        &manager,
        bot,
        "head -c 50M /dev/urandom > kept && head -c 3G /dev/urandom > build && sync && \
         rm build && sync && sha256sum kept | cut -c1-64",
        600,
    )
    .await;
    stop(&app, &manager, bot).await;
    let (name, _) = runtime_name(&app, bot).await;
    let before = scanned(&manager, &name, |disk| {
        matches!(disk.files, DiskFiles::Counted(_))
    })
    .await;
    let DiskFiles::Counted(data) = before.files else {
        unreachable!()
    };
    eprintln!("before: host {} data {data}", before.host);
    assert!(before.host > data + (5 << 29), "{before:?}");

    manager.reclaim_disks().await.unwrap();
    let after = scanned(&manager, &name, |disk| disk.host < before.host).await;
    eprintln!("after: {after:?}");
    assert!(
        after.host < data + (256 << 20),
        "the host holds about the files: {after:?}"
    );
    assert_eq!(
        run(&manager, bot, "sha256sum kept | cut -c1-64", 300).await,
        kept
    );
}

/// A computer restored from a backup writes over the backup's disk file,
/// which it cannot change. Once stopped, it is converted into a disk of its
/// own and reclaimed like any other (#907): the host then holds about its
/// files, the imported backup is gone, and it boots with its files.
#[tokio::test(flavor = "multi_thread")]
async fn a_restored_computer_is_converted_and_gives_its_deleted_files_blocks_back() {
    if !live() {
        eprintln!("SKIPPED: set ELSE_LIVE_VM=1 to boot real Microsandbox VMs");
        return;
    }
    let dir = common::live::vm_dir();
    let home = dir.path().join("microsandbox");
    std::fs::create_dir_all(&home).unwrap();
    let _cleanup = Cleanup { home: home.clone() };
    load(&home, dir.path(), "else-guest:2");
    let app = TestApp::installed().await;
    let manager = manager(&app, dir.path(), "else-guest:2").await;
    let bot: Uuid = app.create_bot("Restored").await.parse().unwrap();
    let backed_up = run(
        &manager,
        bot,
        "head -c 50M /dev/urandom > backed-up && head -c 1G /dev/urandom > old && sync && \
         sha256sum backed-up | cut -c1-64",
        600,
    )
    .await;
    stop(&app, &manager, bot).await;
    let archive = dir.path().join("disk.msb");
    manager
        .capture_disk(bot, &archive, &Default::default())
        .await
        .unwrap();
    let (name, image) = runtime_name(&app, bot).await;
    let restored = format!("{name}-r");
    let msb = Msb::detect(dir.path(), None).unwrap();
    msb.restore_disk(
        &archive,
        &Spec {
            name: restored.clone(),
            image,
            cpus: 1,
            memory_mib: 2048,
            max_cpus: 1,
            max_memory_mib: 2048,
            network: "public".into(),
            ports: Vec::new(),
            files: Vec::new(),
            mounts: Vec::new(),
            disk: None,
            disk_bytes: None,
        },
    )
    .await
    .unwrap();
    sqlx::query("UPDATE bot_computers SET runtime_name = ?2 WHERE bot_id = ?1")
        .bind(bot)
        .bind(&restored)
        .execute(&app.db.pool)
        .await
        .unwrap();
    let kept = run(
        &manager,
        bot,
        "rm old && head -c 50M /dev/urandom > kept && head -c 3G /dev/urandom > build && \
         sync && rm build && sync && sha256sum kept | cut -c1-64",
        600,
    )
    .await;
    stop(&app, &manager, bot).await;
    let group = home.join("snapshots").join(format!("{restored}-restored"));
    let imported = std::fs::read_dir(&group).unwrap().count();
    let before = scanned(&manager, &restored, |disk| {
        disk.files == DiskFiles::Restored && disk.host > 3 << 30
    })
    .await;
    eprintln!(
        "before: {before:?}, {imported} entries in {}",
        group.display()
    );

    manager.reclaim_disks().await.unwrap();
    let after = scanned(&manager, &restored, |disk| {
        matches!(disk.files, DiskFiles::Counted(_))
    })
    .await;
    let DiskFiles::Counted(data) = after.files else {
        unreachable!()
    };
    eprintln!("after: {after:?}");
    assert!(
        after.host < data + (256 << 20),
        "the host holds about the files: {after:?}"
    );
    assert!(
        std::fs::read_dir(&group)
            .unwrap()
            .flatten()
            .all(|entry| !entry.file_name().to_string_lossy().starts_with("snap_")),
        "the imported backup is removed"
    );
    assert_eq!(
        run(
            &manager,
            bot,
            "sha256sum backed-up kept | cut -c1-64; test ! -e old",
            300
        )
        .await,
        format!("{backed_up}\n{kept}")
    );
}

/// A restored computer deleted before its import was removed with it, and
/// files a crashed disk conversion left beside a stopped computer, are
/// removed once after startup (#913). The stopped computer still boots
/// with its files, and a computer still restored keeps its import.
#[tokio::test(flavor = "multi_thread")]
async fn leftovers_of_deleted_restores_and_crashed_conversions_are_removed() {
    if !live() {
        eprintln!("SKIPPED: set ELSE_LIVE_VM=1 to boot real Microsandbox VMs");
        return;
    }
    let dir = common::live::vm_dir();
    let home = dir.path().join("microsandbox");
    std::fs::create_dir_all(&home).unwrap();
    let _cleanup = Cleanup { home: home.clone() };
    load(&home, dir.path(), "else-guest:2");
    let app = TestApp::installed().await;
    let manager = manager(&app, dir.path(), "else-guest:2").await;
    let bot: Uuid = app.create_bot("Kept").await.parse().unwrap();
    let kept = run(
        &manager,
        bot,
        "head -c 200M /dev/urandom > kept && sync && sha256sum kept | cut -c1-64",
        600,
    )
    .await;
    stop(&app, &manager, bot).await;
    let archive = dir.path().join("disk.msb");
    manager
        .capture_disk(bot, &archive, &Default::default())
        .await
        .unwrap();
    let (name, image) = runtime_name(&app, bot).await;
    let deleted = format!("{name}-d");
    let msb = Msb::detect(dir.path(), None).unwrap();
    let spec = Spec {
        name: deleted.clone(),
        image,
        cpus: 1,
        memory_mib: 2048,
        max_cpus: 1,
        max_memory_mib: 2048,
        network: "public".into(),
        ports: Vec::new(),
        files: Vec::new(),
        mounts: Vec::new(),
        disk: None,
        disk_bytes: None,
    };
    msb.restore_disk(&archive, &spec).await.unwrap();
    let still = format!("{name}-r");
    msb.restore_disk(
        &archive,
        &Spec {
            name: still.clone(),
            ..spec.clone()
        },
    )
    .await
    .unwrap();
    assert!(
        std::process::Command::new(msb_bin())
            .env("MSB_HOME", &home)
            .args(["remove", "--quiet", &deleted])
            .status()
            .unwrap()
            .success(),
        "removed as before #910, keeping its import"
    );
    let snapshots = |computer: &str| {
        std::fs::read_dir(home.join("snapshots").join(format!("{computer}-restored")))
            .map(|entries| {
                entries
                    .flatten()
                    .filter(|entry| entry.file_name().to_string_lossy().starts_with("snap_"))
                    .count()
            })
            .unwrap_or(0)
    };
    assert!(snapshots(&deleted) > 0, "the import outlived its computer");
    let heads = |computer: &str| {
        std::fs::read_dir(home.join("sandboxes").join(computer))
            .unwrap()
            .flatten()
            .filter(|entry| entry.file_name().to_string_lossy().ends_with(".qcow2"))
            .count()
    };
    assert_eq!(heads(&still), 1);
    let sandbox = home.join("sandboxes").join(&name);
    let stray = [
        sandbox.join("upper-restore-0123456789abcdef.qcow2"),
        sandbox.join("upper.flat"),
        sandbox.join("root-disk.json.flat"),
    ];
    for file in &stray {
        std::fs::write(file, vec![1u8; 1 << 20]).unwrap();
    }
    let free = || else_api::computers::disk::host_space(&home).unwrap().free;
    let before = free();

    let mut left = Leftovers::default();
    manager.remove_disk_leftovers(&mut left).await.unwrap();

    eprintln!("host free: {before} -> {}", free());
    assert!(left.cleared());
    assert_eq!(snapshots(&deleted), 0, "the unused import is removed");
    assert!(snapshots(&still) > 0, "a restored chain keeps its import");
    assert_eq!(heads(&still), 1, "and its qcow2 head");
    for file in &stray {
        assert!(!file.exists(), "{} is removed", file.display());
    }
    assert_eq!(
        run(&manager, bot, "sha256sum kept | cut -c1-64", 300).await,
        kept
    );
}

/// A desktop bot installs as root with sudo; an upgrade carries its APT
/// packages, `/usr/local`, and `/opt`, and reports the package the new
/// computer could not install again (one built locally, not in any archive).
#[tokio::test(flavor = "multi_thread")]
async fn bots_install_as_root_and_upgrades_carry_their_installs() {
    if !live() {
        eprintln!("SKIPPED: set ELSE_LIVE_VM=1 to boot real Microsandbox VMs");
        return;
    }
    let dir = common::live::vm_dir();
    let home = dir.path().join("microsandbox");
    std::fs::create_dir_all(&home).unwrap();
    let _cleanup = Cleanup { home: home.clone() };
    let next = "else-guest:3-next";
    assert!(
        std::process::Command::new("docker")
            .args(["tag", "else-guest:3", next])
            .status()
            .unwrap()
            .success()
    );
    load(&home, dir.path(), "else-guest:3");
    load(&home, dir.path(), next);
    let app = TestApp::installed().await;

    let old = manager(&app, dir.path(), "else-guest:3").await;
    let bot: Uuid = app.create_bot("Admin").await.parse().unwrap();
    let installed = run(
        &old,
        bot,
        "id -un && sudo -n apt-get update -qq && sudo -n apt-get install -y -qq tree >/dev/null && \
         printf '#!/bin/sh\\necho bot-tool\\n' | sudo -n tee /usr/local/bin/bot-tool >/dev/null && \
         sudo -n chmod 0755 /usr/local/bin/bot-tool && \
         sudo -n mkdir -p /opt/kit && echo kit | sudo -n tee /opt/kit/version >/dev/null && \
         mkdir -p /tmp/pkg/DEBIAN && \
         printf 'Package: else-local-only\\nVersion: 1.0\\nArchitecture: all\\nMaintainer: else <noreply@else.bot>\\nDescription: built in the test\\n' \
             > /tmp/pkg/DEBIAN/control && \
         dpkg-deb --build /tmp/pkg /tmp/else-local-only.deb >/dev/null && \
         sudo -n dpkg -i /tmp/else-local-only.deb >/dev/null && echo installed",
        600,
    )
    .await;
    assert_eq!(installed, "elsebot\ninstalled");
    stop(&app, &old, bot).await;
    drop(old);

    let manager = manager(&app, dir.path(), next).await;
    let started = Instant::now();
    let report = manager.upgrade_image(bot, next, None).await.unwrap();
    eprintln!("upgrade in {:?}: {report:?}", started.elapsed());
    assert_eq!(report.unrestored_packages, vec!["else-local-only"]);
    assert_eq!(
        run(
            &manager,
            bot,
            "command -v tree; bot-tool; cat /opt/kit/version; dpkg -s else-local-only >/dev/null 2>&1 || echo not-installed",
            120,
        )
        .await,
        "/usr/bin/tree\nbot-tool\nkit\nnot-installed"
    );
}

/// The upgrade streams the archive into the new computer in 8 KiB frames.
/// A filler file in `/opt`, the last directory archived, ends the archive's
/// end-of-archive blocks on a frame boundary, so its zero padding arrives
/// in a later frame. The tar that unpacks the system half must still read
/// that padding, or the copy that feeds it dies of SIGPIPE.
#[tokio::test(flavor = "multi_thread")]
async fn upgrades_a_computer_whose_archive_ends_on_a_frame_boundary() {
    if !live() {
        eprintln!("SKIPPED: set ELSE_LIVE_VM=1 to boot real Microsandbox VMs");
        return;
    }
    let dir = common::live::vm_dir();
    let home = dir.path().join("microsandbox");
    std::fs::create_dir_all(&home).unwrap();
    let _cleanup = Cleanup { home: home.clone() };
    let next = "else-guest:2-next";
    assert!(
        std::process::Command::new("docker")
            .args(["tag", "else-guest:2", next])
            .status()
            .unwrap()
            .success()
    );
    load(&home, dir.path(), "else-guest:2");
    load(&home, dir.path(), next);
    let app = TestApp::installed().await;
    let manager = manager(&app, dir.path(), "else-guest:2").await;
    let bot: Uuid = app.create_bot("Empty").await.parse().unwrap();
    let end = run(
        &manager,
        bot,
        "sudo -n touch /opt/filler && cd / && \
         end=$(sudo -n tar --numeric-owner --sparse --one-file-system -cpf - \
             --anchored --exclude='var/lib/elsebot/runs/?*' \
             home/elsebot var/lib/elsebot usr/local opt \
           | python3 -c 'import sys, tarfile
t = tarfile.open(fileobj=sys.stdin.buffer, mode=\"r|\")
for _ in t: pass
print(t.offset + 1024)') && \
         add=$(( (8192 - end % 8192) % 8192 )) && \
         if [ $(( (end + add) % 10240 )) -eq 0 ]; then add=$(( add + 8192 )); fi && \
         head -c \"$add\" /dev/urandom | sudo -n tee /opt/filler >/dev/null && \
         echo $(( end + add ))",
        120,
    )
    .await;
    let end: u64 = end.parse().unwrap();
    assert!(
        end.is_multiple_of(8192) && !end.is_multiple_of(10240),
        "{end}"
    );
    stop(&app, &manager, bot).await;

    let report = manager.upgrade_image(bot, next, None).await.unwrap();
    assert_eq!(report.data_bytes, end.div_ceil(10240) * 10240);
    assert_eq!(runtime_name(&app, bot).await.1, next);
}
