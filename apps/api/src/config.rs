//! Validated process configuration read from the environment.
//!
//! Validation happens before any file, database, or listener is touched, so an
//! invalid configuration exits without creating or replacing saved data.

use std::net::SocketAddr;
use std::path::PathBuf;
use std::time::Duration;

use crate::credentials::SecretKeySource;

/// Default loopback listener for the owner API: the development port.
/// Installations set `ELSE_API_BIND` to 127.0.0.1:7878 explicitly, so a
/// development API and an installed one on the same machine do not collide.
pub const DEFAULT_BIND: &str = "127.0.0.1:7879";
const DEFAULT_MAX_BODY_BYTES: usize = 64 * 1024;
const DEFAULT_SHUTDOWN_GRACE_SECS: u64 = 10;
const GITHUB_OAUTH: Option<(&str, &str)> = include!(concat!(env!("OUT_DIR"), "/github_oauth.rs"));

/// SQLite connection URL. It is never
/// printed through `Debug` or error messages.
#[derive(Clone)]
pub struct DatabaseUrl(String);

impl DatabaseUrl {
    pub fn new(url: String) -> Self {
        Self(url)
    }

    pub fn expose(&self) -> &str {
        &self.0
    }
}

impl std::fmt::Debug for DatabaseUrl {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("DatabaseUrl(<redacted>)")
    }
}

#[derive(Debug, Clone)]
pub struct Config {
    /// SQLite URL, defaulting to `<data_dir>/else.sqlite3`.
    pub database_url: DatabaseUrl,
    pub bind: SocketAddr,
    /// Private runtime storage: credentials, the singleton lock, and bot
    /// session directories.
    pub data_dir: PathBuf,
    /// Root of the bots' project directories (`<bots_dir>/<bot id>`): where
    /// provider CLIs start on the host, mounted into each bot's computer.
    pub bots_dir: PathBuf,
    pub owner_token_file: PathBuf,
    pub secret_key: SecretKeySource,
    pub max_body_bytes: usize,
    pub shutdown_grace: Duration,
    /// Expose the deterministic synthetic provider (tests and demos).
    pub synthetic_provider: bool,
    /// Provider turns running at once across all bots. Background work
    /// uses at most one fewer, so the owner's messages never wait on it
    /// (except at 1, where everything shares the one slot).
    pub max_active_turns: usize,
    /// Explicit Codex CLI path; otherwise `codex` on `PATH`.
    pub codex_bin: Option<PathBuf>,
    /// The Claude Code CLI (`ELSE_CLAUDE_BIN`), else `claude` on `PATH`.
    pub claude_bin: Option<PathBuf>,
    /// Grok CLI path; otherwise `grok` on `PATH`. A script in either place
    /// gives way to the binary installed in `GROK_HOME`.
    pub grok_bin: Option<PathBuf>,
    /// Cursor CLI path; otherwise the one Cursor's installer links in
    /// `~/.local/bin`, else `cursor-agent` on `PATH`.
    pub cursor_bin: Option<PathBuf>,
    /// Antigravity CLI path (`ELSE_ANTIGRAVITY_BIN`); otherwise `agy` on `PATH`.
    pub antigravity_bin: Option<PathBuf>,
    /// OpenCode CLI path (`ELSE_OPENCODE_BIN`); otherwise `opencode` on `PATH`.
    pub opencode_bin: Option<PathBuf>,
    /// Explicit `msb` path; otherwise `PATH` or `~/.microsandbox/bin`.
    pub msb_bin: Option<PathBuf>,
    pub computers: crate::computers::ComputerConfig,
    /// Encrypted local database backups.
    pub backup: crate::backup::capture::BackupConfig,
    /// Bucket replication of completed sets, when configured.
    pub s3: Option<crate::backup::s3::S3Config>,
    pub github_oauth: Option<std::sync::Arc<crate::mcp::oauth::RegisteredClient>>,
}

