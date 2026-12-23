//! Files in messages, fetched once with the owner key and kept in the
//! device's temporary folder, under the server's own folder
//! (`session::files_dir`), which goes with the server.

use std::path::PathBuf;

use else_wire::items::Attachment;
use nsh_core::prelude::blocking;
use uuid::Uuid;

use crate::room::FileItem;
use crate::session;

/// A byte count as people read file sizes: 840 B, 6.2 kB, 3.1 MB.
pub fn size_label(bytes: u64) -> String {
    match bytes {
        0..1_000 => format!("{bytes} B"),
        1_000..1_000_000 => format!("{:.1} kB", bytes as f64 / 1e3),
        _ => format!("{:.1} MB", bytes as f64 / 1e6),
    }
}

/// How a message's file shows in a chat.
pub(crate) fn item(file: &Attachment) -> FileItem {
    FileItem {
        id: file.id.to_string(),
        name: file.name.clone(),
        media_type: file.media_type.clone(),
        image: file.is_image(),
        detail: size_label(file.size),
        failed: false,
        opens: crate::chat_files::opens(&file.name),
    }
}

/// Where a file's bytes are kept: its own folder, so its name stays as the
/// owner sees it in the share sheet.
pub fn cached(origin: &str, bot: Uuid, file: &Attachment) -> PathBuf {
    let name: String = file
        .name
        .chars()
        .map(|c| if c == '/' || c == '\\' { '_' } else { c })
        .collect();
    let name = name.trim_start_matches('.');
    let name = if name.is_empty() { "file" } else { name };
    session::files_dir(origin)
        .join(bot.to_string())
        .join(file.id.to_string())
        .join(name)
}

/// The file's local path, fetching it first when it is not kept yet. The
/// disk is read and written off the engine thread (`blocking`).
pub async fn fetch(bot: Uuid, file: &Attachment) -> Result<PathBuf, String> {
    let server = session::current()?;
    let path = cached(server.profile.origin.as_str(), bot, file);
    let kept = {
        let path = path.clone();
        blocking(move || path.exists()).await.unwrap_or(false)
    };
    if kept {
        return Ok(path);
    }
    let client = server.client.clone();
    let bytes = client
        .attachment_bytes(bot, file.id)
        .await
        .map_err(|err| session::redact_keys(err.to_string()))?;
    blocking(move || keep(&path, &bytes).map(|()| path))
        .await
        .map_err(|err| err.to_string())?
}

/// Writes `bytes` to `path`, beside it first, so a file cut short is never
/// taken as kept.
fn keep(path: &std::path::Path, bytes: &[u8]) -> Result<(), String> {
    let dir = path.parent().expect("a cached file has a folder");
    std::fs::create_dir_all(dir).map_err(|err| err.to_string())?;
    let partial = dir.join(".partial");
    std::fs::write(&partial, bytes).map_err(|err| err.to_string())?;
    std::fs::rename(&partial, path).map_err(|err| err.to_string())
}
