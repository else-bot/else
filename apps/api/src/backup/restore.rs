//! Restore a verified set into a new database.
//!
//! Nothing existing is changed: the target database must not exist, every
//! object is checked against the completion record and the decrypted
//! manifest (lengths and SHA-256 of ciphertext and plaintext, read through
//! the authenticated final chunk) before any SQL runs, and the dump is
//! decrypted into a private staging directory that is removed afterwards.
//! The image passes integrity and foreign-key checks; every table's row count
//! and digest must equal the manifest's, migrations are applied, and the
//! restored provider profiles must still pass the adapters' rules (so a
//! restored setting cannot enable native sub-agents). On any failure the
//! database this restore created is dropped. A missing or wrong key is an
//! error, never a reason to regenerate anything.

use std::io::{Read, Write};
use std::mem::DropGuard;
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};

use sqlx::Connection;
use sqlx::sqlite::SqliteConnection;

use super::{
    ArtifactKind, BackupError, COMPLETE, Completion, Covered, DATABASE, DatabaseParams, MANIFEST,
    Manifest, VmState,
};
use crate::credentials::SecretKey;

#[derive(Debug)]
pub struct RestoreRequest<'a> {
    pub set_dir: &'a Path,
    pub key: &'a SecretKey,
    /// Credentials for the server; the target database name replaces its
    /// database.
    pub server: &'a DatabaseParams,
    pub target_database: &'a str,
    /// A private directory for decrypted staging files.
    pub staging_parent: &'a Path,
    /// Largest decrypted artifact accepted (bounds staging space).
    pub max_bytes: u64,
    /// Where host state is restored: required when the set includes it.
    pub computers: Option<ComputerTarget<'a>>,
}

/// A new installation directory for restored host state, and the runtime
/// home for restored computers.
pub struct ComputerTarget<'a> {
    /// Needed only for a set with computers.
    pub runtime: Option<std::sync::Arc<dyn crate::computers::ComputerRuntime>>,
    /// The new installation's data directory (desktop passwords, host
    /// artifacts, shared MCP packages, and bot project directories).
    pub data_dir: &'a Path,
}

/// Where a restore puts the bots' project directories: point
/// `ELSE_BOTS_DIR` here (restored computers mount them from here).
pub fn projects_dir(data_dir: &Path) -> PathBuf {
    data_dir.join("projects")
}

impl std::fmt::Debug for ComputerTarget<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ComputerTarget")
            .field("data_dir", &self.data_dir)
            .finish()
    }
}

#[derive(Debug, Clone)]
pub struct RestoreReport {
    pub set_id: String,
    pub manifest: Manifest,
    /// The database's newest migration after restore.
    pub migration_version: i64,
    /// Restored computers whose programs cannot run on this host.
    pub foreign_computers: Vec<ForeignComputer>,
    /// Images new computers would still take from another architecture's
    /// copy, with why fetching them for this host failed.
    pub stale_images: Vec<(String, String)>,
}

/// A restored computer built for a CPU architecture other than this host's.
/// It boots, but none of its programs run, until
/// `else-api upgrade-computer --from-disk` moves its data to the same image
/// built for this host.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ForeignComputer {
    pub bot_id: uuid::Uuid,
    pub arch: String,
}

/// The OCI architecture of the image a computer disk archive carries, from
/// the image configuration in it; `None` when it carries no image.
pub fn archive_arch(archive: &Path) -> std::io::Result<Option<String>> {
    #[derive(serde::Deserialize)]
    struct Cached {
        raw_config_json: String,
    }
    #[derive(serde::Deserialize)]
    struct Config {
        architecture: String,
    }
    let file = std::fs::File::open(archive)?;
    let mut tar = tar::Archive::new(zstd::Decoder::new(file)?);
    for entry in tar.entries()? {
        let mut entry = entry?;
        let path = entry.path()?;
        if !(path.starts_with("images/manifests") && path.extension().is_some_and(|e| e == "json"))
        {
            continue;
        }
        let mut json = String::new();
        (&mut entry).take(1 << 20).read_to_string(&mut json)?;
        let config = serde_json::from_str::<Cached>(&json)
            .and_then(|cached| serde_json::from_str::<Config>(&cached.raw_config_json))
            .map_err(std::io::Error::other)?;
        return Ok(Some(config.architecture));
    }
    Ok(None)
}