#[derive(Debug, thiserror::Error)]
pub enum ConfigError {
    #[error("{name}: {reason}")]
    Invalid { name: &'static str, reason: String },
}

fn invalid(name: &'static str, reason: impl Into<String>) -> ConfigError {
    ConfigError::Invalid {
        name,
        reason: reason.into(),
    }
}

/// Source of configuration values. Tests supply a map; the binary reads the
/// process environment.
pub trait Source {
    fn get(&self, name: &str) -> Option<String>;
}

pub struct ProcessEnv;

impl Source for ProcessEnv {
    fn get(&self, name: &str) -> Option<String> {
        std::env::var(name).ok()
    }
}

impl Source for std::collections::HashMap<String, String> {
    fn get(&self, name: &str) -> Option<String> {
        self.get(name).cloned()
    }
}

/// The data directory and owner token file a source names, resolved as
/// [`Config::load`] resolves them.
pub(crate) fn data_paths(source: &dyn Source) -> Result<(PathBuf, PathBuf), ConfigError> {
    let home = source.get("HOME").filter(|v| !v.is_empty());
    let data_dir = match source.get("ELSE_DATA_DIR") {
        Some(dir) => absolute_path("ELSE_DATA_DIR", dir, home.as_deref())?,
        None => default_data_dir(source)?,
    };
    let owner_token_file = match source.get("OWNER_TOKEN_FILE") {
        Some(path) => absolute_path("OWNER_TOKEN_FILE", path, home.as_deref())?,
        None => data_dir.join("owner-token"),
    };
    Ok((data_dir, owner_token_file))
}

impl Config {
    pub fn load(source: &dyn Source) -> Result<Self, ConfigError> {
        let bind = parse_bind(source.get("ELSE_API_BIND").as_deref())?;
        let home = source.get("HOME").filter(|v| !v.is_empty());
        let resolve = |name: &'static str, value| absolute_path(name, value, home.as_deref());
        let (data_dir, owner_token_file) = data_paths(source)?;
        let bots_dir = match source.get("ELSE_BOTS_DIR") {
            Some(dir) => resolve("ELSE_BOTS_DIR", dir)?,
            None => data_dir.join("projects"),
        };
        let secret_key = match source.get("SECRET_KEY") {
            Some(value) => SecretKeySource::Env(value),
            None => SecretKeySource::File(match source.get("SECRET_KEY_FILE") {
                Some(path) => resolve("SECRET_KEY_FILE", path)?,
                None => data_dir.join("secret-key"),
            }),
        };
        let max_body_bytes = parse_number(
            source,
            "ELSE_MAX_BODY_BYTES",
            DEFAULT_MAX_BODY_BYTES as u64,
            1024,
            1024 * 1024,
        )? as usize;
        let shutdown_grace = Duration::from_secs(parse_number(
            source,
            "ELSE_SHUTDOWN_GRACE_SECS",
            DEFAULT_SHUTDOWN_GRACE_SECS,
            1,
            120,
        )?);
        let synthetic_provider = parse_bool(source, "ELSE_SYNTHETIC_PROVIDER")?;
        let max_active_turns = parse_number(source, "ELSE_MAX_ACTIVE_TURNS", 3, 1, 32)? as usize;
        let codex_bin = match source.get("ELSE_CODEX_BIN") {
            Some(path) => Some(resolve("ELSE_CODEX_BIN", path)?),
            None => None,
        };
        let claude_bin = match source.get("ELSE_CLAUDE_BIN") {
            Some(path) => Some(resolve("ELSE_CLAUDE_BIN", path)?),
            None => None,
        };
        let grok_bin = match source.get("ELSE_GROK_BIN") {
            Some(path) => Some(resolve("ELSE_GROK_BIN", path)?),
            None => None,
        };
        let cursor_bin = match source.get("ELSE_CURSOR_BIN") {
            Some(path) => Some(resolve("ELSE_CURSOR_BIN", path)?),
            None => None,
        };
        let antigravity_bin = match source.get("ELSE_ANTIGRAVITY_BIN") {
            Some(path) => Some(resolve("ELSE_ANTIGRAVITY_BIN", path)?),
            None => None,
        };
        let opencode_bin = match source.get("ELSE_OPENCODE_BIN") {
            Some(path) => Some(resolve("ELSE_OPENCODE_BIN", path)?),
            None => None,
        };
        let msb_bin = match source.get("ELSE_MSB_BIN") {
            Some(path) => Some(resolve("ELSE_MSB_BIN", path)?),
            None => None,
        };
        let github_oauth = github_oauth(source, GITHUB_OAUTH)?;
        let backup = crate::backup::capture::BackupConfig {
            dir: match source.get("ELSE_BACKUP_DIR") {
                Some(path) => resolve("ELSE_BACKUP_DIR", path)?,
                None => data_dir.join("backups"),
            },
            keep: parse_number(source, "ELSE_BACKUP_KEEP", 7, 1, 1000)? as usize,
            max_bytes: parse_number(
                source,
                "ELSE_BACKUP_MAX_BYTES",
                8 * 1024 * 1024 * 1024,
                1024 * 1024,
                1 << 44,
            )?,
            cadence: match source.get("ELSE_BACKUP_INTERVAL_SECS") {
                None => crate::backup::capture::Cadence::Daily,
                Some(_) => {
                    match parse_number(source, "ELSE_BACKUP_INTERVAL_SECS", 0, 0, 30 * 86_400)? {
                        0 => crate::backup::capture::Cadence::Off,
                        secs => crate::backup::capture::Cadence::Every(Duration::from_secs(secs)),
                    }
                }
            },
        };
        let s3 = match (
            source.get("ELSE_S3_ENDPOINT"),
            source.get("ELSE_S3_BUCKET"),
            source.get("ELSE_S3_ACCESS_KEY_ID"),
            source.get("ELSE_S3_SECRET_ACCESS_KEY"),
        ) {
            (Some(endpoint), Some(bucket), Some(access), Some(secret)) => {
                if !(endpoint.starts_with("https://") || endpoint.starts_with("http://")) {
                    return Err(invalid("ELSE_S3_ENDPOINT", "expected an http(s) URL"));
                }
                Some(crate::backup::s3::S3Config {
                    endpoint,
                    region: source
                        .get("ELSE_S3_REGION")
                        .unwrap_or_else(|| "auto".into()),
                    bucket,
                    prefix: source
                        .get("ELSE_S3_PREFIX")
                        .unwrap_or_else(|| "else-backups/".into()),
                    access_key_id: access,
                    secret_access_key: zeroize::Zeroizing::new(secret),
                    path_style: !matches!(
                        source.get("ELSE_S3_PATH_STYLE").as_deref(),
                        Some("0" | "false")
                    ),
                })
            }
            (None, None, None, None) => None,
            _ => {
                return Err(invalid(
                    "ELSE_S3_ENDPOINT",
                    "set ELSE_S3_ENDPOINT, ELSE_S3_BUCKET, ELSE_S3_ACCESS_KEY_ID, and \
                     ELSE_S3_SECRET_ACCESS_KEY together",
                ));
            }
        };
        let defaults = crate::computers::ComputerConfig::default();
        let vm_memory = parse_number(
            source,
            "ELSE_VM_MEMORY_MIB",
            defaults.memory_mib as u64,
            256,
            65_536,
        )?;
        let vm_cpus = parse_number(source, "ELSE_VM_CPUS", defaults.cpus as u64, 1, 16)?;
        let desktop_memory = parse_number(
            source,
            "ELSE_VM_DESKTOP_MEMORY_MIB",
            (defaults.desktop_memory_mib as u64).max(vm_memory),
            256,
            65_536,
        )?;
        let desktop_cpus = parse_number(
            source,
            "ELSE_VM_DESKTOP_CPUS",
            (defaults.desktop_cpus as u64).max(vm_cpus),
            1,
            16,
        )?;
        let (host_cpus, host_memory) = host_budget(&defaults);
        let image = source.get("ELSE_VM_IMAGE").unwrap_or(defaults.image);
        if !crate::computers::runtime::valid_image(&image) {
            return Err(invalid("ELSE_VM_IMAGE", "not a valid image reference"));
        }
        let computers = crate::computers::ComputerConfig {
            image,
            cpus: vm_cpus as u32,
            memory_mib: vm_memory as u32,
            desktop_cpus: desktop_cpus as u32,
            desktop_memory_mib: desktop_memory as u32,
            overhead_mib: parse_number(
                source,
                "ELSE_VM_OVERHEAD_MIB",
                defaults.overhead_mib as u64,
                0,
                8192,
            )? as u32,
            max_cpus: parse_number(source, "ELSE_VM_MAX_CPUS", host_cpus, 1, 256)? as u32,
            max_memory_mib: parse_number(
                source,
                "ELSE_VM_MAX_MEMORY_MIB",
                host_memory,
                256,
                1 << 22,
            )?,
            idle_after: Duration::from_secs(parse_number(
                source,
                "ELSE_VM_IDLE_SECS",
                defaults.idle_after.as_secs(),
                5,
                86_400,
            )?),
            idle_action: match source.get("ELSE_VM_IDLE_ACTION").as_deref() {
                None | Some("stop") => crate::computers::IdleAction::Stop,
                Some("pause") => crate::computers::IdleAction::Pause,
                Some(_) => return Err(invalid("ELSE_VM_IDLE_ACTION", "use stop or pause")),
            },
            lease_ttl: defaults.lease_ttl,
            network: match source.get("ELSE_VM_NETWORK").as_deref() {
                None | Some("public") => "public".into(),
                Some("none") => "none".into(),
                Some(_) => return Err(invalid("ELSE_VM_NETWORK", "use public or none")),
            },
            desktop: parse_bool(source, "ELSE_VM_DESKTOP")?,
            state_dir: data_dir.clone(),
            projects_dir: Some(bots_dir.clone()),
            upgrade_retry: defaults.upgrade_retry,
            disk_usual_bytes: defaults.disk_usual_bytes,
            disk_max_bytes: defaults.disk_max_bytes,
            disk_reserve_percent: parse_number(
                source,
                "ELSE_DISK_RESERVE_PERCENT",
                defaults.disk_reserve_percent.into(),
                0,
                50,
            )? as u8,
        };
        Ok(Self {
            msb_bin,
            computers,
            codex_bin,
            claude_bin,
            grok_bin,
            cursor_bin,
            antigravity_bin,
            opencode_bin,
            backup,
            s3,
            github_oauth,
            synthetic_provider,
            bots_dir,
            max_active_turns,
            database_url: database_url(source, &data_dir)?,
            bind,
            data_dir,
            owner_token_file,
            secret_key,
            max_body_bytes,
            shutdown_grace,
        })
    }
}

fn github_oauth(
    source: &dyn Source,
    embedded: Option<(&str, &str)>,
) -> Result<Option<std::sync::Arc<crate::mcp::oauth::RegisteredClient>>, ConfigError> {
    let registration = match (
        source.get("ELSE_GITHUB_CLIENT_ID"),
        source.get("ELSE_GITHUB_CLIENT_SECRET"),
    ) {
        (None, None) => embedded.map(|(id, secret)| (id.to_owned(), secret.to_owned())),
        (Some(id), Some(secret)) => Some((id, secret)),
        _ => {
            return Err(invalid(
                "ELSE_GITHUB_CLIENT_ID",
                "set ELSE_GITHUB_CLIENT_ID and ELSE_GITHUB_CLIENT_SECRET together",
            ));
        }
    };
    registration
        .map(|(id, secret)| {
            crate::mcp::oauth::RegisteredClient::github(id, secret)
                .map(std::sync::Arc::new)
                .map_err(|reason| invalid("ELSE_GITHUB_CLIENT_ID", reason))
        })
        .transpose()
}

fn database_url(
    source: &dyn Source,
    data_dir: &std::path::Path,
) -> Result<DatabaseUrl, ConfigError> {
    let url = source
        .get("DATABASE_URL")
        .unwrap_or_else(|| format!("sqlite://{}", data_dir.join("else.sqlite3").display()));
    crate::db::options(&url).map_err(|_| invalid("DATABASE_URL", "expected a SQLite URL (sqlite:///absolute/path/else.sqlite3); alpha installations use a fresh SQLite database"))?;
    Ok(DatabaseUrl(url))
}

/// A path setting, with a leading `~/` read as the home directory (a `.env`
/// file gets no shell expansion) and a relative one resolved against the
/// working directory, which is the configuration directory under `elsebot`.
fn absolute_path(
    name: &'static str,
    value: String,
    home: Option<&str>,
) -> Result<PathBuf, ConfigError> {
    let value = match (value.strip_prefix("~/"), home) {
        (Some(rest), Some(home)) => PathBuf::from(home).join(rest),
        (Some(_), None) => return Err(invalid(name, "starts with ~/ but HOME is not set")),
        (None, _) if value == "~" => return Err(invalid(name, "names the home directory")),
        (None, _) => PathBuf::from(value),
    };
    std::path::absolute(&value).map_err(|err| invalid(name, err.to_string()))
}

fn default_data_dir(source: &dyn Source) -> Result<PathBuf, ConfigError> {
    match source.get("HOME").filter(|v| !v.is_empty()) {
        Some(home) => Ok(absolute_path("HOME", home, None)?.join(".else")),
        None => Err(invalid("ELSE_DATA_DIR", "not set, and HOME is unavailable")),
    }
}

fn parse_bind(value: Option<&str>) -> Result<SocketAddr, ConfigError> {
    const NAME: &str = "ELSE_API_BIND";
    let raw = value.unwrap_or(DEFAULT_BIND);
    let addr: SocketAddr = raw.parse().map_err(|_| {
        invalid(
            NAME,
            "expected an IP address and port such as 127.0.0.1:7878",
        )
    })?;
    if !addr.ip().is_loopback() {
        return Err(invalid(
            NAME,
            "the API serves plaintext HTTP and only binds loopback addresses; \
             use an SSH tunnel or a private TLS reverse proxy for remote access",
        ));
    }
    Ok(addr)
}

fn parse_bool(source: &dyn Source, name: &'static str) -> Result<bool, ConfigError> {
    match source.get(name).as_deref() {
        None => Ok(false),
        Some("1" | "true") => Ok(true),
        Some("0" | "false") => Ok(false),
        Some(_) => Err(invalid(name, "expected 1, 0, true, or false")),
    }
}

/// The default computer budget: every host CPU, and half its memory, never
/// less than the fixed defaults. Computers reserve their size but use host
/// memory only as their guests touch it.
fn host_budget(defaults: &crate::computers::ComputerConfig) -> (u64, u64) {
    let cpus = std::thread::available_parallelism().map_or(0, |n| n.get() as u64);
    // SAFETY: sysconf reads system constants and has no preconditions.
    let (pages, page_size) = unsafe {
        (
            libc::sysconf(libc::_SC_PHYS_PAGES),
            libc::sysconf(libc::_SC_PAGESIZE),
        )
    };
    let memory_mib = if pages > 0 && page_size > 0 {
        (pages as u64).saturating_mul(page_size as u64) >> 20
    } else {
        0
    };
    (
        cpus.clamp(defaults.max_cpus as u64, 256),
        (memory_mib / 2).clamp(defaults.max_memory_mib, 1 << 22),
    )
}

fn parse_number(
    source: &dyn Source,
    name: &'static str,
    default: u64,
    min: u64,
    max: u64,
) -> Result<u64, ConfigError> {
    let Some(raw) = source.get(name) else {
        return Ok(default);
    };
    let value: u64 = raw
        .trim()
        .parse()
        .map_err(|_| invalid(name, "expected a whole number"))?;
    if !(min..=max).contains(&value) {
        return Err(invalid(name, format!("must be between {min} and {max}")));
    }
    Ok(value)
}

#[cfg(test)]
pub mod tests {
    use super::*;
    use std::collections::HashMap;

