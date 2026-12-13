use super::*;
use std::os::unix::fs::PermissionsExt as _;

struct Fixture {
    directory: tempfile::TempDir,
    state: std::sync::Arc<crate::http::AppState>,
    _background: crate::runtime::Background,
}

impl Fixture {
    async fn new(installer: &str) -> Self {
        let directory = tempfile::tempdir().unwrap();
        let home = directory.path();
        std::fs::create_dir_all(home.join("bin")).unwrap();
        std::fs::create_dir_all(home.join("src")).unwrap();
        std::fs::create_dir_all(home.join("config")).unwrap();
        std::fs::create_dir_all(home.join("server-current/bin")).unwrap();
        std::fs::write(
            home.join("bin/elsebot"),
            include_str!("../../../../scripts/elsebot"),
        )
        .unwrap();
        std::fs::set_permissions(
            home.join("bin/elsebot"),
            std::fs::Permissions::from_mode(0o755),
        )
        .unwrap();
        std::fs::write(home.join("src/install.sh"), installer).unwrap();
        let (_, state, background) = crate::runtime::start_in(home).await;
        Self {
            directory,
            state,
            _background: background,
        }
    }

    fn updater(&self) -> Installation {
        Installation {
            home: Ok(self.directory.path().to_owned()),
        }
    }

    async fn wait(&self, id: Uuid) -> RemoteOperation {
        tokio::time::timeout(Duration::from_secs(10), async {
            let mut poll = tokio::time::interval(Duration::from_millis(10));
            loop {
                poll.tick().await;
                let operation = read_operation(self.directory.path(), id).unwrap();
                if operation.state != RemoteState::Running {
                    return operation;
                }
            }
        })
        .await
        .unwrap()
    }
}

fn request() -> Request {
    Request {
        request_id: Uuid::new_v4(),
        version: "999.0.0".into(),
    }
}

/// An installer layout whose `config/.env` names `data` as its data directory.
struct Layout {
    root: tempfile::TempDir,
}

impl Layout {
    fn new(data: &str) -> Self {
        let root = tempfile::tempdir().unwrap();
        let layout = Self { root };
        let home = layout.home();
        for directory in ["config", "bin", "src", "versions/1.0.0/bin"] {
            std::fs::create_dir_all(home.join(directory)).unwrap();
        }
        std::os::unix::fs::symlink(home.join("versions/1.0.0"), home.join("server-current"))
            .unwrap();
        for file in [
            "versions/1.0.0/bin/else-api",
            "bin/elsebot",
            "src/install.sh",
        ] {
            std::fs::write(home.join(file), "").unwrap();
        }
        layout.settings(data);
        layout
    }

    fn home(&self) -> PathBuf {
        self.root.path().canonicalize().unwrap().join(".else")
    }

    fn settings(&self, data: &str) {
        let data = self.home().join(data);
        std::fs::create_dir_all(&data).unwrap();
        std::fs::write(data.join("owner-token"), "token").unwrap();
        std::fs::write(
            self.home().join("config/.env"),
            format!("ELSE_DATA_DIR='{}'\n", data.display()),
        )
        .unwrap();
    }

    fn identify_with(&self, environment: &[(&str, String)]) -> Result<PathBuf, String> {
        let mut source: std::collections::HashMap<String, String> =
            dotenvy::from_path_iter(self.home().join("config/.env"))
                .unwrap()
                .map(Result::unwrap)
                .collect();
        source.extend(environment.iter().map(|(k, v)| (k.to_string(), v.clone())));
        let user_home = self.root.path().display().to_string();
        source.insert("HOME".into(), user_home.clone());
        let config = Config::load(&source).unwrap();
        identify(
            &config,
            &self.home().join("config"),
            &self.home().join("server-current/bin/else-api"),
            Some(&user_home),
        )
    }

    fn identify(&self) -> Result<PathBuf, String> {
        self.identify_with(&[])
    }
}

#[test]
fn an_installer_server_is_updatable_on_the_data_directory_its_settings_name() {
    for data in ["data", "data-20261211T051929369Z-a5be1996"] {
        let layout = Layout::new(data);
        assert_eq!(layout.identify(), Ok(layout.home()), "{data}");
    }
}

