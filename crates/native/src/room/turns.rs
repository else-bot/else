//! What the owner does to a chat's turns and messages: stops a turn,
//! retries a failed one, reacts to a reply, loads older messages, and
//! fetches a message's file.

use std::cell::RefCell;
use std::collections::HashMap;

use else_client::request::Request;
use else_wire::items::{Reaction, ReactionKind};
use nsh_core::prelude::*;
use uuid::Uuid;

use super::Room;
use crate::api::Message;
use crate::conversation::{self, Row};
use crate::session;

thread_local! {
    /// Reactions whose answer is not in yet, by bot, message and thumbs up:
    /// a repeat goes under the same request ID, so the server keeps one,
    /// even after the chat closed and opened again. A switch of servers
    /// forgets them.
    static REACTIONS: RefCell<HashMap<(Uuid, Uuid, bool), Uuid>> = RefCell::default();
}

/// Forgets the reactions whose answer is not in yet, as a switch of
/// servers does.
pub(super) fn forget_reactions() {
    REACTIONS.with(|r| r.borrow_mut().clear());
}

/// A retry of one attempt of a turn.
pub(super) type RetryRequest = Signal<Request<i64>>;

impl Room {
    /// Stops the turn at work. Stop says Stopping from now until that turn
    /// is no longer at work, or the server refused the stop; a second
    /// press meanwhile sends nothing.
    pub async fn stop(&self) -> Result<(), String> {
        let Some((request, turn)) = self.chat.with_untracked(|c| {
            let conversation = c.conversation()?;
            conversation::active_request(conversation)
                .zip(conversation::active_turn_id(conversation))
        }) else {
            return Ok(());
        };
        if self.stopping.get_untracked() == Some(request) {
            return Ok(());
        }
        let server = session::current()?;
        self.stopping.set(Some(request));
        let bot = self.bot;
        session::stops_sent().update(|sent| {
            sent.0.insert(bot, turn);
        });
        let result = server
            .client
            .clone()
            .cancel(self.bot, request)
            .await
            .map(drop)
            .map_err(|err| session::redact_keys(err.to_string()));
        if result.is_err() {
            session::try_update(self.stopping, |stopping| {
                if *stopping == Some(request) {
                    *stopping = None;
                }
            });
            session::stops_sent().update(|sent| {
                if sent.0.get(&bot) == Some(&turn) {
                    sent.0.remove(&bot);
                }
            });
        }
        result
    }

    /// Reacts to a bot's message: a message carrying the reaction, which the
    /// chat shows as the mark on that message.
    pub async fn react(&self, item: Uuid, up: bool) -> Result<(), String> {
        let bot = self.bot;
        let text = self
            .find_row(|row| match row {
                Row::Bot { id, text, .. } if id == item => Some(text),
                _ => None,
            })
            .ok_or("This message is no longer in the chat.")?;
        let kind = if up {
            ReactionKind::ThumbsUp
        } else {
            ReactionKind::ThumbsDown
        };
        let key = (bot, item, up);
        let request_id =
            REACTIONS.with(|r| *r.borrow_mut().entry(key).or_insert_with(Uuid::new_v4));
        let message = Message {
            text: else_client::reply::reaction(kind, "your earlier message", &text),
            files: Vec::new(),
            draft: None,
            answers_notice: None,
            reaction: Some(Reaction {
                item_id: item,
                kind,
            }),
        };
        let server = session::current()?;
        match server
            .client
            .clone()
            .send(bot, message.request(request_id))
            .await
        {
            Ok(sent) => {
                // Only the ID this send used: a newer one recorded meanwhile
                // (after another tap's success cleared this) stays.
                REACTIONS.with(|r| {
                    let mut r = r.borrow_mut();
                    if r.get(&key) == Some(&request_id) {
                        r.remove(&key);
                    }
                });
                session::try_update(self.chat, |c| {
                    if let Some(conversation) = c.conversation_mut() {
                        conversation.insert_item(sent.item);
                        conversation.insert_turn(sent.turn);
                    }
                });
                Ok(())
            }
            Err(err) => Err(format!(
                "{} It may have been sent. Choosing it again can't send it twice.",
                session::redact_keys(err.to_string())
            )),
        }
    }

    /// Runs a failed turn again: `attempt` is the attempt that failed, so a
    /// repeat queues one new attempt. Each attempt has its own request: a turn
    /// that fails again can be retried again.
    pub fn retry(&self, turn: Uuid, attempt: i64) -> Result<(), String> {
        let bot = self.bot;
        let client = session::current()?.client.clone();
        let request = self.retry_request(turn, attempt);
        self.owner.run(|| {
            session::submit(
                request,
                attempt,
                move |attempt| client.retry_turn(bot, turn, attempt),
                |_| {},
            );
        });
        Ok(())
    }

    /// Runs routine `routine` again now, from the banner of its latest
    /// failed run: under the request ID the routine's own page retries it
    /// with, until the server answered, so a repeat never queues a second
    /// run. The bot's update brings the run.
    pub async fn retry_routine(&self, routine: Uuid) -> Result<(), String> {
        use crate::screens::routine;
        let client = session::current()?.client.clone();
        let request_id = routine::retry_id(routine);
        match client.retry_routine(self.bot, routine, request_id).await {
            Ok(_) => {
                routine::retried(routine);
                Ok(())
            }
            // Refused: the next press is a new request. Unknown: it repeats
            // under this ID.
            Err(error) => {
                if !error.outcome_unknown() {
                    routine::retried(routine);
                }
                Err(session::redact_keys(error.to_string()))
            }
        }
    }

    /// Loads the page before the oldest loaded message.
    pub fn load_older(&self) {
        self.owner.run(|| session::load_older(self.bot, self.chat));
    }

    /// Where a file of the chat is kept on the device, fetching it first:
    /// for a thumbnail or the share sheet.
    pub async fn local_file(&self, file: Uuid) -> Result<String, String> {
        let attachment = self
            .find_row(|row| match row {
                Row::Owner { files, .. } | Row::Bot { files, .. } => {
                    files.into_iter().find(|f| f.id == file)
                }
                _ => None,
            })
            .ok_or("This file is no longer in the chat.")?;
        crate::files::fetch(self.bot, &attachment)
            .await
            .map(|path| path.to_string_lossy().into_owned())
    }
}
