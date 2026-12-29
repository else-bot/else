//! A draft's card: what the bot drafted, and Send, Edit and Discard. Send
//! and Edit carry the version shown, so a draft changed meanwhile is not
//! sent or overwritten.

use else_client::request::Request;
use else_wire::outgoing::{DraftAttachment, DraftContent, DraftEdit, OutgoingDraft};
use nsh_core::prelude::*;

use super::{AskItem, CardOp, CardState};
use crate::api::Message;
use crate::conversation::{Ask, AskKey};
use crate::room::Room;
use crate::session;

/// A draft's card.
#[derive(Debug, Clone, Default, PartialEq, JsObject)]
pub struct DraftCard {
    /// A warning about where it came from.
    pub provenance: Option<String>,
    /// "To …".
    pub to: Option<String>,
    /// Copies, joined.
    pub cc: Option<String>,
    /// Hidden copies, joined.
    pub bcc: Option<String>,
    /// An email's subject, when the title does not already say it.
    pub subject: Option<String>,
    /// Its text.
    pub body: String,
    /// The files it carries, by name.
    pub files: Vec<String>,
    /// Send approves it; else the turn has ended and Send asks the bot in the
    /// chat to send it as it is.
    pub can_approve: bool,
    /// Who Send's confirmation says it goes to.
    pub confirm_to: String,
    /// The version shown, which Send's confirmation approves and no other.
    pub version: f64,
    /// It has a subject to edit.
    pub has_subject: bool,
    /// The subject being edited starts from this.
    pub edit_subject: String,
    /// The text being edited starts from this.
    pub edit_body: String,
    /// The main button: "Approve & send" or "Approve & post".
    pub approve_label: String,
    /// "Approve always" shows: the draft has a kind to approve always, and
    /// its turn has not ended.
    pub can_approve_always: bool,
    /// What "Approve always" also covers, as the footer says it.
    pub always_note: Option<String>,
    /// The last action's outcome is unknown: "Retry same action" sends it
    /// again unchanged.
    pub retry: bool,
}

pub(super) fn show(item: &mut AskItem, draft: &OutgoingDraft, retry: bool) {
    item.kind = "draft".into();
    item.id = draft.id.to_string();
    item.eyebrow = "DRAFT TO REVIEW".into();
    item.title = draft.content.title();
    item.draft = Some(DraftCard {
        retry,
        ..card(draft)
    });
}

/// What "Approve always" also approves, under a draft that has a kind.
fn always_note(draft: &OutgoingDraft) -> Option<String> {
    (draft.kind.is_some() && draft.can_approve).then(|| {
        format!(
            "Approve always also approves later {} without asking.{}",
            draft.content.kind_label(),
            if draft.content.sends_as_owner() {
                " They go out from your own account, to this chat only."
            } else {
                ""
            }
        )
    })
}

fn card(draft: &OutgoingDraft) -> DraftCard {
    let (cc, bcc) = match &draft.content {
        DraftContent::Email { cc, bcc, .. } => (cc.join(", "), bcc.join(", ")),
        _ => (String::new(), String::new()),
    };
    let title = draft.content.title();
    let recipient = draft.content.recipient();
    let edit = draft.edit();
    DraftCard {
        provenance: draft.provenance_note().map(str::to_owned),
        confirm_to: recipient.clone().unwrap_or_else(|| "its recipient".into()),
        to: recipient,
        cc: (!cc.is_empty()).then_some(cc),
        bcc: (!bcc.is_empty()).then_some(bcc),
        // An email's title is its subject, so it is not repeated below.
        subject: draft
            .content
            .subject()
            .map(str::to_owned)
            .filter(|s| !s.is_empty() && *s != title),
        body: draft.content.body().to_owned(),
        files: draft
            .content
            .attachments()
            .iter()
            .map(|file| file.name.clone())
            .collect(),
        can_approve: draft.can_approve,
        version: draft.version as f64,
        has_subject: edit.subject.is_some(),
        edit_subject: edit.subject.clone().unwrap_or_default(),
        edit_body: edit.body,
        approve_label: draft.content.approve_label().into(),
        can_approve_always: draft.kind.is_some() && draft.can_approve,
        always_note: always_note(draft),
        retry: false,
    }
}

/// A label and its value, on a draft's receipt ("To", "a@example.com").
#[derive(Debug, Clone, Default, PartialEq, JsObject)]
pub struct DraftField {
    pub label: String,
    pub value: String,
}

