use std::process::ExitCode;
use std::sync::Arc;

use anyhow::Context;
use clap::{Parser, Subcommand, ValueEnum};
use tokio::net::TcpListener;
use tracing_subscriber::EnvFilter;
use tracing_subscriber::{layer::SubscriberExt, util::SubscriberInitExt};

use else_api::config::{Config, ProcessEnv};
use else_api::runtime_lock::RuntimeLock;
use else_api::{credentials, db, http};
use tokio_util::sync::CancellationToken;

mod reset;

/// The else.bot API server.
#[derive(Parser)]
#[command(name = "else-api", version = else_api::VERSION)]
struct Cli {
    #[command(subcommand)]
    command: Option<Command>,
}

#[derive(Subcommand)]
enum Command {
    /// Apply pending migrations and run the API (the default)
    Serve,
    /// Provision missing credentials, apply migrations, and create the main
    /// bot and default provider profiles once; never replaces existing state
    Setup,
    /// Apply pending versioned migrations only
    Migrate,
    /// Capture one encrypted backup set now (the whole assistant when bot
    /// computers are available); `backup --database-only` captures just the
    /// database into the before-update folder, apart from the schedule and
    /// remote uploads
    Backup {
        #[arg(long)]
        database_only: bool,
    },
    /// Verify a backup set and restore it into new paths; NEW_DATA_DIR is
    /// required for sets with shared MCPs, projects, computers, or files
    Restore {
        set_dir: String,
        new_database_file: String,
        new_data_dir: Option<String>,
    },
    /// Write a local set, only the chunks it uses, and its secret key to
    /// stdout as a tar stream for `elsebot migrate`
    ExportSet { set_dir: String },
    /// Download a completed set from the configured bucket, then restore it
    RestoreRemote {
        set_id: String,
        new_database_file: String,
        new_data_dir: Option<String>,
    },
    /// Move an existing bot computer to a new guest image, keeping its files,
    /// environments, browser profile, and network profile (--network picks
    /// another); the old computer is kept stopped. --from-disk reads its disk
    /// without booting it and rebuilds it on IMAGE (its own by default) for
    /// this host, for a computer restored from another CPU architecture
    UpgradeComputer {
        bot_id: String,
        #[arg(required_unless_present = "from_disk")]
        image: Option<String>,
        #[arg(long, value_name = "PROFILE")]
        network: Option<String>,
        #[arg(long)]
        from_disk: bool,
    },
    /// Switch a bot back to the computer its last upgrade replaced
    RollbackComputer { bot_id: String },
    /// Erase this installation's local state (`reset --yes`); use `elsebot reset`
    Reset {
        #[arg(long, required = true)]
        yes: bool,
    },
    /// Erase local state without setup (`remove-state --yes`); used by
    /// `elsebot remove`
    RemoveState {
        #[arg(long, required = true)]
        yes: bool,
    },
    /// Print this build's version
    Version,
    /// Print representative bot instructions, tool schemas, and byte counts as
    /// JSON for the main bot's owner turn, or for the given kind of turn
    Context { kind: Option<ContextKind> },
}

#[derive(Clone, Copy, ValueEnum)]
enum ContextKind {
    /// The owner turn of a bot that read GitHub's skill and tool index before
    McpRead,
    /// A task delegated to another bot for an owner request
    DelegatedTask,
    /// A task delegated during a routine run
    DelegatedRoutineTask,
    /// A bot woken by new mail
    MailEvent,
    /// A task answered with an owner's card answer
    DelegatedAnswerTask,
    /// A task one hop deep, which may hand part of its work on
    HandingTask,
    /// A task an incoming-mail turn handed on to another bot
    EmailTask,
}

fn context_turn(kind: Option<ContextKind>) -> http::context::Turn {
    use http::context::Turn;
    match kind {
        None => Turn::Owner,
        Some(ContextKind::McpRead) => Turn::McpRead,
        Some(ContextKind::DelegatedTask) => Turn::DelegatedTask,
        Some(ContextKind::DelegatedRoutineTask) => Turn::RoutineTask,
        Some(ContextKind::MailEvent) => Turn::MailEvent,
        Some(ContextKind::DelegatedAnswerTask) => Turn::AnsweredTask,
        Some(ContextKind::HandingTask) => Turn::HandingTask,
        Some(ContextKind::EmailTask) => Turn::EmailTask,
    }
}

