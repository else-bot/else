//! HTML the owner reads but nobody vouches for (an email's HTML part, a
//! visual a bot attached), made into a page a web view shows offline: a
//! Content-Security-Policy in front of it lets no script run and nothing
//! load from the network, only `data:` images, fonts and inline styles.
//! The web view itself runs one script of the app's (the TSX `SafePage`),
//! which page policies do not reach: it hands link presses and the page's
//! height to the app, and the app opens only web and mail links, outside.
//!
//! A visual reads the app's theme as `var(--name)`, the names
//! `else-visual` gives it, so one visual follows light and dark.

use nsh_core::prelude::*;
use uuid::Uuid;

use crate::session;

/// The policy every page starts with. A policy only narrows another, so
/// one the HTML brings along cannot widen it.
const POLICY: &str = "default-src 'none'; img-src data:; media-src data:; font-src data:; \
                      style-src 'unsafe-inline'; form-action 'none'; base-uri 'none'";

/// Largest visual shown (`else_visual::MAX_BYTES`).
const MAX_VISUAL_BYTES: usize = 512 * 1024;

/// The app's theme colors, as TSX reads them (`token(..)`, `#rrggbbaa`).
#[derive(Debug, Clone, Default, PartialEq, JsObject)]
pub struct PageTheme {
    pub dark: bool,
    pub background: String,
    pub foreground: String,
    pub muted: String,
    pub muted_foreground: String,
    pub card: String,
    pub border: String,
    pub primary: String,
    pub primary_foreground: String,
    pub accent: String,
    pub success: String,
    pub warning: String,
    pub danger: String,
    /// The corner radius, in points.
    pub radius: f64,
}

/// A page ready for a web view, and what it left out.
#[derive(Debug, Clone, Default, PartialEq, JsObject)]
pub struct Page {
    /// The whole document.
    pub html: String,
    /// "Remote images blocked (2). …", when the HTML asked for any.
    pub blocked_note: Option<String>,
}

fn head(extra_css: &str) -> String {
    format!(
        "<!doctype html><html><head><meta http-equiv=\"Content-Security-Policy\" \
         content=\"{POLICY}\"><meta charset=\"utf-8\">\
         <meta name=\"viewport\" content=\"width=device-width, initial-scale=1\">\
         <style>{extra_css}</style></head><body>"
    )
}

/// A CSS color the theme gave, or `fallback` for one that is no plain hex
/// color (a stray `;` must not end the declaration).
fn color(value: &str, fallback: &str) -> String {
    let hex = value.strip_prefix('#').unwrap_or("");
    if matches!(hex.len(), 3 | 4 | 6 | 8) && hex.bytes().all(|b| b.is_ascii_hexdigit()) {
        value.to_owned()
    } else {
        fallback.to_owned()
    }
}

/// The variables a visual reads, then a transparent page in the app's
/// type, as `else-visual` lays it.
fn visual_css(theme: &PageTheme) -> String {
    let dark = theme.dark;
    let pick = |light: &str, night: &str| if dark { night } else { light }.to_owned();
    let vars = [
        (
            "background",
            color(&theme.background, &pick("#ffffff", "#18181b")),
        ),
        (
            "foreground",
            color(&theme.foreground, &pick("#09090b", "#fafafa")),
        ),
        ("muted", color(&theme.muted, &pick("#f4f4f5", "#27272a"))),
        (
            "muted-foreground",
            color(&theme.muted_foreground, &pick("#71717a", "#a1a1aa")),
        ),
        ("card", color(&theme.card, &pick("#fafafa", "#202024"))),
        ("border", color(&theme.border, &pick("#e4e4e7", "#3f3f46"))),
        (
            "primary",
            color(&theme.primary, &pick("#2563eb", "#3b82f6")),
        ),
        (
            "primary-foreground",
            color(&theme.primary_foreground, "#ffffff"),
        ),
        ("accent", color(&theme.accent, &pick("#f4f4f5", "#27272a"))),
        (
            "success",
            color(&theme.success, &pick("#16a34a", "#22c55e")),
        ),
        (
            "warning",
            color(&theme.warning, &pick("#d97706", "#f59e0b")),
        ),
        ("danger", color(&theme.danger, &pick("#dc2626", "#ef4444"))),
        ("info", pick("#0284c7", "#0ea5e9")),
        ("chart-1", "#3b82f6".to_owned()),
        ("chart-2", "#22c55e".to_owned()),
        ("chart-3", "#f59e0b".to_owned()),
        ("chart-4", "#a855f7".to_owned()),
        ("chart-5", "#ec4899".to_owned()),
    ];
    let mut css = String::from(":root {");
    for (name, value) in vars {
        css.push_str(&format!(" --{name}: {value};"));
    }
    let radius = if theme.radius.is_finite() && theme.radius >= 0.0 {
        theme.radius
    } else {
        8.0
    };
    css.push_str(&format!(
        " --radius: {radius}px; --font-sans: \"Inter\", system-ui, sans-serif; \
         --font-mono: \"JetBrains Mono\", ui-monospace, monospace; color-scheme: {}; }}\n\
         :root, html, body {{ margin: 0; padding: 0; background: transparent; \
         color: var(--foreground); font-family: var(--font-sans); font-size: 14px; \
         line-height: 1.45; overflow-x: hidden; }}\n\
         code, pre, kbd, samp {{ font-family: var(--font-mono); }}\n",
        if dark { "dark" } else { "light" },
    ));
    css
}