    pub struct MapSource(pub HashMap<String, String>);

    impl MapSource {
        pub fn new(pairs: &[(&str, &str)]) -> Self {
            Self(
                pairs
                    .iter()
                    .map(|(k, v)| (k.to_string(), v.to_string()))
                    .collect(),
            )
        }
    }

    impl Source for MapSource {
        fn get(&self, name: &str) -> Option<String> {
            self.0.get(name).cloned()
        }
    }

    #[test]
    fn github_oauth_requires_both_credentials_and_redacts_configuration() {
        for pairs in [
            vec![("ELSE_GITHUB_CLIENT_ID", "registered-id")],
            vec![("ELSE_GITHUB_CLIENT_SECRET", "private-secret")],
            vec![
                ("ELSE_GITHUB_CLIENT_ID", ""),
                ("ELSE_GITHUB_CLIENT_SECRET", "private-secret"),
            ],
            vec![
                ("ELSE_GITHUB_CLIENT_ID", "registered-id"),
                ("ELSE_GITHUB_CLIENT_SECRET", "secret\ninvalid"),
            ],
        ] {
            let mut source = MapSource::new(&pairs);
            source.0.insert("HOME".into(), "/h".into());
            let error = Config::load(&source).unwrap_err().to_string();
            assert!(error.contains("ELSE_GITHUB_CLIENT_ID"));
            assert!(!error.contains("private-secret"));
            assert!(!error.contains("secret\ninvalid"));
        }
        let config = Config::load(&MapSource::new(&[
            ("HOME", "/h"),
            ("ELSE_GITHUB_CLIENT_ID", "registered-id"),
            ("ELSE_GITHUB_CLIENT_SECRET", "private-secret"),
        ]))
        .unwrap();
        assert!(config.github_oauth.is_some());
        let debug = format!("{config:?}");
        assert!(!debug.contains("private-secret"));
        assert!(!debug.contains("registered-id"));
        let default = Config::load(&MapSource::new(&[("HOME", "/h")])).unwrap();
        assert_eq!(default.github_oauth.is_some(), GITHUB_OAUTH.is_some());
    }

