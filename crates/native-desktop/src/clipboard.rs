//! The Wayland clipboard's formats NSH's own clipboard leaves out, as the
//! GPUI app reads and writes them: a file manager's copied files
//! (`text/uri-list`, or GNOME's `x-special/gnome-copied-files`) pasted as
//! attachments, and an image copied in its own format with a PNG beside
//! it for apps that take only PNG. Parsing is plain and tested everywhere;
//! the clipboard itself is reached on Linux only.

use std::path::PathBuf;

/// Whether the clipboard's text could be a file list, so a paste asks for
/// one: no text, or only `file:` URLs, paths, comments and blank lines.
/// Ordinary prose pastes as text without the round trip.
pub fn candidate(text: Option<&str>) -> bool {
    text.is_none_or(|text| {
        text.lines().all(|line| {
            let line = line.trim();
            line.starts_with("file://")
                || line.starts_with('/')
                || line.starts_with('#')
                || line.is_empty()
        })
    })
}

/// A `file:` URL's local path, percent-decoded; none for another scheme
/// or another machine's file.
fn file_path(url: &str) -> Option<PathBuf> {
    let rest = url.strip_prefix("file://")?;
    let path = match rest.strip_prefix("localhost") {
        Some(path) => path,
        None => rest,
    };
    if !path.starts_with('/') {
        return None;
    }
    let bytes = path.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut at = 0;
    while at < bytes.len() {
        if bytes[at] == b'%' {
            let hex = std::str::from_utf8(bytes.get(at + 1..at + 3)?).ok()?;
            out.push(u8::from_str_radix(hex, 16).ok()?);
            at += 3;
        } else {
            out.push(bytes[at]);
            at += 1;
        }
    }
    use std::os::unix::ffi::OsStringExt as _;
    Some(PathBuf::from(std::ffi::OsString::from_vec(out)))
}

/// `path` as a `file:` URL, with what a URL cannot hold percent-encoded.
pub fn file_url(path: &std::path::Path) -> String {
    use std::os::unix::ffi::OsStrExt as _;
    let mut url = String::from("file://");
    for &byte in path.as_os_str().as_bytes() {
        if byte.is_ascii_alphanumeric() || b"/-._~".contains(&byte) {
            url.push(char::from(byte));
        } else {
            url.push_str(&format!("%{byte:02X}"));
        }
    }
    url
}

/// The paths of a copied file list, in order. GNOME's list starts with
/// `copy` or `cut`.
pub fn parse_paths(text: &str, gnome: bool) -> Result<Vec<PathBuf>, String> {
    let mut lines = text.lines();
    if gnome && !matches!(lines.next(), Some("copy" | "cut")) {
        return Err("The copied file list is invalid.".into());
    }
    let paths = lines
        .map(str::trim)
        .filter(|line| !line.is_empty() && !line.starts_with('#'))
        .map(|line| file_path(line).ok_or_else(|| "Only local files can be pasted.".to_owned()))
        .collect::<Result<Vec<_>, _>>()?;
    if paths.is_empty() {
        return Err("No files were copied.".into());
    }
    Ok(paths)
}

/// `image` as a PNG for the clipboard, unless it is one already.
pub fn png_beside(image: &[u8]) -> Result<Option<Vec<u8>>, String> {
    let format = image::guess_format(image).map_err(|err| err.to_string())?;
    if format == image::ImageFormat::Png {
        return Ok(None);
    }
    let decoded = image::load_from_memory(image).map_err(|err| err.to_string())?;
    let mut png = std::io::Cursor::new(Vec::new());
    decoded
        .write_to(&mut png, image::ImageFormat::Png)
        .map_err(|err| err.to_string())?;
    Ok(Some(png.into_inner()))
}

#[cfg(target_os = "linux")]
pub mod wayland {
    //! The Wayland clipboard (wl-clipboard-rs), off the engine thread.

    use std::io::Read;
    use std::os::fd::AsFd;
    use std::path::PathBuf;
    use std::time::{Duration, Instant};

    use rustix::event::{PollFd, PollFlags, Timespec};

    /// The files a file manager copied, when the clipboard holds a list;
    /// none when it holds something else.
    pub fn file_paths() -> Option<Result<Vec<PathBuf>, String>> {
        use wl_clipboard_rs::paste::{ClipboardType, MimeType, Seat, get_contents};
        let result = get_contents(
            ClipboardType::Regular,
            Seat::Unspecified,
            MimeType::Specific("text/uri-list"),
        )
        .or_else(|_| {
            get_contents(
                ClipboardType::Regular,
                Seat::Unspecified,
                MimeType::Specific("x-special/gnome-copied-files"),
            )
        });
        let Ok((mut pipe, mime)) = result else {
            return None;
        };
        Some(
            read_list(&mut pipe)
                .and_then(|text| super::parse_paths(&text, mime == "x-special/gnome-copied-files")),
        )
    }