fn main() -> ExitCode {
    match std::env::args().nth(1).as_deref() {
        Some(else_visual::isolate::WORKER_ARG) => else_visual::isolate::run_worker(),
        Some(else_api::connectors::documents::pdf::WORKER_ARG) => {
            else_api::connectors::documents::pdf::run_worker()
        }
        Some(else_api::host_jobs::supervisor::WORKER_ARG) => {
            else_api::host_jobs::supervisor::run_worker()
        }
        _ => {}
    }
    else_visual::isolate::use_this_executable();
    else_api::connectors::documents::pdf::use_this_executable();
    else_api::host_jobs::supervisor::use_this_executable();
    let command = Cli::parse().command.unwrap_or(Command::Serve);
    match command {
        Command::Context { kind } => {
            println!("{}", http::context::export(context_turn(kind)));
            return ExitCode::SUCCESS;
        }
        Command::Version => {
            println!("else-api {}", else_api::VERSION);
            return ExitCode::SUCCESS;
        }
        _ => {}
    }
    if let Err(err) = dotenvy::dotenv()
        && !err.not_found()
    {
        let detail = match &err {
            dotenvy::Error::LineParse(_, index) => format!("parse error near byte {index}"),
            dotenvy::Error::Io(io) => io.to_string(),
            _ => "unreadable".to_owned(),
        };
        eprintln!("error: invalid .env file: {detail}");
        return ExitCode::FAILURE;
    }
    tracing_subscriber::registry()
        .with(
            EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("info,sqlx=warn")),
        )
        .with(tracing_subscriber::filter::filter_fn(|metadata| {
            !else_api::connectors::sensitive_log_target(metadata.target())
        }))
        .with(tracing_subscriber::fmt::layer().with_writer(std::io::stderr))
        .init();

    let result = match command {
        Command::Serve => run_serve(),
        Command::Backup { database_only } => run_backup(database_only),
        Command::Restore {
            set_dir,
            new_database_file,
            new_data_dir,
        } => run_restore(&set_dir, &new_database_file, new_data_dir.as_deref()),
        Command::ExportSet { set_dir } => run_export_set(&set_dir),
        Command::RestoreRemote {
            set_id,
            new_database_file,
            new_data_dir,
        } => run_restore_remote(&set_id, &new_database_file, new_data_dir.as_deref()),
        Command::UpgradeComputer {
            bot_id,
            image,
            network,
            from_disk,
        } => {
            let change = match (image, from_disk) {
                (image, true) => Change::FromDisk(image),
                (Some(image), false) => Change::Image(image),
                (None, false) => unreachable!("clap requires an image without --from-disk"),
            };
            run_upgrade_computer(&bot_id, change, network.as_deref())
        }
        Command::RollbackComputer { bot_id } => {
            run_upgrade_computer(&bot_id, Change::Rollback, None)
        }
        Command::Setup => run_setup(),
        Command::Reset { .. } => run_reset(true),
        Command::RemoveState { .. } => run_reset(false),
        Command::Migrate => run_migrate(),
        Command::Version | Command::Context { .. } => unreachable!("handled before setup"),
    };
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(err) => {
            eprintln!("error: {err:#}");
            ExitCode::FAILURE
        }
    }
}

fn load_config() -> anyhow::Result<Config> {
    Config::load(&ProcessEnv).context("invalid configuration")
}

fn runtime() -> anyhow::Result<tokio::runtime::Runtime> {
    tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .context("starting async runtime")
}

fn lock(config: &Config) -> anyhow::Result<RuntimeLock> {
    Ok(else_api::runtime_lock::acquire(
        &config.data_dir,
        &config.database_url,
    )?)
}

async fn database(config: &Config) -> anyhow::Result<sqlx::SqlitePool> {
    let pool = db::connect(&config.database_url).await?;
    db::migrate(&pool).await?;
    Ok(pool)
}

fn backup_parts(
    config: &else_api::config::Config,
) -> anyhow::Result<(
    else_api::backup::DatabaseParams,
    Arc<credentials::SecretKey>,
)> {
    let params = else_api::backup::DatabaseParams::parse(config.database_url.expose())?;
    let key = credentials::load_secret_key(&config.secret_key)?;
    Ok((params, Arc::new(key)))
}