fn clean_stale(parent: &Path) -> Result<(), BackupError> {
    let Ok(entries) = std::fs::read_dir(parent) else {
        return Ok(());
    };
    for entry in entries.flatten() {
        let path = entry.path();
        let ours = entry.file_name().to_string_lossy().starts_with(".restore-")
            && std::fs::symlink_metadata(&path).is_ok_and(|m| m.is_dir())
            && std::fs::symlink_metadata(path.join(super::MARKER)).is_ok_and(|m| m.is_file());
        if ours {
            std::fs::remove_dir_all(&path).map_err(|e| BackupError::io(path.display(), e))?;
        }
    }
    Ok(())
}

/// Read the bootstrap of the set at `set_dir` and check it names that set
/// with a supported schema.
pub fn read_completion(set_dir: &Path) -> Result<Completion, BackupError> {
    let set_id = set_dir
        .file_name()
        .and_then(|n| n.to_str())
        .filter(|n| super::valid_set_id(n))
        .ok_or_else(|| BackupError::Invalid("the set directory name is not a set ID".into()))?
        .to_owned();
    let bootstrap = super::read_regular(&set_dir.join(COMPLETE), super::MAX_COMPLETE_BYTES)
        .map_err(|err| match err {
            BackupError::Io(_) => BackupError::Invalid("the set has no completion record".into()),
            other => other,
        })?;
    let completion: Completion = serde_json::from_slice(&bootstrap)
        .map_err(|e| BackupError::Invalid(format!("completion record: {e}")))?;
    if !(super::MIN_SCHEMA_VERSION..=super::SCHEMA_VERSION).contains(&completion.schema_version) {
        return Err(BackupError::Invalid(format!(
            "unsupported schema version {}",
            completion.schema_version
        )));
    }
    if completion.set_id != set_id {
        return Err(BackupError::Invalid(
            "the completion record names another set".into(),
        ));
    }
    Ok(completion)
}

/// Read and validate the bootstrap and the encrypted manifest, from the
/// chunk index for a set kept in the local chunk store. Only a whole set's
/// artifacts are files in `set_dir`; see [`super::store::rebuild`].
pub fn open_set(
    set_dir: &Path,
    key: &SecretKey,
) -> Result<(Completion, Manifest, age::x25519::Identity), BackupError> {
    let completion = read_completion(set_dir)?;
    if completion.manifest.object == super::chunks::INDEX {
        let (completion, index) = super::store::open_index(set_dir, key)?;
        let identity = super::identity_for(key, &completion.encryption)?;
        validate_artifacts(&index.manifest)?;
        return Ok((completion, index.manifest, identity));
    }
    if completion.manifest.object != MANIFEST {
        return Err(BackupError::Invalid("unexpected manifest object".into()));
    }
    let identity = super::identity_for(key, &completion.encryption)?;
    let ciphertext = super::read_regular(
        &set_dir.join(MANIFEST),
        super::MAX_MANIFEST_BYTES + 64 * 1024,
    )?;
    if ciphertext.len() as u64 != completion.manifest.ciphertext_bytes
        || super::sha256_hex(&ciphertext) != completion.manifest.ciphertext_sha256
    {
        return Err(BackupError::Invalid(
            "the manifest does not match its completion record".into(),
        ));
    }
    let plain = super::open_small(&ciphertext, &identity, super::MAX_MANIFEST_BYTES)?;
    let manifest: Manifest = serde_json::from_slice(&plain)
        .map_err(|e| BackupError::Invalid(format!("manifest: {e}")))?;
    if manifest.schema_version != completion.schema_version
        || manifest.set_id != completion.set_id
        || manifest.encryption != completion.encryption
    {
        return Err(BackupError::Invalid(
            "the manifest does not match its completion record".into(),
        ));
    }
    validate_artifacts(&manifest)?;
    Ok((completion, manifest, identity))
}