#[test]
fn settings_naming_the_data_directory_under_tilde_expand_to_the_given_home() {
    let layout = Layout::new("data");
    std::fs::write(
        layout.home().join("config/.env"),
        "ELSE_DATA_DIR='~/.else/data'\n",
    )
    .unwrap();
    assert_eq!(layout.identify(), Ok(layout.home()));
}

#[test]
fn a_server_the_installer_cannot_update_says_why() {
    let layout = Layout::new("data");
    let other = layout.root.path().join("else-api");
    std::fs::write(&other, "").unwrap();
    let config = Config::load(&std::collections::HashMap::from([(
        "ELSE_DATA_DIR".to_owned(),
        layout.home().join("data").display().to_string(),
    )]))
    .unwrap();
    let user_home = layout.root.path().display().to_string();
    let refused = identify(
        &config,
        &layout.home().join("config"),
        &other,
        Some(&user_home),
    )
    .unwrap_err();
    assert!(refused.contains("server-current/bin/else-api"), "{refused}");
    let refused = identify(
        &config,
        &layout.home(),
        &layout.home().join("server-current/bin/else-api"),
        Some(&user_home),
    )
    .unwrap_err();
    assert!(refused.contains("config"), "{refused}");

    std::fs::create_dir(layout.home().join("data-elsewhere")).unwrap();
    let overridden = layout
        .identify_with(&[(
            "ELSE_DATA_DIR",
            layout.home().join("data-elsewhere").display().to_string(),
        )])
        .unwrap_err();
    assert!(overridden.contains("ELSE_DATA_DIR"), "{overridden}");

    let token = layout.home().join("token");
    std::fs::write(&token, "token").unwrap();
    let overridden = layout
        .identify_with(&[("OWNER_TOKEN_FILE", token.display().to_string())])
        .unwrap_err();
    assert!(overridden.contains("OWNER_TOKEN_FILE"), "{overridden}");

    layout.settings("../outside");
    let outside = layout.identify().unwrap_err();
    assert!(outside.contains("is outside"), "{outside}");
    layout.settings("data");

    for file in ["bin/elsebot", "src/install.sh"] {
        std::fs::rename(layout.home().join(file), layout.root.path().join("moved")).unwrap();
        let missing = layout.identify().unwrap_err();
        assert!(missing.contains(file), "{missing}");
        std::fs::rename(layout.root.path().join("moved"), layout.home().join(file)).unwrap();
    }
    assert_eq!(layout.identify(), Ok(layout.home()));
}

#[tokio::test]
async fn detached_installation_is_idempotent_and_status_survives_a_new_api_owner() {
    let fixture = Fixture::new(
        r#"
printf 'update invoked\n' >> "$ELSE_HOME/invocations"
printf 'installing %s\n' "$*"
while [ ! -f "$ELSE_HOME/finish" ]; do sleep .01; done
printf '#!/bin/sh\necho "else-api 999.0.0"\n' > "$ELSE_HOME/server-current/bin/else-api"
chmod +x "$ELSE_HOME/server-current/bin/else-api"
"#,
    )
    .await;
    let mut updater = fixture.updater();
    let request = request();
    let started = updater
        .start(request.clone(), &fixture.state)
        .await
        .unwrap();
    assert_eq!(started.operation.unwrap().state, RemoteState::Running);
    let repeated = updater
        .start(request.clone(), &fixture.state)
        .await
        .unwrap();
    assert_eq!(repeated.operation.unwrap().request_id, request.request_id);
    let other = updater
        .start(self::request(), &fixture.state)
        .await
        .unwrap_err();
    assert_eq!(other.code, "update_running");
    let conflict = updater
        .start(
            Request {
                version: "998.0.0".into(),
                ..request.clone()
            },
            &fixture.state,
        )
        .await
        .unwrap_err();
    assert_eq!(conflict.code, "request_conflict");
    std::fs::write(fixture.directory.path().join("finish"), "").unwrap();
    let operation = fixture.wait(request.request_id).await;
    assert_eq!(
        operation.state,
        RemoteState::Succeeded,
        "{}",
        operation.output
    );
    assert!(
        operation
            .output
            .contains("--yes --server-only --version 999.0.0")
    );
    let recovered = fixture.updater().snapshot().unwrap().operation.unwrap();
    assert_eq!(recovered.state, RemoteState::Succeeded);
    assert_eq!(recovered.request_id, request.request_id);
    assert_eq!(
        std::fs::read_to_string(fixture.directory.path().join("invocations"))
            .unwrap()
            .lines()
            .count(),
        1
    );
    let repeated = fixture
        .updater()
        .start(request, &fixture.state)
        .await
        .unwrap();
    assert_eq!(repeated.operation.unwrap().state, RemoteState::Succeeded);
}