/// Capture one set now. The API must be stopped (its singleton lock is
/// taken here), so the set covers the database and every bot computer at one
/// checkpoint; a running API backs up on its own schedule.
///
/// `database_only` is the installer's rollback point before migrations. Its
/// sets live in their own folder so they neither postpone the scheduled
/// whole-assistant set nor count toward its retention, and are never uploaded.
fn run_backup(database_only: bool) -> anyhow::Result<()> {
    let config = load_config()?;
    let _lock = lock(&config)
        .context("the API is running; it backs up on its schedule (or stop it first)")?;
    let (_, key) = backup_parts(&config)?;
    runtime()?.block_on(async {
        let pool = database(&config).await?;
        if database_only {
            let mut backup = config.backup.clone();
            backup.dir = backup.dir.join(else_api::backup::BEFORE_UPDATE_DIR);
            backup.keep = else_api::backup::BEFORE_UPDATE_KEEP;
            let summary = else_api::backup::worker::BackupWorker::new(pool, key, backup)
                .with_coordinator(else_api::backup::capture::Coordinator {
                    exclusive: true,
                    ..Default::default()
                })
                .run_local_until(&CancellationToken::new())
                .await?;
            println!("backup set: {}", summary.path.display());
            println!("coverage: {}", summary.manifest.coverage.note);
            return Ok(());
        }
        let computers = else_api::runtime::open_computers(&config, &pool, None)
            .await?
            .manager()
            .cloned();
        let mut worker = else_api::backup::worker::BackupWorker::new(
            pool.clone(),
            key.clone(),
            config.backup.clone(),
        )
        .with_coordinator(else_api::backup::capture::Coordinator {
            turns: None,
            computers,
            drain: std::time::Duration::from_secs(0),
            exclusive: true,
            projects_dir: Some(config.bots_dir.clone()),
            mcp_dir: Some(config.data_dir.join("mcp")),
        });
        let saved = else_api::backup::settings::load_or_seed(&pool, &key, &config).await?;
        if let Some(destination) = saved.destination {
            worker = worker.with_replicator(else_api::backup::replicate::Replicator::new(
                else_api::backup::s3::S3::new(destination.s3_config())?,
                pool.clone(),
                saved.keep,
            ));
        }
        let summary = worker.run_once().await?;
        println!("backup set: {}", summary.path.display());
        println!("coverage: {}", summary.manifest.coverage.note);
        match &summary.remote {
            Some(Ok(stats)) => println!(
                "remote: {} sets replicated, {} new chunks and {} bytes uploaded",
                stats.completed.len(),
                stats.uploaded,
                stats.uploaded_bytes
            ),
            Some(Err(err)) => println!("remote: failed ({err}); the local set is complete"),
            None => {}
        }
        Ok(())
    })
}

/// What `run_upgrade_computer` does to a bot's computer.
enum Change {
    Image(String),
    FromDisk(Option<String>),
    Rollback,
}

/// Upgrade, rebuild from its disk, or roll back a bot's computer. The API
/// must be stopped: its singleton lock is taken here, so nothing uses the
/// computer meanwhile.
fn run_upgrade_computer(bot: &str, change: Change, network: Option<&str>) -> anyhow::Result<()> {
    let bot_id: uuid::Uuid = bot.parse().context("the bot ID is not a UUID")?;
    let config = load_config()?;
    let _lock =
        lock(&config).context("the API is running; stop it before changing a computer's image")?;
    runtime()?.block_on(async {
        let pool = database(&config).await?;
        let manager = match else_api::runtime::open_computers(&config, &pool, None).await? {
            else_api::runtime::Computers::Ready(manager) => manager,
            else_api::runtime::Computers::Unavailable(reason) => anyhow::bail!(reason),
        };
        manager.settle_offline(bot_id).await?;
        let (report, done) = match &change {
            Change::Image(image) => (
                manager.upgrade_image(bot_id, image, network).await?,
                "upgraded",
            ),
            Change::FromDisk(image) => (
                manager
                    .upgrade_from_disk(bot_id, image.as_deref(), network)
                    .await?,
                "rebuilt from its disk",
            ),
            Change::Rollback => (manager.rollback_upgrade(bot_id).await?, "rolled back"),
        };
        println!(
            "{done} {} -> {} ({} -> {})",
            report.from_runtime_name, report.to_runtime_name, report.from_image, report.to_image,
        );
        if !matches!(change, Change::Rollback) {
            println!(
                "copied {} bytes (SHA-256 {}); the previous computer is kept stopped",
                report.data_bytes, report.data_sha256
            );
            println!("image: {}", report.image_description);
            if !report.unrestored_packages.is_empty() {
                println!(
                    "not installed again: {}",
                    report.unrestored_packages.join(" ")
                );
            }
        }
        Ok(())
    })
}

