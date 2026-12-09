//! Pack one local set for another machine (`elsebot migrate`): a tar stream
//! of the set's files, only the chunks its index names, and the key that
//! opens it. Paths keep the backup directory's layout (`backups/<set>/…`,
//! `backups/chunks/<key id>/<chunk>`), so a restore of the unpacked
//! `backups/<set>` finds its chunks; the key is `secret-key` at the root.

use std::io::Write;
use std::path::Path;

use base64::Engine;

use super::BackupError;
use super::chunks::{ChunkKeys, INDEX};
use crate::credentials::SecretKey;

pub const KEY_ENTRY: &str = "secret-key";

/// Write the set at `set_dir` to `out`; returns the number of chunks sent.
/// The set is opened with `key` first, so a wrong key or a damaged index
/// sends nothing. The backup directory's lock is held throughout, so a
/// backup cannot move the set into the chunk store or prune it meanwhile.
pub fn export(set_dir: &Path, key: &SecretKey, out: impl Write) -> Result<usize, BackupError> {
    let backups = set_dir
        .parent()
        .ok_or_else(|| BackupError::Invalid("the set has no backup directory".into()))?;
    let _lock = super::try_lock(backups)?
        .ok_or_else(|| BackupError::Refused("a backup is running; try again after it".into()))?;
    let completion = super::restore::read_completion(set_dir)?;
    let chunk_ids: Vec<String> = if completion.manifest.object == INDEX {
        let (_, index) = super::store::open_index(set_dir, key)?;
        let mut ids: Vec<String> = index.chunk_ids().map(str::to_owned).collect();
        ids.sort_unstable();
        ids.dedup();
        ids
    } else {
        super::restore::open_set(set_dir, key)?;
        Vec::new()
    };
    let set_name = Path::new("backups").join(&completion.set_id);
    let io = |what: &dyn std::fmt::Display, e| BackupError::io(what, e);

    let mut tar = tar::Builder::new(out);
    tar.mode(tar::HeaderMode::Deterministic);
    let mut entries: Vec<_> = std::fs::read_dir(set_dir)
        .map_err(|e| io(&set_dir.display(), e))?
        .collect::<Result<_, _>>()
        .map_err(|e| io(&set_dir.display(), e))?;
    entries.sort_by_key(|e| e.file_name());
    for entry in entries {
        let path = entry.path();
        let meta = std::fs::symlink_metadata(&path).map_err(|e| io(&path.display(), e))?;
        if !meta.is_file() {
            return Err(BackupError::Invalid(format!(
                "{} is not a regular file",
                path.display()
            )));
        }
        tar.append_path_with_name(&path, set_name.join(entry.file_name()))
            .map_err(|e| io(&path.display(), e))?;
    }
    let root = ChunkKeys::derive(key)?.root();
    for id in &chunk_ids {
        let path = backups.join(&root).join(id);
        tar.append_path_with_name(&path, Path::new("backups").join(&root).join(id))
            .map_err(|e| io(&path.display(), e))?;
    }
    let text =
        zeroize::Zeroizing::new(base64::engine::general_purpose::STANDARD.encode(key.bytes()));
    let mut header = tar::Header::new_gnu();
    header.set_size(text.len() as u64);
    header.set_mode(0o600);
    header.set_mtime(0);
    header.set_cksum();
    tar.append_data(&mut header, KEY_ENTRY, text.as_bytes())
        .map_err(|e| io(&KEY_ENTRY, e))?;
    tar.into_inner()
        .and_then(|mut out| out.flush())
        .map_err(|e| io(&"the output", e))?;
    Ok(chunk_ids.len())
}