/// A visual's page in the app's theme.
pub fn visual(source: &str, theme: &PageTheme) -> Result<Page, String> {
    if source.len() > MAX_VISUAL_BYTES {
        return Err(format!(
            "The visual is {} bytes; the limit is {MAX_VISUAL_BYTES}.",
            source.len()
        ));
    }
    Ok(Page {
        html: format!("{}{source}</body></html>", head(&visual_css(theme))),
        blocked_note: None,
    })
}

/// An email's page: on white, as mail is written for, its own images
/// (`cid:`) shown from the message, remote ones left out and counted.
pub fn email(html: &str, inline: &[else_wire::email::Inline]) -> Page {
    let (body, blocked) = images(html, inline);
    Page {
        html: format!(
            "{}{body}</body></html>",
            head(
                "html, body { margin: 0; background: #ffffff; color: #111111; \
                 font-family: system-ui, sans-serif; font-size: 14px; } \
                 body { padding: 12px; overflow-wrap: anywhere; } img { max-width: 100%; height: auto; }"
            )
        ),
        blocked_note: (blocked > 0).then(|| {
            format!(
                "Remote images blocked ({blocked}). Nothing was loaded from the sender's servers."
            )
        }),
    }
}

/// `html` with each `<img>` whose source is one of the message's own parts
/// (`cid:`) pointing at its data, and how many images ask for the network.
fn images(html: &str, inline: &[else_wire::email::Inline]) -> (String, usize) {
    // ASCII lowercasing keeps every byte where it was.
    let lower = html.to_ascii_lowercase();
    let mut out = String::with_capacity(html.len());
    let mut blocked = 0;
    let mut copied = 0;
    let mut at = 0;
    while let Some(found) = lower[at..].find("<img") {
        let tag_start = at + found;
        let tag_end = lower[tag_start..]
            .find('>')
            .map_or(lower.len(), |end| tag_start + end);
        at = tag_end;
        let Some((start, end)) = src_value(&lower, tag_start, tag_end) else {
            continue;
        };
        let value = html[start..end].trim();
        let lowered = value.to_ascii_lowercase();
        if let Some(id) = lowered.strip_prefix("cid:") {
            let id = &value[value.len() - id.len()..];
            if let Some(part) = inline
                .iter()
                .find(|part| part.content_id.eq_ignore_ascii_case(id))
            {
                out.push_str(&html[copied..start]);
                out.push_str(&format!(
                    "data:{};base64,{}",
                    attribute_safe(&part.media_type),
                    attribute_safe(&part.data_base64)
                ));
                copied = end;
            }
        } else if lowered.starts_with("http:")
            || lowered.starts_with("https:")
            || lowered.starts_with("//")
        {
            blocked += 1;
        }
    }
    out.push_str(&html[copied..]);
    (out, blocked)
}

/// Where the value of the `src` attribute of the tag in `lower[start..end]`
/// is, without its quotes.
fn src_value(lower: &str, start: usize, end: usize) -> Option<(usize, usize)> {
    let tag = &lower[start..end];
    let mut from = 0;
    while let Some(found) = tag[from..].find("src") {
        let name = from + found;
        from = name + 3;
        // Only the attribute itself, not `data-src` or `srcset`.
        let before = tag[..name].chars().next_back();
        if !before.is_some_and(char::is_whitespace) {
            continue;
        }
        let rest = tag[from..].trim_start();
        let Some(rest) = rest.strip_prefix('=') else {
            continue;
        };
        let value = rest.trim_start();
        // `value` ends where the tag does.
        let value_at = end - value.len();
        return Some(match value.chars().next() {
            Some(quote @ ('"' | '\'')) => {
                let inner = value_at + 1;
                let close = lower[inner..end].find(quote).map_or(end, |at| inner + at);
                (inner, close)
            }
            _ => {
                let close = lower[value_at..end]
                    .find(char::is_whitespace)
                    .map_or(end, |at| value_at + at);
                // A self-closing tag's `/` is not the value's.
                let close = value_at + lower[value_at..close].trim_end_matches('/').len();
                (value_at, close)
            }
        });
    }
    None
}

/// Only characters that cannot end a quoted attribute.
fn attribute_safe(value: &str) -> String {
    value
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '/' | '=' | '-' | '.'))
        .collect()
}

