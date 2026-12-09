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
}

pub(super) fn show(item: &mut AskItem, draft: &OutgoingDraft) {
    item.kind = "draft".into();
    item.id = draft.id.to_string();
    item.eyebrow = "DRAFT TO REVIEW".into();
    item.title = draft.content.title();
    item.draft = Some(card(draft));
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
            CardOp::Approve(draft.id, draft.edit())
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
