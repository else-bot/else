//! Email in the chat: where each email that woke a bot is now, and the
//! email itself as the server fetches it from the inbox: who sent it to
//! whom, when, its text and its files.

use else_wire::email::{
    EmailAttachment, EmailMessage, EmailPerson, MailLocation, MessageRef, TurnMail,
};
use nsh_core::prelude::*;
use uuid::Uuid;

use crate::session;

/// Where one email is now, such as "Archived" or "Moved to Receipts".
pub fn place(location: &MailLocation) -> Option<String> {
    match location {
        MailLocation::Arrived | MailLocation::Unknown => None,
        MailLocation::Archived(_) => Some("Archived".to_owned()),
        MailLocation::Trashed(_) => Some("In Trash".to_owned()),
        MailLocation::Moved(moved) => Some(format!("Moved to {}", moved.folder)),
        MailLocation::Deleted(_) => Some("Deleted".to_owned()),
    }
}

/// The people of a header, joined.
pub fn people(people: &[EmailPerson]) -> String {
    people
        .iter()
        .map(EmailPerson::label)
        .collect::<Vec<_>>()
        .join(", ")
}

/// The reader's title: the email's subject, or "Email".
pub fn title(mail: &TurnMail) -> String {
    mail.subject
        .clone()
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| "Email".to_owned())
}

/// What the TSX reader opens an email by: its inbox and its place there.
pub fn key(mail: &TurnMail) -> String {
    serde_json::to_string(&(mail.account_id, &mail.message)).unwrap_or_default()
}

fn parse_key(key: &str) -> Result<(Uuid, MessageRef), String> {
    serde_json::from_str(key).map_err(|_| "This email cannot be opened.".to_owned())
}

/// When the email was sent, in the phone's time zone ("Tue 8 Dec 2026,
/// 09:41"); as the server gave it when it is no RFC 3339 time.
pub fn date_label(date: &str) -> String {
    chrono::DateTime::parse_from_rfc3339(date)
        .map(|d| {
            d.with_timezone(&chrono::Local)
                .format("%a %-d %b %Y, %H:%M")
                .to_string()
        })
        .unwrap_or_else(|_| date.to_owned())
}

/// A header of the email: "From", "To", "Cc", "Date", or "File" for an
/// attachment.
#[derive(Debug, Clone, Default, PartialEq, JsObject)]
pub struct EmailHeader {
    /// What it is.
    pub title: String,
    /// Its value.
    pub value: String,
}

/// An email as the reader shows it.
#[derive(Debug, Clone, Default, PartialEq, JsObject)]
pub struct EmailView {
    /// From, To, Cc and Date, those it has.
    pub headers: Vec<EmailHeader>,
    /// Its text.
    pub text: String,
    /// The text is cut short; the note under it says so.
    pub truncated_note: Option<String>,
    /// Its files, each "File" with its name and size.
    pub files: Vec<EmailHeader>,
    /// Each file's part in the message, as `openAttachment` takes it.
    pub parts: Vec<f64>,
    /// Each file's name, as the download note says it ("Unnamed").
    pub names: Vec<String>,
    /// Its HTML part as an offline page (`pages::email`), when it has one
    /// small enough to show.
    pub page: Option<crate::pages::Page>,
    /// Why there is no HTML to show although the email has some.
    pub html_note: Option<String>,
}

impl EmailView {
    pub fn of(email: &EmailMessage) -> Self {
        let header = |title: &str, value: String| EmailHeader {
            title: title.to_owned(),
            value,
        };
        let mut headers = vec![header("From", people(&email.from))];
        if !email.to.is_empty() {
            headers.push(header("To", people(&email.to)));
        }
        if !email.cc.is_empty() {
            headers.push(header("Cc", people(&email.cc)));
        }
        if let Some(date) = email.date.as_ref().or(email.received_at.as_ref()) {
            headers.push(header("Date", date_label(date)));
        }
        Self {
            headers,
            text: email.text.clone(),
            truncated_note: email
                .text_truncated
                .then(|| "The text is cut short here; the full email is in the inbox.".to_owned()),
            files: email
                .attachments
                .iter()
                .map(|file| {
                    header(
                        "File",
                        format!(
                            "{} · {}",
                            file.name.clone().unwrap_or_else(|| "Unnamed".to_owned()),
                            crate::files::size_label(file.size)
                        ),
                    )
                })
                .collect(),
            parts: email
                .attachments
                .iter()
                .map(|file| file.part as f64)
                .collect(),
            page: email
                .html
                .as_deref()
                .map(|html| crate::pages::email(html, &email.inline)),
            html_note: email
                .html_omitted
                .is_some()
                .then(|| "The HTML version is too large to show, so this is its text.".to_owned()),
            names: email
                .attachments
                .iter()
                .map(|file| file.name.clone().unwrap_or_else(|| "Unnamed".to_owned()))
                .collect(),
        }
    }
}