    #[test]
    fn github_runtime_credentials_replace_the_complete_embedded_registration() {
        let embedded = Some(("embedded-id", "embedded-secret"));
        let none = MapSource::new(&[]);
        let default = github_oauth(&none, embedded).unwrap();
        assert!(default.is_some());
        assert!(github_oauth(&none, None).unwrap().is_none());
        let partial = MapSource::new(&[("ELSE_GITHUB_CLIENT_ID", "override-id")]);
        assert!(github_oauth(&partial, embedded).is_err());
        let partial = MapSource::new(&[("ELSE_GITHUB_CLIENT_SECRET", "override-secret")]);
        assert!(github_oauth(&partial, embedded).is_err());
        let override_source = MapSource::new(&[
            ("ELSE_GITHUB_CLIENT_ID", "override-id"),
            ("ELSE_GITHUB_CLIENT_SECRET", "override-secret"),
        ]);
        let invalid_embedded = Some(("invalid embedded id", "invalid embedded secret"));
        assert!(github_oauth(&none, invalid_embedded).is_err());
        assert!(
            github_oauth(&override_source, invalid_embedded)
                .unwrap()
                .is_some()
        );
        let invalid_override = MapSource::new(&[
            ("ELSE_GITHUB_CLIENT_ID", "invalid override id"),
            ("ELSE_GITHUB_CLIENT_SECRET", "invalid override secret"),
        ]);
        assert!(github_oauth(&invalid_override, embedded).is_err());
    }

