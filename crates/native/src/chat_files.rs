//! What the owner does with a file of the chat beyond seeing it: open it
//! in its default app (only a document, picture or media file, never a
//! program someone else sent), save it where they choose, put a picture on
//! the clipboard. Its bytes are fetched once with the owner key and kept
//! (`files::fetch`). The GPUI app's rules.

use base64::Engine as _;
use nsh_core::prelude::*;
use uuid::Uuid;

use crate::session;

/// Extensions the system opens in a viewer or editor, never as a program,
/// so a file from someone else is safe to hand to its default app.
const VIEWABLE: &[&str] = &[
    "pdf", "png", "jpg", "jpeg", "gif", "webp", "heic", "bmp", "tif", "tiff", "txt", "csv", "md",
    "rtf", "doc", "docx", "xls", "xlsx", "ppt", "pptx", "odt", "ods", "odp", "pages", "numbers",
    "key", "mp3", "m4a", "wav", "mp4", "mov", "m4v",
];

/// Whether a file named `name` opens in its default app.
pub fn opens(name: &str) -> bool {
    std::path::Path::new(name)
        .extension()
        .and_then(|extension| extension.to_str())
        .is_some_and(|extension| VIEWABLE.contains(&extension.to_ascii_lowercase().as_str()))
}

/// The image at `path` as a `data:` URL the clipboard takes.
fn data_url(media_type: &str, bytes: &[u8]) -> String {
    format!(
        "data:{media_type};base64,{}",
        base64::engine::general_purpose::STANDARD.encode(bytes)
    )
}

fn ids(bot: &str, file: &str) -> Result<(Uuid, Uuid), String> {
    let bot = Uuid::parse_str(bot).map_err(|_| "This chat cannot be found.".to_owned())?;
    let file = Uuid::parse_str(file).map_err(|_| "This file cannot be found.".to_owned())?;
    Ok((bot, file))
}

async fn local(bot: Uuid, file: Uuid) -> Result<std::path::PathBuf, String> {
    crate::room::room(bot)?
        .local_file(file)
        .await
        .map(std::path::PathBuf::from)
}

/// A chat's files, beyond showing them.
#[module]
pub struct ChatFiles;

#[module]
impl ChatFiles {
    /// Opens the file `file` of `bot`'s chat in its default app; rejects
    /// for a file that is no document, picture or media file.
    pub async fn open(bot: String, file: String) -> Result<(), String> {
        let (bot, file) = ids(&bot, &file)?;
        let path = local(bot, file).await?;
        let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("");
        if !opens(name) {
            return Err(format!(
                "{name} could be a program, so it does not open here. Save it to disk instead."
            ));
        }
        open_path(path).await
    }

    /// Asks where to save the file and saves it there; resolves `false`
    /// when the owner cancelled.
    pub async fn save(bot: String, file: String) -> Result<bool, String> {
        let (bot, file) = ids(&bot, &file)?;
        let path = local(bot, file).await?;
        let name = path
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("file")
            .to_owned();
        let Some(target) = file_dialog().file_name(name).save_file().await? else {
            return Ok(false);
        };
        blocking(move || std::fs::copy(&path, &target))
            .await
            .map_err(|err| err.to_string())?
            .map(|_| true)
            .map_err(|err| session::redact_keys(err.to_string()))
    }

    /// Puts the picture `file` on the clipboard.
    pub async fn copy_image(bot: String, file: String, media_type: String) -> Result<(), String> {
        let (bot, file) = ids(&bot, &file)?;
        let path = local(bot, file).await?;
        let bytes = blocking(move || std::fs::read(&path))
            .await
            .map_err(|err| err.to_string())?
            .map_err(|err| session::redact_keys(err.to_string()))?;
        set_clipboard_image(data_url(&media_type, &bytes));
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_documents_pictures_and_media_open_in_their_app() {
        for name in [
            "report.PDF",
            "photo.jpeg",
            "notes.md",
            "song.m4a",
            "deck.key",
        ] {
            assert!(opens(name), "{name}");
        }
        for name in [
            "setup.exe",
            "run.sh",
            "App.app",
            "page.html",
            "archive.zip",
            "README",
            "",
        ] {
            assert!(!opens(name), "{name}");
        }
    }

    #[test]
    fn a_picture_reaches_the_clipboard_as_a_data_url() {
        assert_eq!(
            data_url("image/png", b"\x89PNG"),
            "data:image/png;base64,iVBORw=="
        );
    }
}
