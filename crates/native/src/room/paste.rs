//! Files that reach the composer without the picker: pasted (a screenshot,
//! an image copied from a page) or dropped from the file manager, and
//! local files pasted as `file:` URLs. Each joins the next message as a
//! picked file does, with its upload, its retry and its Remove.

use else_wire::items::MAX_FILE_BYTES;
use nsh_core::prelude::blocking;
use std::path::PathBuf;

use super::Room;

/// The name of a pasted picture that has none, as the GPUI app names it:
/// `image_N.ext`, after the highest number the message's files already use.
fn image_name(taken: &[String], extension: &str) -> String {
    let highest = taken
        .iter()
        .filter_map(|name| {
            let stem = name.strip_prefix("image_")?;
            let (number, _) = stem.split_once('.')?;
            number.parse::<u32>().ok()
        })
        .max()
        .unwrap_or(0);
    format!("image_{}.{extension}", highest + 1)
}

/// The extension a picture's media type gives it.
fn image_extension(media_type: &str) -> &str {
    match media_type {
        "image/jpeg" => "jpg",
        "image/gif" => "gif",
        "image/webp" => "webp",
        "image/tiff" => "tiff",
        _ => "png",
    }
}

/// The local file a `file:` URL (or an absolute path) names.
fn local_path(uri: &str) -> Option<PathBuf> {
    if uri.starts_with('/') {
        return Some(PathBuf::from(uri));
    }
    url::Url::parse(uri).ok()?.to_file_path().ok()
}

impl Room {
    /// Adds a pasted or dropped file with its bytes; one without a name
    /// (a pasted picture) is named `image_N`.
    pub fn attach_data(&self, name: String, media_type: String, data: Vec<u8>) {
        let name = if name.trim().is_empty() {
            let taken: Vec<String> = self
                .pending
                .with_untracked(|p| p.iter().map(|item| item.file.name.clone()).collect());
            image_name(&taken, image_extension(&media_type))
        } else {
            name
        };
        let media_type = if media_type.is_empty() {
            "application/octet-stream".to_owned()
        } else {
            media_type
        };
        self.add_file(name, media_type, data);
    }

    /// Adds the local files `uris` names; a folder or a file that cannot be
    /// read says so. The disk is read off the engine thread.
    pub async fn attach_paths(&self, uris: Vec<String>) -> Result<(), String> {
        for uri in uris {
            let path = local_path(&uri).ok_or("Only local files can be pasted.")?;
            let name = path
                .file_name()
                .and_then(|name| name.to_str())
                .unwrap_or("file")
                .to_owned();
            let read = {
                let name = name.clone();
                blocking(move || read_local(&path, &name))
                    .await
                    .map_err(|err| err.to_string())??
            };
            // The chat may have closed while the disk was read.
            if !super::is_open(self.bot, self) {
                return Ok(());
            }
            match read {
                Some(data) => self.add_file(name.clone(), media_type(&name).to_owned(), data),
                None => self.too_large(&name),
            }
        }
        Ok(())
    }
}

/// The bytes of the local file at `path`, none when it is too large to send.
fn read_local(path: &std::path::Path, name: &str) -> Result<Option<Vec<u8>>, String> {
    let meta = std::fs::metadata(path).map_err(|err| format!("Cannot read {name}: {err}"))?;
    if !meta.is_file() {
        return Err(format!("{name} is a folder; attach the files in it."));
    }
    if meta.len() > MAX_FILE_BYTES as u64 {
        return Ok(None);
    }
    std::fs::read(path)
        .map(Some)
        .map_err(|err| format!("Cannot read {name}: {err}"))
}

/// A local file's media type by its extension, as the server stores it.
fn media_type(name: &str) -> &'static str {
    let extension = name.rsplit_once('.').map(|(_, e)| e.to_ascii_lowercase());
    match extension.as_deref() {
        Some("png") => "image/png",
        Some("jpg" | "jpeg") => "image/jpeg",
        Some("gif") => "image/gif",
        Some("webp") => "image/webp",
        Some("pdf") => "application/pdf",
        Some("txt" | "log") => "text/plain",
        Some("md") => "text/markdown",
        Some("csv") => "text/csv",
        Some("json") => "application/json",
        Some("html" | "htm") => "text/html",
        Some("zip") => "application/zip",
        _ => "application/octet-stream",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_pasted_picture_takes_the_next_number_never_one_in_use() {
        let taken = ["image_1.png", "notes.txt", "image_3.jpg", "image_x.png"].map(String::from);
        assert_eq!(image_name(&taken, "png"), "image_4.png");
        assert_eq!(
            image_name(&[], image_extension("image/jpeg")),
            "image_1.jpg"
        );
        assert_eq!(image_extension("image/heic"), "png");
    }

    #[test]
    fn only_local_files_attach_by_url() {
        assert_eq!(
            local_path("file:///Users/me/My%20Report.pdf"),
            Some(PathBuf::from("/Users/me/My Report.pdf"))
        );
        assert_eq!(local_path("/tmp/a.txt"), Some(PathBuf::from("/tmp/a.txt")));
        assert_eq!(local_path("https://example.com/a.png"), None);
        assert_eq!(media_type("Report.PDF"), "application/pdf");
        assert_eq!(media_type("Makefile"), "application/octet-stream");
    }
}