    #[test]
    fn defaults_bind_loopback() {
        let config = Config::load(&MapSource::new(&[("HOME", "/home/x")])).unwrap();
        assert_eq!(config.bind.to_string(), "127.0.0.1:7879");
        assert_eq!(config.data_dir, PathBuf::from("/home/x/.else"));
        assert_eq!(config.owner_token_file, config.data_dir.join("owner-token"));
        assert_eq!(config.bots_dir, PathBuf::from("/home/x/.else/projects"));
        assert_eq!(
            config.computers.projects_dir,
            Some(PathBuf::from("/home/x/.else/projects"))
        );
    }

    #[test]
    fn database_defaults_to_a_private_file_and_rejects_postgres() {
        let config = Config::load(&MapSource::new(&[("HOME", "/h")])).unwrap();
        assert_eq!(
            config.database_url.expose(),
            "sqlite:///h/.else/else.sqlite3"
        );
        assert!(
            Config::load(&MapSource::new(&[
                ("HOME", "/h"),
                ("DATABASE_URL", "postgres://localhost/else")
            ]))
            .is_err()
        );
        let config = Config::load(&MapSource::new(&[
            ("HOME", "/h"),
            ("ELSE_DATA_DIR", "/custom"),
        ]))
        .unwrap();
        assert_eq!(
            config.database_url.expose(),
            "sqlite:///custom/else.sqlite3"
        );
    }

