//! Email in the chat: the mail that woke a bot, before what it did with it,
//! with where each one is now; a tap reads the email as the server fetches
//! it from the inbox: who sent it to whom, when, its text and its files.
//! A tap on a file downloads it, without a bot, and opens the share sheet.

use else_wire::email::{EmailAttachment, EmailMessage, EmailPerson, MailLocation, TurnMail};
use nsh_base::nav_page;
use nsh_core::prelude::*;
use nsh_extra::share::{self, ShareRequest};
use uuid::Uuid;

use super::files::{server_dir, size_label};
use super::list;
use super::parts::{self, colors};
use super::session;

/// Where one email is now, such as "Archived" or "Moved to Receipts".
fn place(location: &MailLocation) -> Option<String> {
    match location {
        MailLocation::Arrived | MailLocation::Unknown => None,
        MailLocation::Archived(_) => Some("Archived".to_owned()),
        MailLocation::Trashed(_) => Some("In Trash".to_owned()),
        MailLocation::Moved(moved) => Some(format!("Moved to {}", moved.folder)),
        MailLocation::Deleted(_) => Some("Deleted".to_owned()),
    }
}

fn people(people: &[EmailPerson]) -> String {
    people
        .iter()
        .map(EmailPerson::label)
        .collect::<Vec<_>>()
        .join(", ")
}

pub fn card(mails: Vec<TurnMail>) -> impl IntoElement {
    let rows: Vec<AnyElement> = mails
        .into_iter()
        .map(|mail| {
            let subject = mail
                .subject
                .clone()
                .filter(|s| !s.trim().is_empty())
                .unwrap_or_else(|| "(no subject)".to_owned());
            let from = mail.sender.clone().unwrap_or_else(|| "Someone".to_owned());
            let gone = matches!(mail.location, MailLocation::Deleted(_));
            let where_now = place(&mail.location);
            view()
                .gap(px(2.0))
                .active(|s| s.opacity(0.6))
                .role(AccessibilityRole::Button)
                .label(format!("Email from {from}: {subject}"))
                .on_press(move || {
                    if !gone {
                        open(mail.clone())
                    }
                })
                .child(
                    text(format!("From {from}"))
                        .number_of_lines(1)
                        .text_size(px(13.0))
                        .text_color(colors::secondary()),
                )
                .child(
                    text(subject)
                        .number_of_lines(2)
                        .text_size(px(15.0))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(colors::label()),
                )
                .child(where_now.map(|line| {
                    text(line)
                        .text_size(px(13.0))
                        .text_color(colors::secondary())
                }))
                .into_element()
        })
        .collect();
    view()
        .mx_4()
        .my_2()
        .p_4()
        .gap_3()
        .rounded(px(16.0))
        .border_curve(BorderCurve::Continuous)
        .bg(colors::card())
        .border_1()
        .border_color(colors::separator())
        .child(
            text("NEW EMAIL")
                .text_size(px(13.0))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(colors::tint()),
        )
        .children(rows)
}

fn open(mail: TurnMail) {
    let key = format!("email-{}-{}", mail.account_id, mail.message.uid);
    super::push(key.clone(), move || reader(mail.clone(), key.clone()));
}

/// One email as the inbox has it now.
fn reader(mail: TurnMail, key: String) -> NavPage {
    let account: Uuid = mail.account_id;
    let shown_mail = mail.clone();
    let message = mail.message.clone();
    let email = resource(
        || Some(()),
        move |(), _| {
            let client = session::server().client.clone();
            let message = message.clone();
            async move {
                client
                    .view_email(account, message)
                    .await
                    .map_err(|err| err.to_string())
            }
        },
    );
    let body = dynamic(move || match (email.get(), email.error()) {
        (None, None) => Some(parts::footnote("Loading…").into_element()),
        (None, Some(message)) => Some(parts::footnote(message).into_element()),
        (Some(email), _) => Some(untracked(|| shown(&shown_mail, email)).into_element()),
    });
    nav_page()
        .key(key)
        .title(
            mail.subject
                .clone()
                .filter(|s| !s.trim().is_empty())
                .unwrap_or_else(|| "Email".to_owned()),
        )
        .header_large_title(false)
        .child(
            scroll()
                .flex_1()
                .bg(colors::background())
                .child(view().py_6().gap_6().child(body)),
        )
}