    /// Reads the list the copying app writes, giving up after 2 s or 64 KB.
    fn read_list(pipe: &mut (impl Read + AsFd)) -> Result<String, String> {
        let deadline = Instant::now() + Duration::from_secs(2);
        let mut bytes = Vec::new();
        loop {
            let remaining = deadline.saturating_duration_since(Instant::now());
            let timeout = Timespec::try_from(remaining).map_err(|e| e.to_string())?;
            let mut descriptor = [PollFd::new(pipe, PollFlags::IN)];
            match rustix::event::poll(&mut descriptor, Some(&timeout)) {
                Ok(0) => return Err("Reading the copied file list timed out. Paste again.".into()),
                Ok(_) => {}
                Err(rustix::io::Errno::INTR) => continue,
                Err(error) => return Err(error.to_string()),
            }
            let mut buffer = [0; 4096];
            let count = pipe.read(&mut buffer).map_err(|e| e.to_string())?;
            if count == 0 {
                break;
            }
            bytes.extend_from_slice(&buffer[..count]);
            if bytes.len() > 64 * 1024 {
                return Err("The copied file list is too large.".into());
            }
        }
        String::from_utf8(bytes).map_err(|e| e.to_string())
    }

    /// Copies `image` in its own format, with a PNG beside it unless it is
    /// one.
    pub fn copy_image(image: Vec<u8>) -> Result<(), String> {
        use wl_clipboard_rs::copy::{MimeSource, MimeType, Options, Source};
        let mime = image::guess_format(&image)
            .map_err(|err| err.to_string())?
            .to_mime_type()
            .to_owned();
        let png = super::png_beside(&image)?;
        let mut sources = vec![MimeSource {
            source: Source::Bytes(image.into_boxed_slice()),
            mime_type: MimeType::Specific(mime),
        }];
        if let Some(png) = png {
            sources.push(MimeSource {
                source: Source::Bytes(png.into_boxed_slice()),
                mime_type: MimeType::Specific("image/png".into()),
            });
        }
        Options::new()
            .copy_multi(sources)
            .map_err(|error| error.to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn copied_file_lists_keep_their_order_and_decode_paths() {
        assert_eq!(
            parse_paths(
                "# copied files\r\nfile:///tmp/%C3%A9cran%20one.png\r\nfile:///tmp/logs.txt\r\n",
                false
            ),
            Ok(vec![
                PathBuf::from("/tmp/écran one.png"),
                PathBuf::from("/tmp/logs.txt")
            ])
        );
        assert_eq!(
            parse_paths("copy\nfile:///tmp/logs.txt\n", true),
            Ok(vec![PathBuf::from("/tmp/logs.txt")])
        );
        assert_eq!(
            parse_paths("file://localhost/tmp/a.txt", false),
            Ok(vec![PathBuf::from("/tmp/a.txt")])
        );
        let remote = Err("Only local files can be pasted.".to_owned());
        assert_eq!(parse_paths("https://example.com/file.txt", false), remote);
        assert_eq!(
            parse_paths("file://other-machine/tmp/file.txt", false),
            remote
        );
        assert_eq!(
            parse_paths("cut-ish\nfile:///tmp/a", true),
            Err("The copied file list is invalid.".to_owned())
        );
    }

    #[test]
    fn a_path_becomes_a_file_url_and_back() {
        let path = PathBuf::from("/tmp/écran one.png");
        let url = file_url(&path);
        assert_eq!(url, "file:///tmp/%C3%A9cran%20one.png");
        assert_eq!(parse_paths(&url, false), Ok(vec![path]));
    }

    #[test]
    fn ordinary_prose_pastes_without_asking_for_files() {
        assert!(!candidate(Some("please open /tmp/logs.txt")));
        assert!(candidate(Some("file:///tmp/logs.txt")));
        assert!(candidate(None));
    }

    #[test]
    fn a_png_needs_no_png_beside_it() {
        let mut png = std::io::Cursor::new(Vec::new());
        image::DynamicImage::new_rgb8(1, 1)
            .write_to(&mut png, image::ImageFormat::Png)
            .unwrap();
        assert_eq!(png_beside(png.get_ref()), Ok(None));
        let mut jpeg = std::io::Cursor::new(Vec::new());
        image::DynamicImage::new_rgb8(1, 1)
            .write_to(&mut jpeg, image::ImageFormat::Jpeg)
            .unwrap();
        let beside = png_beside(jpeg.get_ref()).unwrap().expect("a PNG");
        assert_eq!(
            image::guess_format(&beside).unwrap(),
            image::ImageFormat::Png
        );
    }
}