    #[test]
    fn separate_data_directories_share_no_default_paths() {
        let load =
            |dir| Config::load(&MapSource::new(&[("HOME", "/h"), ("ELSE_DATA_DIR", dir)])).unwrap();
        let (a, b) = (load("/a"), load("/b"));
        let paths = |c: &Config| {
            let crate::credentials::SecretKeySource::File(key) = &c.secret_key else {
                unreachable!()
            };
            vec![
                PathBuf::from(c.database_url.expose()),
                c.bots_dir.clone(),
                c.owner_token_file.clone(),
                key.clone(),
                c.backup.dir.clone(),
                c.computers.state_dir.clone(),
            ]
        };
        assert_eq!(a.bots_dir, PathBuf::from("/a/projects"));
        for (x, y) in paths(&a).iter().zip(paths(&b).iter()) {
            assert_ne!(x, y);
        }
    }

    #[test]
    fn empty_overrides_are_not_ignored() {
        let config = Config::load(&MapSource::new(&[("HOME", "/h"), ("SECRET_KEY", "")])).unwrap();
        let err = crate::credentials::load_secret_key(&config.secret_key).unwrap_err();
        assert!(
            err.to_string().contains("SECRET_KEY environment variable"),
            "{err}"
        );
        assert!(Config::load(&MapSource::new(&[("HOME", "/h"), ("ELSE_API_BIND", "")])).is_err());
        assert!(Config::load(&MapSource::new(&[("HOME", "/h"), ("ELSE_DATA_DIR", "")])).is_err());
        let config =
            Config::load(&MapSource::new(&[("HOME", "/h"), ("XDG_DATA_HOME", "")])).unwrap();
        assert_eq!(config.data_dir, PathBuf::from("/h/.else"));
    }