fn validate_artifacts(manifest: &Manifest) -> Result<(), BackupError> {
    let invalid = |why: &str| Err(BackupError::Invalid(format!("unexpected artifacts: {why}")));
    let Some((first, rest)) = manifest.artifacts.split_first() else {
        return invalid("none");
    };
    if first.kind != ArtifactKind::Sqlite || first.object != DATABASE || first.bot_id.is_some() {
        return invalid("the database dump must come first");
    }
    let format = super::projects::Format::of(manifest.schema_version);
    let mut seen = std::collections::HashSet::new();
    let mut carried = std::collections::HashSet::new();
    let mut files = std::collections::HashSet::new();
    let mut projects = std::collections::HashSet::new();
    let mut mcp = false;
    for artifact in rest {
        if artifact.kind == ArtifactKind::Mcp {
            if mcp || artifact.object != super::mcp::OBJECT || artifact.bot_id.is_some() {
                return invalid("invalid shared MCP archive");
            }
            mcp = true;
            continue;
        }
        let Some(bot) = artifact.bot_id else {
            return invalid("an archive without its bot");
        };
        if artifact.kind == ArtifactKind::File {
            let id = artifact
                .object
                .strip_prefix("file-")
                .and_then(|o| o.strip_suffix(".age"))
                .and_then(|id| uuid::Uuid::parse_str(id).ok());
            match id {
                Some(id) if artifact.object == format!("file-{id}.age") && files.insert(id) => {}
                _ => return invalid(&artifact.object),
            }
            continue;
        }
        if artifact.kind == ArtifactKind::Project {
            let named = manifest
                .bots
                .iter()
                .any(|b| b.id == bot && b.project.archived());
            if artifact.object != format.object(bot) || !named {
                return invalid(&artifact.object);
            }
            if !projects.insert(bot) {
                return invalid("two project archives for one bot");
            }
            continue;
        }
        if artifact.kind != ArtifactKind::Vm || artifact.object != format!("vm-{bot}.msb.age") {
            return invalid(&artifact.object);
        }
        if !seen.insert(bot) {
            return invalid("two archives for one bot");
        }
        let computer = manifest
            .bots
            .iter()
            .find(|b| b.id == bot && b.vm == VmState::Included)
            .and_then(|b| b.computer.as_ref())
            .filter(|c| c.object == artifact.object);
        let Some(computer) = computer else {
            return invalid("an archive no bot entry names");
        };
        if computer.carries_image {
            carried.insert(computer.image.as_str());
        } else if manifest.schema_version < 3
            || !crate::computers::pinned_image(&computer.image)
            || !carried.contains(computer.image.as_str())
        {
            return invalid("a computer archive without its image follows no archive that has it");
        }
    }
    let included = manifest
        .bots
        .iter()
        .filter(|b| b.vm == VmState::Included)
        .count();
    let with_project = manifest
        .bots
        .iter()
        .filter(|b| b.project.archived())
        .count();
    if included != seen.len() || with_project != projects.len() {
        return invalid("a bot entry names a missing archive");
    }
    if manifest.coverage.mcp == Covered::Partial
        || (manifest.coverage.mcp == Covered::Included) != mcp
    {
        return invalid("shared MCP coverage does not match its archive");
    }
    Ok(())
}

/// Verify `artifact` against the manifest and decrypt it to `target`, off
/// the async runtime.
async fn decrypt_artifact(
    set_dir: &Path,
    artifact: &super::Artifact,
    identity: &age::x25519::Identity,
    target: &Path,
) -> Result<(), BackupError> {
    let (set_dir, artifact, identity, target) = (
        set_dir.to_owned(),
        artifact.clone(),
        identity.clone(),
        target.to_owned(),
    );
    super::blocking(move || verify_and_decrypt(&set_dir, &artifact, &identity, &target)).await
}