/// Download a completed remote set, then restore it like a local one.
fn run_restore_remote(
    set_id: &str,
    target: &str,
    new_data_dir: Option<&str>,
) -> anyhow::Result<()> {
    let config = load_config()?;
    let (_, key) = backup_parts(&config)?;
    let downloads = config.data_dir.join("restore-download");
    let saved = runtime()?.block_on(async {
        let params = else_api::backup::DatabaseParams::parse(config.database_url.expose())?;
        if !params.options.get_filename().exists() {
            return Ok::<_, anyhow::Error>(None);
        }
        let pool = sqlx::sqlite::SqlitePoolOptions::new()
            .max_connections(1)
            .connect_with(params.options.read_only(true).create_if_missing(false))
            .await?;
        let exists: i64 =
            sqlx::query_scalar("SELECT COUNT(*) FROM sqlite_schema WHERE name = 'backup_settings'")
                .fetch_one(&pool)
                .await?;
        let saved = if exists > 0 {
            else_api::backup::settings::load(&pool, &key).await?
        } else {
            None
        };
        pool.close().await;
        Ok(saved)
    });
    let saved = match saved {
        Ok(saved) => saved,
        Err(_) if config.s3.is_some() => {
            tracing::warn!("saved backup settings could not be read; using the environment destination for restore");
            None
        }
        Err(error) => return Err(error.context("saved backup settings could not be read; set ELSE_S3_* to restore without the source database")),
    };
    let destination = match saved {
        Some(settings) => settings.destination.map(|d| d.s3_config()),
        None => config.s3.clone(),
    }
    .context("no bucket is configured; configure remote backups in Settings or set ELSE_S3_*")?;
    let s3 = else_api::backup::s3::S3::new(destination)?;
    let set_dir = runtime()?.block_on(else_api::backup::replicate::download_set(
        &s3,
        set_id,
        &downloads,
        &key,
        config.backup.max_bytes,
    ))?;
    let result = run_restore(&set_dir.display().to_string(), target, new_data_dir);
    let _ = std::fs::remove_dir_all(&set_dir);
    result
}

/// Stream a set for another machine; the API may keep running, since a
/// completed set never changes.
fn run_export_set(set_dir: &str) -> anyhow::Result<()> {
    use std::os::fd::AsFd;
    use std::os::unix::fs::FileTypeExt;
    let stdout = std::fs::File::from(std::io::stdout().as_fd().try_clone_to_owned()?);
    let kind = stdout.metadata()?.file_type();
    anyhow::ensure!(
        kind.is_fifo() || kind.is_socket(),
        "export-set writes the secret key with the set; pipe it to another program, such as ssh, \
         since a terminal or a file could expose the key"
    );
    let config = load_config()?;
    let (_, key) = backup_parts(&config)?;
    let chunks = else_api::backup::export::export(
        std::path::Path::new(set_dir),
        &key,
        std::io::BufWriter::new(std::io::stdout().lock()),
    )?;
    eprintln!("exported {set_dir} with {chunks} chunks");
    Ok(())
}