/// Where a link a page posted goes: a web page or a mail address opens
/// outside, in the browser or the mail client; anything else nowhere.
fn outside_link(url: &str) -> Option<url::Url> {
    let url = url::Url::parse(url).ok()?;
    matches!(url.scheme(), "http" | "https" | "mailto").then_some(url)
}

/// Pages of HTML nobody vouches for, for a web view.
#[module]
pub struct Pages;

#[module]
impl Pages {
    /// The page of the visual `file` of `bot`'s chat, in `theme`; fetched
    /// first.
    pub async fn visual(bot: String, file: String, theme: PageTheme) -> Result<Page, String> {
        let bot = Uuid::parse_str(&bot).map_err(|_| "This chat cannot be found.".to_owned())?;
        let file = Uuid::parse_str(&file).map_err(|_| "This file cannot be found.".to_owned())?;
        let path = crate::room::room(bot)?.local_file(file).await?;
        let source = std::fs::read_to_string(&path)
            .map_err(|err| session::redact_keys(format!("Cannot read the visual: {err}")))?;
        visual(&source, &theme)
    }

    /// Opens a link a page posted, if it is a web or mail link; resolves
    /// whether it opened.
    pub async fn open_link(url: String) -> bool {
        match outside_link(&url) {
            Some(url) => open_url(url.as_str()).await,
            None => false,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use else_wire::email::Inline;

    fn logo() -> Inline {
        Inline {
            content_id: "logo@x".to_owned(),
            media_type: "image/png".to_owned(),
            data_base64: "iVBO\"><script>".to_owned(),
        }
    }

    #[test]
    fn an_email_shows_its_own_images_and_counts_the_remote_ones() {
        let html = r#"<p>Hi</p><IMG alt="x" SRC="cid:LOGO@x"><img data-src="https://a.example/1" src='https://t.example/p.gif'><img srcset="x" src=//cdn.example/y.png/><img src="data:image/png;base64,AA">"#;
        let (body, blocked) = images(html, &[logo()]);
        assert_eq!(
            body,
            r#"<p>Hi</p><IMG alt="x" SRC="data:image/png;base64,iVBOscript"><img data-src="https://a.example/1" src='https://t.example/p.gif'><img srcset="x" src=//cdn.example/y.png/><img src="data:image/png;base64,AA">"#
        );
        assert_eq!(blocked, 2);
    }

    #[test]
    fn an_email_page_lets_nothing_run_or_load_and_says_what_it_blocked() {
        let page = email(
            r#"<img src="https://t.example/p.gif"><script>alert(1)</script>"#,
            &[],
        );
        assert!(page.html.starts_with(
            "<!doctype html><html><head><meta http-equiv=\"Content-Security-Policy\" \
             content=\"default-src 'none'; img-src data:; media-src data:; font-src data:; \
             style-src 'unsafe-inline'; form-action 'none'; base-uri 'none'\">"
        ));
        assert!(page.html.ends_with(
            "<body><img src=\"https://t.example/p.gif\"><script>alert(1)</script></body></html>"
        ));
        assert_eq!(
            page.blocked_note.as_deref(),
            Some("Remote images blocked (1). Nothing was loaded from the sender's servers.")
        );
        assert_eq!(email("<p>Plain</p>", &[]).blocked_note, None);
    }

    #[test]
    fn a_visual_reads_the_theme_and_a_bad_color_falls_back() {
        let theme = PageTheme {
            dark: true,
            background: "#101010ff".to_owned(),
            primary: "red; background: url(https://x.example)".to_owned(),
            radius: 6.0,
            ..PageTheme::default()
        };
        let page = visual("<div>Chart</div>", &theme).unwrap();
        assert!(page.html.contains(" --background: #101010ff;"));
        assert!(page.html.contains(" --primary: #3b82f6;"));
        assert!(page.html.contains(" --radius: 6px;"));
        assert!(page.html.contains("color-scheme: dark;"));
        assert!(page.html.ends_with("<body><div>Chart</div></body></html>"));
        assert_eq!(
            visual(&"x".repeat(512 * 1024 + 1), &theme).unwrap_err(),
            "The visual is 524289 bytes; the limit is 524288."
        );
    }

    #[test]
    fn only_web_and_mail_links_open_outside() {
        let opens = |url: &str| outside_link(url).map(|url| url.to_string());
        assert_eq!(
            opens("https://example.com/a").as_deref(),
            Some("https://example.com/a")
        );
        assert_eq!(
            opens("mailto:me@example.com").as_deref(),
            Some("mailto:me@example.com")
        );
        assert_eq!(opens("file:///etc/passwd"), None);
        assert_eq!(opens("javascript:alert(1)"), None);
        assert_eq!(opens("about:blank#x"), None);
    }
}