fn verify_and_decrypt(
    set_dir: &Path,
    artifact: &super::Artifact,
    identity: &age::x25519::Identity,
    target: &Path,
) -> Result<(), BackupError> {
    let source = set_dir.join(&artifact.object);
    let meta =
        std::fs::symlink_metadata(&source).map_err(|e| BackupError::io(source.display(), e))?;
    if !meta.is_file() || meta.len() != artifact.ciphertext_bytes {
        return Err(BackupError::Invalid(
            "the dump's size does not match the manifest".into(),
        ));
    }
    let mut hasher = super::Tee::new(std::io::sink());
    let mut file =
        std::fs::File::open(&source).map_err(|e| BackupError::io(source.display(), e))?;
    std::io::copy(&mut file, &mut hasher).map_err(|e| BackupError::io(source.display(), e))?;
    if hasher.digest() != artifact.ciphertext_sha256 {
        return Err(BackupError::Invalid(
            "the dump's ciphertext hash does not match".into(),
        ));
    }
    let file = std::fs::File::open(&source).map_err(|e| BackupError::io(source.display(), e))?;
    let decryptor = age::Decryptor::new(std::io::BufReader::new(file))
        .map_err(|e| BackupError::Crypto(e.to_string()))?;
    let mut reader = decryptor
        .decrypt(std::iter::once(identity as &dyn age::Identity))
        .map_err(|e| BackupError::Crypto(e.to_string()))?;
    let out = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .custom_flags(libc::O_NOFOLLOW)
        .open(target)
        .map_err(|e| BackupError::io(target.display(), e))?;
    let mut plain = super::Tee::new(out);
    let mut buf = vec![0u8; 64 * 1024];
    loop {
        let n = reader
            .read(&mut buf)
            .map_err(|e| BackupError::Crypto(format!("the dump does not decrypt: {e}")))?;
        if n == 0 {
            break;
        }
        if plain.bytes + n as u64 > artifact.plaintext_bytes {
            return Err(BackupError::Invalid(
                "the dump is longer than recorded".into(),
            ));
        }
        plain
            .write_all(&buf[..n])
            .map_err(|e| BackupError::io(target.display(), e))?;
    }
    plain
        .inner
        .sync_all()
        .map_err(|e| BackupError::io(target.display(), e))?;
    if plain.bytes != artifact.plaintext_bytes || plain.digest() != artifact.plaintext_sha256 {
        return Err(BackupError::Invalid(
            "the decrypted dump does not match the manifest".into(),
        ));
    }
    Ok(())
}

