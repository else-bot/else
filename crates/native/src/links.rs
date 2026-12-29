//! Where a link in a message goes: a web page opens in the browser, a
//! local file (an absolute path or a `file:` URL, a line anchor dropped) in
//! its default app; anything else stays where it is. The GPUI app's rule.

use nsh_core::prelude::*;
use std::path::{Path, PathBuf};
use url::Url;

#[derive(Debug, Clone, PartialEq, Eq)]
enum LinkTarget {
    Web(Url),
    File(PathBuf),
}

impl LinkTarget {
    fn parse(destination: &str) -> Option<Self> {
        if Path::new(destination).is_absolute() {
            return Some(Self::File(PathBuf::from(strip_line_anchor(destination))));
        }
        let url = Url::parse(destination).ok()?;
        match url.scheme() {
            "http" | "https" => Some(Self::Web(url)),
            "file" => url.to_file_path().ok().map(Self::File),
            _ => None,
        }
    }

    /// The full destination, as a link's tooltip shows it.
    fn destination(&self) -> String {
        match self {
            Self::Web(url) => url.to_string(),
            Self::File(path) => path.display().to_string(),
        }
    }
}

fn strip_line_anchor(path: &str) -> &str {
    match path.rsplit_once('#') {
        Some((file, anchor)) if is_line_anchor(anchor) => file,
        _ => path,
    }
}

fn is_line_anchor(anchor: &str) -> bool {
    let digits = |s: &str| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit());
    let position = |s: &str| match s.split_once('C') {
        Some((line, column)) => digits(line) && digits(column),
        None => digits(s),
    };
    let Some(range) = anchor.strip_prefix('L') else {
        return false;
    };
    match range.split_once('-') {
        Some((start, end)) => position(start) && position(end.strip_prefix('L').unwrap_or(end)),
        None => position(range),
    }
}

/// Opening links found in messages.
#[module]
pub struct Links;

#[module]
impl Links {
    /// Opens the link `url` where it goes; resolves `false` for one that
    /// goes nowhere this app opens (a relative path, `javascript:`).
    pub async fn open(url: String) -> Result<bool, String> {
        match LinkTarget::parse(&url) {
            Some(LinkTarget::Web(url)) => Ok(open_url(url.as_str()).await),
            Some(LinkTarget::File(path)) => open_path(path).await.map(|()| true),
            None => Ok(false),
        }
    }

    /// Where `url` goes, in full, or null for a link that goes nowhere.
    pub fn destination(url: String, _cx: &mut ModuleCx) -> Option<String> {
        LinkTarget::parse(&url).map(|target| target.destination())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn file(path: &str) -> Option<LinkTarget> {
        Some(LinkTarget::File(PathBuf::from(path)))
    }

    #[test]
    fn link_destinations_resolve_to_what_the_desktop_opens() {
        let web = |url: &str| Some(LinkTarget::Web(Url::parse(url).unwrap()));
        for (destination, expected) in [
            (
                "https://example.com/a?b=1#c",
                web("https://example.com/a?b=1#c"),
            ),
            ("http://example.com", web("http://example.com")),
            ("/home/me/report.json", file("/home/me/report.json")),
            ("/home/me/src/main.rs#L12", file("/home/me/src/main.rs")),
            ("/home/me/src/main.rs#L12-L20", file("/home/me/src/main.rs")),
            ("/home/me/src/main.rs#L12-20", file("/home/me/src/main.rs")),
            ("/home/me/src/main.rs#L12C3", file("/home/me/src/main.rs")),
            ("/home/me/notes#1.md", file("/home/me/notes#1.md")),
            ("/home/me/issue#L", file("/home/me/issue#L")),
            (
                "file:///home/me/my%20report.json",
                file("/home/me/my report.json"),
            ),
            ("file://other-host/home/me/report.json", None),
            ("report.json", None),
            ("../report.json", None),
            ("javascript:alert(1)", None),
            ("data:text/html,hi", None),
            ("mailto:me@example.com", None),
            ("", None),
        ] {
            assert_eq!(LinkTarget::parse(destination), expected, "{destination:?}");
        }
    }

    #[test]
    fn the_tooltip_shows_the_full_destination() {
        let shown = |url: &str| LinkTarget::parse(url).map(|target| target.destination());
        assert_eq!(
            shown("file:///home/me/my%20report.json").as_deref(),
            Some("/home/me/my report.json")
        );
        assert_eq!(
            shown("https://example.com/a b").as_deref(),
            Some("https://example.com/a%20b")
        );
    }
}