/// Downloads one attachment into a folder of its own and offers it in the
/// share sheet, where Quick Look, Files and other apps take it.
async fn open_file(mail: &TurnMail, file: &EmailAttachment) -> Result<(), String> {
    let server = session::server();
    let bytes = server
        .client
        .clone()
        .email_attachment(mail.account_id, mail.message.clone(), file.part)
        .await
        .map_err(|err| err.to_string())?;
    let name = file
        .name
        .as_deref()
        .unwrap_or("attachment")
        .replace(['/', '\\'], "_");
    let name = match name.trim_start_matches('.') {
        "" => "attachment",
        name => name,
    };
    let dir = server_dir(server.profile.origin.as_str())
        .join("mail")
        .join(Uuid::new_v4().to_string());
    std::fs::create_dir_all(&dir).map_err(|err| err.to_string())?;
    let path = dir.join(name);
    std::fs::write(&path, &bytes).map_err(|err| err.to_string())?;
    let _ = share::show(ShareRequest::new().file(path)).await;
    Ok(())
}

/// The attachment download under way on this screen, or why the last failed.
#[derive(Clone, PartialEq)]
enum Download {
    Idle,
    Running(String),
    Failed(String),
}

fn shown(mail: &TurnMail, email: EmailMessage) -> impl IntoElement {
    let status = signal(Download::Idle);
    let header = |title: &'static str, value: String| list::link_row(title, value, None::<fn()>);
    let mut headers = vec![header("From", people(&email.from))];
    if !email.to.is_empty() {
        headers.push(header("To", people(&email.to)));
    }
    if !email.cc.is_empty() {
        headers.push(header("Cc", people(&email.cc)));
    }
    if let Some(date) = email.date.clone().or_else(|| email.received_at.clone()) {
        let date = chrono::DateTime::parse_from_rfc3339(&date)
            .map(|d| {
                d.with_timezone(&chrono::Local)
                    .format("%a %-d %b %Y, %H:%M")
                    .to_string()
            })
            .unwrap_or(date);
        headers.push(header("Date", date));
    }
    let files: Vec<AnyElement> = email
        .attachments
        .iter()
        .map(|file| {
            let name = file.name.clone().unwrap_or_else(|| "Unnamed".to_owned());
            let (mail, file) = (mail.clone(), file.clone());
            list::link_row(
                "File",
                format!("{name} · {}", size_label(file.size)),
                Some(move || {
                    if matches!(status.get(), Download::Running(_)) {
                        return;
                    }
                    let (mail, file, name) = (mail.clone(), file.clone(), name.clone());
                    status.set(Download::Running(format!("Downloading {name}…")));
                    spawn(async move {
                        status.set(match open_file(&mail, &file).await {
                            Ok(()) => Download::Idle,
                            Err(error) => {
                                Download::Failed(format!("Could not download {name}: {error}"))
                            }
                        });
                    });
                }),
            )
        })
        .collect();
    view()
        .gap_6()
        .child(list::section(None, headers, None))
        .child(
            view().child(
                parts::group().p_4().child(
                    text(email.text.clone())
                        .selectable(true)
                        .text_size(px(15.0))
                        .line_height(px(21.0))
                        .text_color(colors::label()),
                ),
            ),
        )
        .child(email.text_truncated.then(|| {
            parts::footnote("The text is cut short here; the full email is in the inbox.")
        }))
        .child((!files.is_empty()).then(|| list::section(Some("Attachments"), files, None)))
        .child(dynamic(move || match status.get() {
            Download::Idle => None,
            Download::Running(line) | Download::Failed(line) => Some(parts::footnote(line)),
        }))
}