    #[test]
    fn path_settings_expand_a_leading_tilde() {
        let config = Config::load(&MapSource::new(&[
            ("HOME", "/home/owner"),
            ("SECRET_KEY_FILE", "~/old-host/secret-key"),
            ("ELSE_DATA_DIR", "~/.else/data"),
        ]))
        .unwrap();
        let SecretKeySource::File(key) = &config.secret_key else {
            unreachable!()
        };
        assert_eq!(key, &PathBuf::from("/home/owner/old-host/secret-key"));
        assert_eq!(config.data_dir, PathBuf::from("/home/owner/.else/data"));
        let err = Config::load(&MapSource::new(&[
            ("ELSE_DATA_DIR", "/srv/else"),
            ("SECRET_KEY_FILE", "~/secret-key"),
        ]))
        .unwrap_err();
        assert!(err.to_string().contains("HOME is not set"), "{err}");
    }

    #[test]
    fn secret_key_env_takes_precedence_and_is_not_echoed() {
        let config = Config::load(&MapSource::new(&[
            ("ELSE_DATA_DIR", "/srv/else"),
            ("SECRET_KEY", "canary-value"),
        ]))
        .unwrap();
        assert!(matches!(config.secret_key, SecretKeySource::Env(_)));
        assert!(!format!("{:?}", config).contains("canary-value"));
    }

    #[test]
    fn rejects_remote_plaintext_bind() {
        for bind in ["0.0.0.0:7878", "192.168.1.4:7878", "[::]:7878"] {
            let err = Config::load(&MapSource::new(&[("ELSE_API_BIND", bind), ("HOME", "/h")]))
                .unwrap_err();
            assert!(err.to_string().contains("loopback"), "{bind}: {err}");
        }
        Config::load(&MapSource::new(&[
            ("ELSE_API_BIND", "[::1]:9000"),
            ("HOME", "/h"),
        ]))
        .unwrap();
    }

    #[test]
    fn rejects_malformed_numbers_with_variable_name() {
        let err = Config::load(&MapSource::new(&[
            ("ELSE_MAX_BODY_BYTES", "lots"),
            ("HOME", "/h"),
        ]))
        .unwrap_err();
        assert!(err.to_string().starts_with("ELSE_MAX_BODY_BYTES"));
        let err = Config::load(&MapSource::new(&[
            ("ELSE_SHUTDOWN_GRACE_SECS", "0"),
            ("HOME", "/h"),
        ]))
        .unwrap_err();
        assert!(err.to_string().contains("between"));
    }
}