/// Restore a verified set into a new database (and, for bot computers, a
/// new installation directory with its own runtime home). The API is not
/// started and nothing existing is changed; point the API at the new
/// database and directory explicitly.
fn run_restore(set_dir: &str, target: &str, new_data_dir: Option<&str>) -> anyhow::Result<()> {
    let config = load_config()?;
    let (params, key) = backup_parts(&config)?;
    let new_dir = new_data_dir.map(std::path::PathBuf::from);
    if let Some(dir) = &new_dir {
        anyhow::ensure!(
            dir.is_absolute(),
            "the new installation directory must be absolute"
        );
        use std::os::unix::fs::DirBuilderExt;
        std::fs::DirBuilder::new()
            .mode(0o700)
            .create(dir)
            .with_context(|| {
                format!(
                    "{} cannot be created as new; nothing was changed",
                    dir.display()
                )
            })?;
        let written = credentials::write_secret_key(&dir.join("secret-key"), &key)
            .and_then(|_| credentials::provision_owner_token(&dir.join("owner-token")).map(|_| ()));
        if let Err(err) = written {
            let _ = std::fs::remove_dir_all(dir);
            return Err(err.into());
        }
    }
    let result = runtime()?.block_on(async {
        let runtime: Option<Arc<dyn else_api::computers::ComputerRuntime>> = match &new_dir {
            Some(dir) => {
                match else_api::computers::runtime::Msb::detect(dir, config.msb_bin.clone()) {
                    Ok(msb) => Some(Arc::new(msb)),
                    Err(err) => {
                        eprintln!("bot computers cannot be restored here: {err}");
                        None
                    }
                }
            }
            None => None,
        };
        let report =
            else_api::backup::restore::restore(else_api::backup::restore::RestoreRequest {
                set_dir: std::path::Path::new(set_dir),
                key: &key,
                server: &params,
                target_database: target,
                staging_parent: &config.data_dir.join("restore-staging"),
                max_bytes: config.backup.max_bytes,
                computers: match (&runtime, &new_dir) {
                    (runtime, Some(dir)) => Some(else_api::backup::restore::ComputerTarget {
                        runtime: runtime.clone(),
                        data_dir: dir,
                    }),
                    _ => None,
                },
            })
            .await?;
        println!("restored set {} into database {target}", report.set_id);
        if let Some(dir) = &new_dir {
            println!("new installation directory: {}", dir.display());
            let projects = else_api::backup::restore::projects_dir(dir);
            if projects.exists() {
                println!(
                    "bot project directories: {} (set ELSE_BOTS_DIR to it; restored computers \
                     mount them from there)",
                    projects.display()
                );
            }
        }
        println!("migration version: {}", report.migration_version);
        println!("coverage: {}", report.manifest.coverage.note);
        let host = else_api::computers::runtime::host_arch();
        for computer in &report.foreign_computers {
            println!(
                "warning: bot {bot}'s computer was built for {arch}, and this host is {host}; \
                 none of its programs run here. With the API pointed at the new database and \
                 directory, and stopped, run: else-api upgrade-computer --from-disk {bot}",
                bot = computer.bot_id,
                arch = computer.arch,
            );
        }
        for (image, error) in &report.stale_images {
            println!(
                "warning: {image} could not be fetched for {host} ({error}); new computers \
                 would use the restored copy until `else-api upgrade-computer --from-disk` \
                 fetches it"
            );
        }
        anyhow::Ok(())
    });
    if let Err(err) = &result {
        let leftover = err
            .downcast_ref::<else_api::backup::BackupError>()
            .is_some_and(|e| matches!(e, else_api::backup::BackupError::Leftover(_)));
        if let Some(dir) = new_dir.as_ref().filter(|_| !leftover) {
            let _ = std::fs::remove_dir_all(dir);
        }
    }
    result
}

fn run_migrate() -> anyhow::Result<()> {
    let config = load_config()?;
    let _lock = lock(&config)?;
    runtime()?.block_on(async {
        database(&config).await?;
        println!("migrations: up to date");
        Ok(())
    })
}

/// Explicit installation setup. Creates only what is missing and reports
/// paths, never credential values.
fn run_setup() -> anyhow::Result<()> {
    let config = load_config()?;
    let _lock = lock(&config)?;
    setup(&config)
}

fn run_reset(reinitialize: bool) -> anyhow::Result<()> {
    let config = load_config()?;
    let home =
        std::env::var_os("ELSE_HOME").context("use `elsebot reset` to select an installation")?;
    let plan = reset::ResetPlan::new(std::path::Path::new(&home), &config)?;
    let _lock = lock(&config).context("stop the API before resetting this installation")?;
    else_api::providers::host::Host::new(&config.data_dir, &config.bots_dir).sweep_orphans()?;
    runtime()?.block_on(plan.stop_computers(&config))?;
    plan.erase()?;
    if reinitialize {
        setup(&config)?;
        println!("Reset complete. Open else.bot and choose Start local to begin again.");
    }
    Ok(())
}