pub async fn restore(request: RestoreRequest<'_>) -> Result<RestoreReport, BackupError> {
    if request.target_database.is_empty() || request.target_database.contains('\0') {
        return Err(BackupError::Refused(
            "a new SQLite file path is required".into(),
        ));
    }
    let (completion, manifest, identity) = open_set(request.set_dir, request.key)?;
    if manifest
        .artifacts
        .iter()
        .any(|a| a.plaintext_bytes > request.max_bytes)
    {
        return Err(BackupError::TooLarge(request.max_bytes));
    }
    let has_host_state = manifest.artifacts.len() > 1;
    if has_host_state && request.computers.is_none() {
        return Err(BackupError::Refused(
            "this set includes bot computers, project directories, shared MCPs, or host artifacts; restore \
             it into a new installation directory"
                .into(),
        ));
    }
    let has_computers = manifest
        .artifacts
        .iter()
        .any(|a| a.kind == ArtifactKind::Vm);
    if has_computers
        && request
            .computers
            .as_ref()
            .is_some_and(|t| t.runtime.is_none())
    {
        return Err(BackupError::Refused(
            "this set includes bot computers; restoring them needs Microsandbox (msb)".into(),
        ));
    }
    let _lock = super::try_lock(request.staging_parent)?
        .ok_or_else(|| BackupError::Refused("another restore is running".into()))?;
    let _installation = match &request.computers {
        Some(target) => Some(
            crate::runtime_lock::lock_data_dir(target.data_dir)
                .map_err(|e| BackupError::Refused(e.to_string()))?,
        ),
        None => None,
    };
    clean_stale(request.staging_parent)?;
    let staging = DropGuard::new(
        request
            .staging_parent
            .join(format!(".restore-{}", uuid::Uuid::new_v4())),
        |dir| {
            let _ = std::fs::remove_dir_all(dir);
        },
    );
    super::private_dir(&staging)?;
    super::mark_owned(&staging)?;
    let rebuilt = staging.join(&manifest.set_id);
    let (request, manifest, identity) = if completion.manifest.object == super::chunks::INDEX {
        {
            let opened = super::store::open(request.set_dir, request.key)?;
            let (set_dir, out, max) = (
                request.set_dir.to_owned(),
                rebuilt.clone(),
                request.max_bytes,
            );
            super::blocking(move || super::store::rebuild(&set_dir, &out, opened, max)).await?;
        }
        let (_, manifest, identity) = open_set(&rebuilt, request.key)?;
        let request = RestoreRequest {
            set_dir: &rebuilt,
            ..request
        };
        (request, manifest, identity)
    } else {
        (request, manifest, identity)
    };
    let dump = staging.join("database.dump");
    decrypt_artifact(request.set_dir, &manifest.artifacts[0], &identity, &dump).await?;

    let target = request.server.with_database(request.target_database);
    let path = target.options.get_filename();
    let reserved = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .custom_flags(libc::O_NOFOLLOW)
        .open(path)
        .map_err(|e| {
            BackupError::Refused(format!(
                "{} cannot be created as new; nothing was changed: {e}",
                path.display()
            ))
        })?;
    drop(reserved);
    if let Err(e) = std::fs::copy(&dump, path) {
        let _ = std::fs::remove_file(path);
        return Err(BackupError::io(path.display(), e));
    }
    let checked = load_and_check(&request, &manifest).await;
    let _ = std::fs::remove_file(&dump);
    let restored = match checked {
        Ok(version) => restore_computers(&request, &manifest, &identity, &staging)
            .await
            .map(|arch| (version, arch)),
        Err(err) => Err(err),
    };
    if restored.is_err() {
        for suffix in ["", "-wal", "-shm"] {
            let _ = std::fs::remove_file(format!("{}{suffix}", path.display()));
        }
    }
    let (migration_version, arch) = restored?;
    Ok(RestoreReport {
        set_id: manifest.set_id.clone(),
        manifest,
        migration_version,
        foreign_computers: arch.computers,
        stale_images: arch.stale_images,
    })
}