/// A settled draft, folded to one line that expands to what it said.
#[derive(Debug, Clone, Default, PartialEq, JsObject)]
pub struct DraftReceiptItem {
    /// The draft's id, for Stop approving always.
    pub id: String,
    /// What it is: "Mail", "Telegram".
    pub title: String,
    /// What became of it, and when: "Email sent · 3 Dec, 09:14".
    pub status: String,
    /// Who it went to.
    pub audience: String,
    /// `"success"`, `"danger"`, `"warning"` or `"muted"`.
    pub tone: String,
    pub sent: bool,
    /// An email: its icon is mail, else a message.
    pub email: bool,
    /// Its files, by name.
    pub files: Vec<String>,
    /// This build can show what it said; expanding shows the rest.
    pub readable: bool,
    pub subject: Option<String>,
    pub fields: Vec<DraftField>,
    pub body: String,
    /// "You approve {kind} always.", with Stop approving always beside it.
    pub approves_always: Option<String>,
    /// Why it was discarded, failed or may not have arrived.
    pub detail: Option<String>,
    /// What to do about a failed or uncertain one.
    pub advice: Option<String>,
}

/// The receipt a settled draft folds to. `always` says whether the owner
/// approves its kind always; `stamp` writes a time as the transcript does.
pub(crate) fn receipt(
    draft: &OutgoingDraft,
    always: bool,
    stamp: impl Fn(chrono::DateTime<chrono::Utc>) -> String,
) -> DraftReceiptItem {
    use else_wire::outgoing::DraftStatus;
    let readable = draft.content != DraftContent::Unknown;
    let failed = matches!(draft.status, DraftStatus::Failed | DraftStatus::Uncertain);
    DraftReceiptItem {
        id: draft.id.to_string(),
        title: draft.content.label().to_owned(),
        status: match draft.settled_at {
            Some(at) => format!("{} · {}", draft.label(), stamp(at)),
            None => draft.label(),
        },
        audience: draft.content.audience(),
        tone: match draft.status {
            DraftStatus::Sent => "success",
            DraftStatus::Failed => "danger",
            DraftStatus::Uncertain => "warning",
            _ => "muted",
        }
        .into(),
        sent: draft.status == DraftStatus::Sent,
        email: draft.content.is_email(),
        files: draft
            .content
            .attachments()
            .iter()
            .map(|file| file.name.clone())
            .collect(),
        readable,
        subject: draft.content.subject().map(str::to_owned),
        fields: draft
            .content
            .metadata()
            .into_iter()
            .map(|(label, value)| DraftField {
                label: label.into(),
                value,
            })
            .collect(),
        body: draft.content.body().to_owned(),
        approves_always: (readable && always)
            .then(|| format!("You approve {} always.", draft.content.kind_label())),
        detail: match draft.status {
            DraftStatus::Discarded => draft.result_detail.clone(),
            _ if failed => Some(draft.result_detail.clone().unwrap_or_default()),
            _ => None,
        }
        .filter(|detail| !detail.is_empty()),
        advice: match draft.status {
            DraftStatus::Uncertain => {
                Some("Check whether it arrived before asking the bot to retry.".into())
            }
            DraftStatus::Failed => Some("Reply in chat to revise or try again.".into()),
            _ => None,
        },
    }
}

/// A draft card's draft, its request and its saves.
type DraftCardState = (Box<OutgoingDraft>, Signal<Request<CardOp>>, Signal<u32>);

impl Room {
    fn draft(&self, key: AskKey) -> Result<DraftCardState, String> {
        match self.card(key)? {
            (Ask::Draft(draft), CardState::Draft { request, saves }) => Ok((draft, request, saves)),
            _ => Err("This card is not a draft.".into()),
        }
    }

    /// Sends a draft as it is: approves it, or once its turn has ended asks
    /// the bot in the chat to send it. Confirm with the owner first:
    /// `version` is the one the confirmation showed, and a draft changed
    /// since is refused.
    pub fn send_draft(&self, key: AskKey, version: i64) -> Result<(), String> {
        let (draft, request, _) = self.draft(key)?;
        if draft.version != version {
            return Err(
                "The draft changed while you were confirming. Review it and send it again.".into(),
            );
        }
        let op = if draft.can_approve {
            CardOp::Approve(draft.id, draft.edit(), false)
        } else {
            // One ID per version: a repeat or a retry posts it once.
            let reply = Message {
                text: "Send it as it is.".into(),
                files: Vec::new(),
                draft: Some(DraftAttachment {
                    id: draft.id,
                    edit: draft.edit(),
                }),
                answers_notice: None,
                reaction: None,
            };
            let id = format!("send-as-is:{}", draft.version);
            CardOp::SendAsIs(reply, uuid::Uuid::new_v5(&draft.id, id.as_bytes()))
        };
        self.submit_card(request, op, self.bot, || {})
    }