#[tokio::test]
async fn installer_failure_and_interruption_remain_visible_after_restart() {
    let fixture = Fixture::new("printf 'fixture failure\\n'; exit 23\n").await;
    let request = request();
    fixture
        .updater()
        .start(request.clone(), &fixture.state)
        .await
        .unwrap();
    let failed = fixture.wait(request.request_id).await;
    assert_eq!(failed.state, RemoteState::Failed);
    assert!(failed.output.contains("fixture failure"));
    assert_eq!(
        fixture
            .updater()
            .snapshot()
            .unwrap()
            .operation
            .unwrap()
            .state,
        RemoteState::Failed
    );
    let job = fixture
        .directory
        .path()
        .join("run/server-updates")
        .join(request.request_id.to_string());
    std::fs::remove_file(job.join("result")).unwrap();
    std::fs::remove_file(job.join("pid")).unwrap();
    let record = Record {
        request_id: request.request_id,
        version: request.version,
        started: now() - START_GRACE - 1,
    };
    write_private(
        &job.join("request.json"),
        &serde_json::to_vec(&record).unwrap(),
    )
    .unwrap();
    let interrupted = fixture.updater().snapshot().unwrap().operation.unwrap();
    assert_eq!(interrupted.state, RemoteState::Failed);
    assert!(interrupted.error.unwrap().contains("stopped"));
}

#[tokio::test]
async fn invalid_versions_and_active_work_never_launch_an_installer() {
    let fixture = Fixture::new("exit 0\n").await;
    for version in [
        "0.0.1",
        crate::VERSION,
        "1.2.3;touch nope",
        "1.2.3-rc1",
        "01.2.3",
        "1.2",
    ] {
        let refused = fixture
            .updater()
            .start(
                Request {
                    version: version.into(),
                    ..request()
                },
                &fixture.state,
            )
            .await
            .unwrap_err();
        assert_eq!(refused.code, "invalid_version", "{version}");
    }
    let bot = Uuid::new_v4();
    let conversation = Uuid::new_v4();
    sqlx::query("INSERT INTO bots(id,name) VALUES(?,'Working')")
        .bind(bot)
        .execute(&fixture.state.db)
        .await
        .unwrap();
    sqlx::query("INSERT INTO conversations(id,bot_id) VALUES(?,?)")
        .bind(conversation)
        .bind(bot)
        .execute(&fixture.state.db)
        .await
        .unwrap();
    sqlx::query("INSERT INTO turns(id,bot_id,conversation_id,request_id,request_hash,turn_no,owner_item_id,provider_id,status) VALUES(?,?,?,?,zeroblob(32),1,?,'synthetic','running')")
        .bind(Uuid::new_v4()).bind(bot).bind(conversation).bind(Uuid::new_v4()).bind(Uuid::new_v4()).execute(&fixture.state.db).await.unwrap();
    let refused = fixture
        .updater()
        .start(request(), &fixture.state)
        .await
        .unwrap_err();
    assert_eq!(refused.code, "busy");
    assert!(!fixture.directory.path().join("run/server-updates").exists());
}

#[tokio::test]
async fn log_tails_are_bounded_and_private() {
    let fixture = Fixture::new("exit 42\n").await;
    let request = request();
    fixture
        .updater()
        .start(request.clone(), &fixture.state)
        .await
        .unwrap();
    fixture.wait(request.request_id).await;
    let job = fixture
        .directory
        .path()
        .join("run/server-updates")
        .join(request.request_id.to_string());
    std::fs::write(job.join("output.log"), vec![b'x'; OUTPUT_CAP as usize * 2]).unwrap();
    assert_eq!(
        fixture
            .updater()
            .snapshot()
            .unwrap()
            .operation
            .unwrap()
            .output
            .len(),
        OUTPUT_CAP as usize
    );
    for name in ["request.json", "worker.sh", "output.log", "result"] {
        assert_eq!(
            std::fs::metadata(job.join(name))
                .unwrap()
                .permissions()
                .mode()
                & 0o777,
            0o600,
            "{name}"
        );
    }
}