async fn load_and_check(
    request: &RestoreRequest<'_>,
    manifest: &Manifest,
) -> Result<i64, BackupError> {
    let target = request.server.with_database(request.target_database);
    let mut conn = SqliteConnection::connect_with(&target.options).await?;
    let integrity: String = sqlx::query_scalar("PRAGMA integrity_check")
        .fetch_one(&mut conn)
        .await?;
    if integrity != "ok" {
        return Err(BackupError::Invalid(integrity));
    }
    if !sqlx::query("PRAGMA foreign_key_check")
        .fetch_all(&mut conn)
        .await?
        .is_empty()
    {
        return Err(BackupError::Invalid("foreign key check failed".into()));
    }
    let digests = super::capture::table_digests(&mut conn).await?;
    if digests != manifest.tables {
        let differing: Vec<String> = manifest
            .tables
            .iter()
            .filter(|t| !digests.contains(t))
            .map(|t| t.table.clone())
            .collect();
        return Err(BackupError::Invalid(format!(
            "restored tables differ from the manifest: {differing:?}"
        )));
    }
    let recorded: i64 =
        sqlx::query_scalar("SELECT coalesce(max(version), 0) FROM _sqlx_migrations WHERE success")
            .fetch_one(&mut conn)
            .await?;
    if recorded != manifest.application.migration_version {
        return Err(BackupError::Invalid(
            "the restored migration state differs".into(),
        ));
    }
    crate::db::migrate_in(&mut conn)
        .await
        .map_err(|e| BackupError::Invalid(format!("migrations: {e}")))?;
    crate::connectors::store::restore_passive(&mut conn)
        .await
        .map_err(|e| BackupError::Invalid(format!("connector restore: {e}")))?;
    crate::db::turns::lifecycle::end_restored(
        &mut conn,
        crate::db::turns::lifecycle::Restored::Mail,
    )
    .await?;
    crate::socials::store::restore_passive(&mut conn)
        .await
        .map_err(|e| BackupError::Invalid(format!("social restore: {e}")))?;
    let profiles: Vec<(String, String, String, String)> = sqlx::query_as(
        "SELECT provider_id, model, reasoning_effort, service_tier FROM provider_profiles",
    )
    .fetch_all(&mut conn)
    .await?;
    for (provider, model, reasoning_effort, service_tier) in profiles {
        let profile = crate::app::providers::Profile {
            model,
            reasoning_effort,
            service_tier,
        };
        if let Err(reason) = crate::providers::definitions::validate_restored(&provider, &profile) {
            return Err(BackupError::Invalid(format!(
                "restored {provider} profile is not allowed: {reason}"
            )));
        }
    }
    let version: i64 =
        sqlx::query_scalar("SELECT coalesce(max(version), 0) FROM _sqlx_migrations WHERE success")
            .fetch_one(&mut conn)
            .await?;
    conn.close().await?;
    Ok(version)
}

/// Restored computers built for another architecture, and the images that
/// could not be fetched again for this one.
#[derive(Debug, Default)]
struct CrossArch {
    computers: Vec<ForeignComputer>,
    stale_images: Vec<(String, String)>,
}

async fn restore_computers(
    request: &RestoreRequest<'_>,
    manifest: &Manifest,
    identity: &age::x25519::Identity,
    staging: &Path,
) -> Result<CrossArch, BackupError> {
    let mut restored = Vec::new();
    let mut attempted: Vec<String> = Vec::new();
    let mut arch = CrossArch::default();
    let result = restore_runtime(
        request,
        manifest,
        identity,
        staging,
        &mut restored,
        &mut attempted,
        &mut arch,
    )
    .await;
    if let Err(err) = result {
        let mut running = Vec::new();
        if let Some(runtime) = request.computers.as_ref().and_then(|t| t.runtime.as_ref()) {
            for name in &attempted {
                let _ = runtime.stop(name).await;
                match runtime.state(name).await {
                    Ok(None | Some(crate::computers::RuntimeState::Stopped)) => {}
                    _ => running.push(name.clone()),
                }
            }
        }
        if !running.is_empty() {
            return Err(BackupError::Leftover(format!(
                "{err}; computers {running:?} may still run, so the new installation directory \
                 was kept"
            )));
        }
        return Err(err);
    }
    reconcile(request, manifest, &restored).await?;
    Ok(arch)
}