fn setup(config: &Config) -> anyhow::Result<()> {
    use credentials::Provisioned;
    let describe = |what: &str, result: Provisioned, location: String| {
        let state = match result {
            Provisioned::Created => "created",
            Provisioned::Existing => "kept existing",
            Provisioned::FromEnvironment => "validated from environment",
        };
        println!("{what}: {state} ({location})");
    };
    let token = credentials::provision_owner_token(&config.owner_token_file)?;
    describe(
        "owner token",
        token,
        config.owner_token_file.display().to_string(),
    );
    let key = credentials::provision_secret_key(&config.secret_key)?;
    let location = match &config.secret_key {
        credentials::SecretKeySource::Env(_) => "SECRET_KEY".to_owned(),
        credentials::SecretKeySource::File(path) => path.display().to_string(),
    };
    describe("secret key", key, location);

    runtime()?.block_on(async {
        let pool = database(config).await?;
        let report = db::installation::setup(&pool).await?;
        for provider in &report.seeded_profiles {
            println!("provider profile {provider}: created default");
        }
        match report.main_bot {
            db::installation::MainBot::Created(id) => println!("main bot: created ({id})"),
            db::installation::MainBot::AlreadyInstalled(Some(id)) => {
                println!("main bot: installation already set up; default bot {id} kept")
            }
            db::installation::MainBot::AlreadyInstalled(None) => {
                println!("main bot: installation already set up; no default bot (kept empty)")
            }
        }
        Ok(())
    })
}

fn run_serve() -> anyhow::Result<()> {
    let config = load_config()?;
    let lock = lock(&config)?;
    let owner_token = credentials::load_owner_token(&config.owner_token_file)?;
    let secret_key = Arc::new(credentials::load_secret_key(&config.secret_key)?);
    runtime()?.block_on(async {
        let shutdown = install_shutdown_signals()?;
        let pool = database(&config).await?;
        db::installation::check_installed(&pool).await?;
        let listener = TcpListener::bind(config.bind)
            .await
            .with_context(|| format!("binding {}", config.bind))?;
        let config = Config {
            bind: listener.local_addr()?,
            ..config
        };
        let parts =
            else_api::runtime::Parts::production(&config, owner_token, secret_key, pool).await;
        let (state, background) =
            else_api::runtime::start(&config, parts, CancellationToken::new()).await?;
        let published = match lock.publish(config.bind) {
            Ok(published) => published,
            Err(err) => {
                background.stop().await;
                return Err(err.into());
            }
        };
        let result = serve(&config, listener, state, shutdown).await;
        drop(published);
        background.stop().await;
        drop(lock);
        tracing::info!("API stopped");
        result
    })
}

async fn serve(
    config: &Config,
    listener: TcpListener,
    state: Arc<http::AppState>,
    shutdown: impl std::future::Future<Output = ()>,
) -> anyhow::Result<()> {
    tracing::info!(addr = %listener.local_addr()?, "API listening");

    let app = http::router(config, state.clone());
    let (stop_tx, mut stop_rx) = tokio::sync::watch::channel(false);
    let port = config.bind.port();
    let mut servers = tokio::task::JoinSet::new();
    servers.spawn(serve_listener(listener, app.clone(), stop_rx.clone()));
    let mut server = tokio::spawn(async move {
        let mut listening = std::collections::HashSet::new();
        let mut discovery = tokio::time::interval(std::time::Duration::from_secs(15));
        loop {
            tokio::select! {
                result = servers.join_next() => {
                    result.context("no HTTP listeners")?.context("HTTP listener task")??;
                    break;
                }
                _ = async { let _ = stop_rx.wait_for(|stop| *stop).await; } => break,
                _ = discovery.tick() => {
                    if let Ok(tailnet) = else_tailnet::Status::read().await {
                        for ip in tailnet.local_ips() {
                            if listening.contains(&ip) { continue; }
                            let addr = std::net::SocketAddr::new(ip, port);
                            match TcpListener::bind(addr).await {
                                Ok(listener) => {
                                    tracing::info!(%addr, "Tailscale API listening");
                                    servers.spawn(serve_listener(listener, app.clone(), stop_rx.clone()));
                                    listening.insert(ip);
                                }
                                Err(err) => {
                                    tracing::warn!(%addr, %err, "could not listen on Tailscale");
                                }
                            }
                        }
                    }
                }
            }
        }
        while let Some(result) = servers.join_next().await {
            result.context("HTTP listener task")??;
        }
        Ok::<_, anyhow::Error>(())
    });

    tokio::select! {
        result = &mut server => {
            return result.context("server task")?.context("serving HTTP");
        }
        () = shutdown => {}
    }
    tracing::info!("shutdown requested; draining connections");
    let streams = state.stop_desktop_streams();
    let _ = stop_tx.send(true);
    let deadline = tokio::time::Instant::now() + config.shutdown_grace;
    if tokio::time::timeout_at(deadline, streams).await.is_err() {
        tracing::warn!(
            grace_secs = config.shutdown_grace.as_secs(),
            "grace period elapsed before every desktop stream released its input"
        );
    }
    match tokio::time::timeout_at(deadline, &mut server).await {
        Ok(result) => result.context("server task")?.context("serving HTTP")?,
        Err(_) => {
            tracing::warn!(
                grace_secs = config.shutdown_grace.as_secs(),
                "grace period elapsed; closing remaining connections"
            );
            server.abort();
        }
    }
    Ok(())
}