    /// Approves a draft and every later one of its kind, at `version`.
    /// Confirm with the owner first.
    pub fn approve_draft_always(&self, key: AskKey, version: i64) -> Result<(), String> {
        let (draft, request, _) = self.draft(key)?;
        if draft.version != version {
            return Err(
                "The draft changed while you were confirming. Review it and send it again.".into(),
            );
        }
        if draft.kind.is_none() || !draft.can_approve {
            return Err("This draft cannot be approved always.".into());
        }
        let op = CardOp::Approve(draft.id, draft.edit(), true);
        self.submit_card(request, op, self.bot, || {})
    }

    /// Stops approving `draft`'s kind always; later drafts of it ask again.
    pub async fn stop_approving_always(&self, draft: uuid::Uuid) -> Result<(), String> {
        let client = session::current()?.client.clone();
        let saved = client
            .stop_approving_always(self.bot, draft)
            .await
            .map_err(|err| session::redact_keys(err.to_string()))?;
        session::try_update(self.chat, |c| {
            if let Some(conversation) = c.conversation_mut() {
                conversation.update_draft(saved);
            }
        });
        Ok(())
    }

    /// Discards a draft.
    pub fn discard_draft(&self, key: AskKey) -> Result<(), String> {
        let (draft, request, _) = self.draft(key)?;
        self.submit_card(request, CardOp::Discard(draft.id), self.bot, || {})
    }

    /// Saves the owner's edits to a draft at the version shown; the card
    /// then shows the new version. Nothing is sent when nothing changed.
    pub fn edit_draft(
        &self,
        key: AskKey,
        version: i64,
        subject: Option<String>,
        body: String,
    ) -> Result<bool, String> {
        let (draft, request, saves) = self.draft(key)?;
        // Edits apply to the version the editor opened on; one changed
        // since (another device edited it) is not overwritten with older
        // text.
        if draft.version != version {
            return Err(
                "The draft changed while you were editing. Cancel to see it, then edit it again."
                    .into(),
            );
        }
        let original = draft.edit();
        let edit = DraftEdit {
            subject: original.subject.as_ref().and(subject),
            body,
            ..original.clone()
        };
        if edit == original {
            return Ok(false);
        }
        self.submit_card(request, CardOp::Edit(draft.id, edit), self.bot, move || {
            // Ready for the next action at once.
            request.try_set(Request::Idle);
            session::try_update(saves, |n| *n += 1);
        })?;
        Ok(true)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn draft(status: &str, can_approve: bool, detail: Option<&str>) -> OutgoingDraft {
        serde_json::from_value(json!({
            "id": uuid::Uuid::nil(), "lineage_id": uuid::Uuid::nil(), "revision": 1,
            "content": {"channel":"message", "platform":"whatsapp",
                "account":"+1 555", "destination":"Family", "body":"Home at six"},
            "kind": {"platform":"whatsapp", "account":"+1 555", "destination":"family"},
            "version": 1, "status": status, "can_approve": can_approve,
            "result_detail": detail,
            "updated_at":"2026-11-14T11:00:00Z", "settled_at":"2026-11-14T11:00:00Z"
        }))
        .unwrap()
    }

    fn stamp(_: chrono::DateTime<chrono::Utc>) -> String {
        "14 Nov, 11:00".into()
    }

    #[test]
    fn approve_always_says_what_it_also_approves_only_while_the_turn_waits() {
        let open = card(&draft("pending", true, None));
        assert_eq!(open.approve_label, "Approve & send");
        assert!(open.can_approve_always);
        assert_eq!(
            open.always_note.as_deref(),
            Some(
                "Approve always also approves later WhatsApp messages from +1 555 to Family without asking. They go out from your own account, to this chat only."
            )
        );
        let ended = card(&draft("pending", false, None));
        assert!(!ended.can_approve_always);
        assert_eq!(ended.always_note, None);
    }

    #[test]
    fn a_settled_draft_says_what_became_of_it_and_what_to_do() {
        let sent = receipt(&draft("sent", false, None), true, stamp);
        assert_eq!(sent.title, "WhatsApp");
        assert_eq!(sent.status, "Message sent · 14 Nov, 11:00");
        assert_eq!(sent.tone, "success");
        assert_eq!(
            sent.approves_always.as_deref(),
            Some("You approve WhatsApp messages from +1 555 to Family always.")
        );
        assert_eq!(sent.advice, None);
        let unsure = receipt(
            &draft("uncertain", false, Some("The send timed out.")),
            false,
            stamp,
        );
        assert_eq!(unsure.tone, "warning");
        assert_eq!(unsure.approves_always, None);
        assert_eq!(unsure.detail.as_deref(), Some("The send timed out."));
        assert_eq!(
            unsure.advice.as_deref(),
            Some("Check whether it arrived before asking the bot to retry.")
        );
        let failed = receipt(&draft("failed", false, None), false, stamp);
        assert_eq!(failed.detail, None);
        assert_eq!(
            failed.advice.as_deref(),
            Some("Reply in chat to revise or try again.")
        );
    }
}
