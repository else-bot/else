//! A notice's card: the bot is blocked or needs a decision. It settles by
//! a reply quoting it, or by being marked handled.

use else_client::request::Request;
use else_wire::notices::{OwnerNotice, OwnerNoticeKind};
use nsh_core::prelude::*;
use uuid::Uuid;

use super::{AskItem, CardOp, CardState};
use crate::api::Message;
use crate::conversation::{Ask, AskKey};
use crate::room::Room;
use crate::session;

/// A notice's card.
#[derive(Debug, Clone, Default, PartialEq, JsObject)]
pub struct NoticeCard {
    /// What the bot tried.
    pub tried: Option<String>,
    /// A reply whose answer was lost: shown with Send again.
    pub unconfirmed_reply: Option<String>,
}

pub(super) fn show(item: &mut AskItem, notice: &OwnerNotice, request: Signal<Request<CardOp>>) {
    item.kind = "notice".into();
    item.id = notice.id.to_string();
    item.eyebrow = match notice.kind {
        OwnerNoticeKind::Blocked => "BLOCKED, NEEDS YOU",
        OwnerNoticeKind::Decision => "NEEDS A DECISION",
        OwnerNoticeKind::Other(_) => "NEEDS YOU",
    }
    .into();
    item.title = notice.summary.clone();
    item.notice = Some(NoticeCard {
        tried: notice.tried.clone().filter(|t| !t.trim().is_empty()),
        unconfirmed_reply: request.with(|r| match r.unconfirmed_op() {
            Some(CardOp::Reply(message, _)) => Some(message.text.clone()),
            _ => None,
        }),
    });
}

impl Room {
    fn notice(&self, key: AskKey) -> Result<(Box<OwnerNotice>, Signal<Request<CardOp>>), String> {
        match self.card(key)? {
            (Ask::Notice(notice), CardState::Plain { request }) => Ok((notice, request)),
            _ => Err("This card is not a notice.".into()),
        }
    }

    /// Marks a notice handled.
    pub fn dismiss_notice(&self, key: AskKey) -> Result<(), String> {
        let (notice, request) = self.notice(key)?;
        // The bot that raised it settles it.
        self.submit_card(request, CardOp::Dismiss(notice.id), notice.bot_id, || {})
    }

    /// Replies to a notice with `words`, quoting it, and settles only this
    /// notice where the server can; whether the server took it. A reply
    /// whose answer was lost is sent again as it was, whatever `words`
    /// holds now.
    pub async fn reply_notice(&self, key: AskKey, words: String) -> Result<bool, String> {
        let (notice, request) = self.notice(key)?;
        // The reply goes to the bot that raised it.
        let bot = notice.bot_id;
        if let Some(op @ CardOp::Reply(..)) =
            request.with_untracked(|r| r.unconfirmed_op().cloned())
        {
            return Ok(self
                .submit_card_and_wait(request, op, bot, || {})?
                .await
                .is_some());
        }
        let words = words.trim().to_owned();
        if words.is_empty() {
            return Err("Write an answer first.".into());
        }
        let text = else_client::reply::replying_to("your earlier message", &notice.summary, &words);
        let server = session::current()?;
        // Servers that cannot settle one ask refuse the field; the quote
        // still tells the bot which ask.
        let settles = server
            .client
            .clone()
            .capabilities()
            .await
            .map_err(|err| session::redact_keys(err.to_string()))?
            .answers_notice;
        // From the text, so a double tap while this loads posts once.
        let request_id = Uuid::new_v5(&notice.id, text.as_bytes());
        let message = Message {
            text,
            files: Vec::new(),
            draft: None,
            answers_notice: settles.then_some(notice.id),
            reaction: None,
        };
        let sent =
            self.submit_card_and_wait(request, CardOp::Reply(message, request_id), bot, || {})?;
        // Settled when the server took it; dropped when it did not.
        Ok(sent.await.is_some())
    }
}
