use std::fs;
use std::io::{Read as _, Write as _};
use std::os::unix::fs::{PermissionsExt as _, symlink};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

/// Answers every request with 200, standing in for the API's `/healthz` while
/// `elsebot restore` waits on the address that `config/.env` names.
fn healthy_stand_in() -> u16 {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    std::thread::spawn(move || {
        for mut stream in listener.incoming().flatten() {
            let _ = stream.read(&mut [0; 4096]);
            let _ = stream
                .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 0\r\nConnection: close\r\n\r\n");
        }
    });
    port
}

fn run(command: &mut Command) -> String {
    let output = command.output().unwrap();
    assert!(
        output.status.success(),
        "stdout: {}\nstderr: {}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8(output.stdout).unwrap()
}

struct Served(std::process::Child);

impl Drop for Served {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

#[tokio::test]
async fn a_server_restored_by_elsebot_stays_updatable_from_the_app() {
    let root = tempfile::tempdir().unwrap();
    let home = root.path().canonicalize().unwrap().join(".else");
    for directory in ["config", "bin", "src", "stubs", "versions/test/bin"] {
        fs::create_dir_all(home.join(directory)).unwrap();
    }
    let repository = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    fs::copy(repository.join("scripts/elsebot"), home.join("bin/elsebot")).unwrap();
    fs::copy(repository.join("install.sh"), home.join("src/install.sh")).unwrap();
    symlink(
        env!("CARGO_BIN_EXE_else-api"),
        home.join("versions/test/bin/else-api"),
    )
    .unwrap();
    symlink(home.join("versions/test"), home.join("server-current")).unwrap();
    let systemctl = home.join("stubs/systemctl");
    fs::write(&systemctl, "#!/bin/sh\nexit 0\n").unwrap();
    fs::set_permissions(&systemctl, fs::Permissions::from_mode(0o755)).unwrap();
    fs::write(home.join("config/elsebot.env"), "ELSEBOT_MANAGER=systemd\n").unwrap();
    fs::write(
        home.join("config/.env"),
        format!(
            "ELSE_DATA_DIR='{}'\nELSE_API_BIND=127.0.0.1:{}\nELSE_BACKUP_INTERVAL_SECS=0\n",
            home.join("data").display(),
            healthy_stand_in(),
        ),
    )
    .unwrap();
    let installed = |program: &Path| {
        let mut command = Command::new(program);
        command
            .env_clear()
            .env(
                "PATH",
                format!(
                    "{}:{}",
                    home.join("stubs").display(),
                    std::env::var("PATH").unwrap()
                ),
            )
            .env("HOME", root.path())
            .env("ELSE_HOME", &home)
            .env("RUST_LOG", "error")
            .current_dir(home.join("config"));
        command
    };
    let api = home.join("server-current/bin/else-api");
    run(installed(&api).arg("setup"));
    let backup = run(installed(&api).args(["backup", "--database-only"]));
    let set = backup
        .lines()
        .find_map(|line| line.strip_prefix("backup set: "))
        .expect(&backup)
        .to_owned();
    run(installed(&home.join("bin/elsebot")).args(["restore", &set, "--yes"]));
    let restored: PathBuf = fs::read_dir(&home)
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .find(|path| {
            path.file_name()
                .unwrap()
                .to_string_lossy()
                .starts_with("data-")
        })
        .expect("elsebot restore creates a data-<set> directory");

    let child = installed(&api)
        .env("ELSE_API_BIND", "127.0.0.1:0")
        .arg("serve")
        .stdout(Stdio::null())
        .spawn()
        .unwrap();
    let served = Served(child);
    let base = crate::common::ready_url(&restored, &served.0, crate::common::SETTLE)
        .await
        .expect("the API serves the restored data");
    let status: serde_json::Value = reqwest::Client::new()
        .get(format!("{base}/v1/maintenance/update/installation"))
        .bearer_auth(
            fs::read_to_string(restored.join("owner-token"))
                .unwrap()
                .trim(),
        )
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(
        status.get("unavailable"),
        Some(&serde_json::Value::Null),
        "{status}"
    );
}