async fn serve_listener(
    listener: TcpListener,
    app: axum::Router,
    mut stop: tokio::sync::watch::Receiver<bool>,
) -> std::io::Result<()> {
    let app = app.layer(axum::Extension(http::auth::ListenerIp(
        listener.local_addr()?.ip(),
    )));
    axum::serve(listener, app)
        .with_graceful_shutdown(async move {
            let _ = stop.wait_for(|stop| *stop).await;
        })
        .await
}

fn install_shutdown_signals() -> anyhow::Result<impl std::future::Future<Output = ()>> {
    use tokio::signal::unix::{SignalKind, signal};
    let mut term = signal(SignalKind::terminate()).context("installing SIGTERM handler")?;
    let mut interrupt = signal(SignalKind::interrupt()).context("installing SIGINT handler")?;
    Ok(async move {
        tokio::select! {
            _ = term.recv() => {}
            _ = interrupt.recv() => {}
        }
    })
}

#[cfg(test)]
mod tests {
    use clap::CommandFactory as _;

    use super::*;

    #[test]
    fn the_installer_finds_what_it_greps_for_in_help_and_version() {
        let help = Cli::command().render_long_help().to_string();
        assert!(help.contains("backup --database-only"), "{help}");
        assert!(help.contains("remove-state --yes"), "{help}");
        assert_eq!(
            Cli::command().render_version(),
            format!("else-api {}\n", else_api::VERSION)
        );
        Cli::command().debug_assert();
    }

    #[test]
    fn commands_keep_their_arguments_and_refuse_a_missing_confirmation() {
        let parse = |args: &[&str]| Cli::try_parse_from([&["else-api"], args].concat());
        assert!(parse(&[]).unwrap().command.is_none());
        assert!(matches!(
            parse(&["upgrade-computer", "b", "img", "--network", "p"]).unwrap().command,
            Some(Command::UpgradeComputer { network: Some(p), from_disk: false, .. }) if p == "p"
        ));
        assert!(matches!(
            parse(&["upgrade-computer", "--from-disk", "b"])
                .unwrap()
                .command,
            Some(Command::UpgradeComputer {
                image: None,
                from_disk: true,
                ..
            })
        ));
        assert!(parse(&["upgrade-computer", "b"]).is_err());
        assert!(matches!(
            parse(&["upgrade-computer", "--from-disk", "b", "img"]).unwrap().command,
            Some(Command::UpgradeComputer { image: Some(i), from_disk: true, .. }) if i == "img"
        ));
        assert!(matches!(
            parse(&["context", "delegated-routine-task"])
                .unwrap()
                .command,
            Some(Command::Context {
                kind: Some(ContextKind::DelegatedRoutineTask)
            })
        ));
        assert!(parse(&["reset"]).is_err());
        assert!(parse(&["restore", "only-one"]).is_err());
        assert!(parse(&["serve", "extra"]).is_err());
    }
}