async fn restore_runtime(
    request: &RestoreRequest<'_>,
    manifest: &Manifest,
    identity: &age::x25519::Identity,
    staging: &Path,
    restored: &mut Vec<uuid::Uuid>,
    attempted: &mut Vec<String>,
    cross_arch: &mut CrossArch,
) -> Result<(), BackupError> {
    if let Some(target) = &request.computers {
        let host = crate::computers::runtime::host_arch();
        let mut image_arch = std::collections::HashMap::new();
        if let Some(artifact) = manifest
            .artifacts
            .iter()
            .find(|a| a.kind == ArtifactKind::Mcp)
        {
            let plain = staging.join("mcp.tar");
            decrypt_artifact(request.set_dir, artifact, identity, &plain).await?;
            let dir = target.data_dir.join("mcp");
            super::blocking(move || {
                let result = super::mcp::unpack(&plain, &dir);
                let _ = std::fs::remove_file(&plain);
                result
            })
            .await?;
        }
        let projects = projects_dir(target.data_dir);
        let format = super::projects::Format::of(manifest.schema_version);
        for artifact in manifest.artifacts[1..]
            .iter()
            .filter(|a| a.kind == ArtifactKind::Project)
        {
            let bot = artifact.bot_id.expect("validated");
            super::ensure_private_dir(&projects)?;
            let plain = staging.join(format!("project-{bot}.tar"));
            decrypt_artifact(request.set_dir, artifact, identity, &plain).await?;
            let dir = projects.join(bot.to_string());
            super::blocking(move || {
                let result = super::projects::unpack(&plain, &dir, format);
                let _ = std::fs::remove_file(&plain);
                result
            })
            .await?;
        }
        for artifact in manifest.artifacts[1..]
            .iter()
            .filter(|a| !matches!(a.kind, ArtifactKind::Project | ArtifactKind::Mcp))
        {
            let bot = artifact.bot_id.expect("validated");
            if artifact.kind == ArtifactKind::File {
                let id = artifact
                    .object
                    .strip_prefix("file-")
                    .and_then(|o| o.strip_suffix(".age"))
                    .expect("validated");
                let dir = target.data_dir.join("artifacts").join(bot.to_string());
                super::ensure_private_dir(&dir)?;
                decrypt_artifact(request.set_dir, artifact, identity, &dir.join(id)).await?;
                continue;
            }
            let entry = manifest
                .bots
                .iter()
                .find(|b| b.id == bot)
                .and_then(|b| b.computer.clone())
                .expect("validated");
            let plain = staging.join(format!("vm-{bot}.msb"));
            decrypt_artifact(request.set_dir, artifact, identity, &plain).await?;
            if entry.carries_image {
                let path = plain.clone();
                match tokio::task::spawn_blocking(move || archive_arch(&path)).await {
                    Ok(Ok(Some(arch))) => {
                        image_arch.insert(entry.image.clone(), arch);
                    }
                    Ok(Ok(None)) => {}
                    Ok(Err(err)) => tracing::warn!(
                        bot = %bot, error = %err,
                        "the computer archive's image architecture is unreadable"
                    ),
                    Err(err) => {
                        tracing::warn!(bot = %bot, error = %err, "reading the image architecture")
                    }
                }
            }
            let spec = crate::computers::Spec {
                name: entry.runtime_name.clone(),
                image: entry.image.clone(),
                cpus: entry.cpus,
                memory_mib: entry.memory_mib,
                max_cpus: entry.cpus,
                max_memory_mib: entry.memory_mib,
                network: entry.network.clone(),
                ports: entry
                    .desktop_port
                    .map(|p| vec![(p, crate::computers::DESKTOP_GUEST_PORT)])
                    .unwrap_or_default(),
                files: Vec::new(),
                mounts: match &entry.project_mount {
                    Some(mount) => {
                        let dir = projects.join(bot.to_string());
                        super::ensure_private_dir(&dir)?;
                        vec![crate::computers::Mount {
                            host: std::fs::canonicalize(&dir)
                                .map_err(|e| BackupError::io(dir.display(), e))?,
                            guest: mount.guest.clone(),
                            uid: mount.uid,
                        }]
                    }
                    None => Vec::new(),
                },
                disk: None,
                disk_bytes: None,
            };
            let runtime = target
                .runtime
                .as_ref()
                .expect("checked: a set with computers");
            attempted.push(spec.name.clone());
            let result = runtime.restore_disk(&plain, &spec).await;
            let _ = std::fs::remove_file(&plain);
            result.map_err(|e| {
                BackupError::Producer(format!("restoring {}: {e}", entry.runtime_name))
            })?;
            if let Some(password) = &entry.desktop_password {
                let dir = target.data_dir.join("computers").join(bot.to_string());
                super::ensure_private_dir(&dir)?;
                let path = dir.join("vnc.pass");
                let mut file = std::fs::OpenOptions::new()
                    .write(true)
                    .create_new(true)
                    .mode(0o600)
                    .custom_flags(libc::O_NOFOLLOW)
                    .open(&path)
                    .map_err(|e| BackupError::io(path.display(), e))?;
                file.write_all(format!("{password}\n").as_bytes())
                    .and_then(|()| file.sync_all())
                    .map_err(|e| BackupError::io(path.display(), e))?;
            }
            if let Some(arch) = image_arch.get(&entry.image).filter(|a| *a != host) {
                cross_arch.computers.push(ForeignComputer {
                    bot_id: bot,
                    arch: arch.clone(),
                });
            }
            restored.push(bot);
        }
        let runtime = target.runtime.as_ref();
        for (image, _) in image_arch.iter().filter(|(_, arch)| *arch != host) {
            if let Some(Err(err)) = match runtime {
                Some(runtime) => Some(runtime.refresh_image(image).await),
                None => None,
            } {
                cross_arch
                    .stale_images
                    .push((image.clone(), err.to_string()));
            }
        }
    }
    Ok(())
}