/// Downloads an email's attachment, without a bot, into a folder of its own
/// under the server's files, and offers it in the share sheet, where Quick
/// Look, Files and other apps take it.
pub async fn open_attachment(
    account: Uuid,
    message: MessageRef,
    file: &EmailAttachment,
) -> Result<(), String> {
    let server = session::current()?;
    let bytes = server
        .client
        .clone()
        .email_attachment(account, message, file.part)
        .await
        .map_err(|err| session::redact_keys(err.to_string()))?;
    let name = file
        .name
        .as_deref()
        .unwrap_or("attachment")
        .replace(['/', '\\'], "_");
    let name = match name.trim_start_matches('.') {
        "" => "attachment",
        name => name,
    };
    let dir = session::files_dir(server.profile.origin.as_str())
        .join("mail")
        .join(Uuid::new_v4().to_string());
    let path = dir.join(name);
    let path = blocking(move || {
        std::fs::create_dir_all(&dir)?;
        std::fs::write(&path, &bytes).map(|()| path)
    })
    .await
    .map_err(|err| err.to_string())?
    .map_err(|err| err.to_string())?;
    // A switch of servers during the download shows nothing over the next.
    if session::is_current(&server) {
        let _ = nsh_extra::share::show(nsh_extra::share::ShareRequest::new().file(path)).await;
    }
    Ok(())
}

/// Reading the email that woke a bot.
#[module]
pub struct Mail;

#[module]
impl Mail {
    /// The email a chat's mail line names (its `id`), as the inbox has it
    /// now; rejects with why it could not be fetched.
    pub async fn read(id: String) -> Result<EmailView, String> {
        let (account, message) = parse_key(&id)?;
        let server = session::current()?;
        server
            .client
            .clone()
            .view_email(account, message)
            .await
            .map(|email| EmailView::of(&email))
            .map_err(|err| session::redact_keys(err.to_string()))
    }

    /// Downloads the email's attachment `part` (named `name`) and opens it
    /// in the share sheet; rejects with "Could not download …" and why.
    pub async fn open_attachment(id: String, part: f64, name: String) -> Result<(), String> {
        let (account, message) = parse_key(&id)?;
        let file = EmailAttachment {
            part: part as usize,
            name: (name != "Unnamed").then_some(name.clone()),
            media_type: String::new(),
            size: 0,
        };
        open_attachment(account, message, &file)
            .await
            .map_err(|error| format!("Could not download {name}: {error}"))
    }
}

#[cfg(test)]
mod tests {
    use else_wire::email::{EmailAttachment, MailMove};

    use super::*;

    fn person(name: Option<&str>, address: Option<&str>) -> EmailPerson {
        EmailPerson {
            name: name.map(str::to_owned),
            address: address.map(str::to_owned),
        }
    }

    #[test]
    fn a_mail_line_opens_the_email_it_names() {
        let mail = TurnMail {
            account_id: Uuid::nil(),
            message: MessageRef {
                folder: "INBOX".into(),
                uid_validity: 7,
                uid: 42,
            },
            subject: Some("  ".into()),
            sender: None,
            location: MailLocation::Moved(MailMove {
                folder: "Receipts".into(),
                by_bot_id: None,
                by_turn_id: None,
                at: "2026-12-08T09:41:00Z".into(),
            }),
        };
        let (account, message) = parse_key(&key(&mail)).unwrap();
        assert_eq!(account, Uuid::nil());
        assert_eq!(message.uid, 42);
        assert_eq!(message.folder, "INBOX");
        assert_eq!(title(&mail), "Email");
        assert_eq!(place(&mail.location).as_deref(), Some("Moved to Receipts"));
        assert_eq!(
            parse_key("nonsense").unwrap_err(),
            "This email cannot be opened."
        );
    }

    #[test]
    fn the_reader_lists_the_headers_it_has_and_the_files() {
        let email = EmailMessage {
            from: vec![person(Some("Ada"), Some("ada@example.com"))],
            to: vec![
                person(None, Some("me@example.com")),
                person(Some("Bob"), None),
            ],
            date: Some("yesterday".into()),
            text: "Hello".into(),
            text_truncated: true,
            attachments: vec![EmailAttachment {
                part: 2,
                name: None,
                media_type: "application/pdf".into(),
                size: 6_200,
            }],
            ..serde_json::from_str("{}").unwrap()
        };
        let view = EmailView::of(&email);
        let headers: Vec<_> = view
            .headers
            .iter()
            .map(|h| (h.title.as_str(), h.value.as_str()))
            .collect();
        assert_eq!(
            headers,
            [
                ("From", "Ada <ada@example.com>"),
                ("To", "me@example.com, Bob"),
                ("Date", "yesterday"),
            ]
        );
        assert_eq!(view.files[0].value, "Unnamed · 6.2 kB");
        assert_eq!(
            view.truncated_note.as_deref(),
            Some("The text is cut short here; the full email is in the inbox.")
        );
        assert_eq!(view.page, None);
        assert_eq!(view.html_note, None);
    }

    #[test]
    fn an_email_with_html_shows_it_as_a_page_or_says_why_not() {
        let email: EmailMessage = serde_json::from_value(serde_json::json!({
            "html": "<p>Hi</p><img src=\"https://t.example/p.gif\">",
        }))
        .unwrap();
        let page = EmailView::of(&email).page.unwrap();
        assert!(
            page.html
                .ends_with("<body><p>Hi</p><img src=\"https://t.example/p.gif\"></body></html>")
        );
        assert_eq!(
            page.blocked_note.as_deref(),
            Some("Remote images blocked (1). Nothing was loaded from the sender's servers.")
        );
        let omitted: EmailMessage =
            serde_json::from_value(serde_json::json!({ "html_omitted": "too_large" })).unwrap();
        let view = EmailView::of(&omitted);
        assert_eq!(view.page, None);
        assert_eq!(
            view.html_note.as_deref(),
            Some("The HTML version is too large to show, so this is its text.")
        );
    }
}