async fn reconcile(
    request: &RestoreRequest<'_>,
    manifest: &Manifest,
    restored: &[uuid::Uuid],
) -> Result<(), BackupError> {
    let target = request.server.with_database(request.target_database);
    let mut conn = SqliteConnection::connect_with(&target.options).await?;
    let mut tx = conn.begin_with("BEGIN IMMEDIATE").await?;
    let tracked = crate::computers::restore_passive(&mut tx, restored).await?;
    if tracked != restored.len() as u64 {
        return Err(BackupError::Invalid(format!(
            "{} restored computer disks have no computer in the database",
            restored.len() as u64 - tracked
        )));
    }
    crate::db::memory_tree::restore_passive(&mut tx).await?;
    crate::db::turn_sink::restore_passive(&mut tx).await?;
    super::runs::restored(&mut tx, &manifest.set_id).await?;
    tx.commit().await?;
    conn.close().await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn archive(entries: &[(&str, &[u8])]) -> tempfile::NamedTempFile {
        let file = tempfile::NamedTempFile::new().unwrap();
        let mut tar = tar::Builder::new(zstd::Encoder::new(file.reopen().unwrap(), 0).unwrap());
        for (path, data) in entries {
            let mut header = tar::Header::new_gnu();
            header.set_size(data.len() as u64);
            header.set_mode(0o644);
            tar.append_data(&mut header, path, *data).unwrap();
        }
        tar.into_inner().unwrap().finish().unwrap();
        file
    }

    /// The layout `msb snapshot export --with-image` v0.7.13 writes: the
    /// disk layer, then the image's cached manifest, whose configuration
    /// names the architecture.
    #[test]
    fn a_disk_archive_names_its_image_architecture() {
        let manifest = br#"{"manifest_digest":"sha256:d4de","raw_config_json":"{\"architecture\":\"arm64\",\"os\":\"linux\",\"variant\":\"v8\"}","layers":[]}"#;
        let carried = archive(&[
            ("snapshots/snap_a/snapshot.json", b"{}"),
            ("layers/layer_b.raw", &[0; 4096]),
            ("images/manifests/75be9c.json", manifest),
            ("archive.json", b"{}"),
        ]);
        assert_eq!(
            archive_arch(carried.path()).unwrap().as_deref(),
            Some("arm64")
        );
        let without = archive(&[
            ("snapshots/snap_a/snapshot.json", b"{}"),
            ("layers/layer_b.raw", &[0; 4096]),
        ]);
        assert_eq!(archive_arch(without.path()).unwrap(), None);
    }
}
