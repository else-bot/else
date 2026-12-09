//! What the owner has read. On the desktop a reply counts as read only
//! when its end is on screen while the window has the focus: the
//! transcript carries an end marker after the latest reply, and the page
//! says when that marker is in view ([`Room::seeing`]). The phone keeps a
//! bot read while its chat is open (`super::keep_read`).
//!
//! Reads go to the server one request per bot at a time, from every open
//! chat of that bot. Later reads merge into the next request instead of
//! queueing: positions only move forward.
//!
//! Above the replies that were unread when the chat opened, a "New
//! messages" divider shows; it goes once the owner has looked at the
//! latest reply for a few seconds.

use std::cell::RefCell;
use std::collections::HashMap;
use std::time::Duration;

use else_client::api::{ClientError, ReadCommand};
use else_client::model::Conversation;
use else_wire::bots::ReplyPosition;
use nsh_core::platform::Lifecycle;
use nsh_core::prelude::*;
use uuid::Uuid;

use super::Room;
use crate::session;

/// How long the latest reply stays in view before the divider goes.
const DIVIDER_DELAY: Duration = Duration::from_secs(5);
/// How long a read the server could not take waits before it is sent again.
const RETRY_DELAY: Duration = Duration::from_secs(2);
/// The least time between two reads of one bot, so a reply streaming in
/// does not send one read per word.
const READ_SPACING: Duration = Duration::from_millis(400);

/// How a chat marks its bot read.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Policy {
    /// Read through the newest reply while the chat is open (the phone).
    WhileOpen,
    /// Read through what the owner has seen (the desktop).
    WhenSeen,
}

/// What the owner has seen of a chat read by sight.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Reading {
    /// Read while open: nothing is tracked.
    WhileOpen,
    WhenSeen {
        /// The end marker after the latest reply is in view.
        end_shown: bool,
        /// Where the "New messages" divider sits: after this position,
        /// unread when the chat opened.
        divider: Option<ReplyPosition>,
    },
}

impl Reading {
    pub(crate) fn of(policy: Policy, unread_since: Option<ReplyPosition>) -> Self {
        match policy {
            Policy::WhileOpen => Self::WhileOpen,
            Policy::WhenSeen => Self::WhenSeen {
                end_shown: false,
                divider: unread_since,
            },
        }
    }

    pub(crate) fn divider(self) -> Option<ReplyPosition> {
        match self {
            Self::WhenSeen { divider, .. } => divider,
            Self::WhileOpen => None,
        }
    }

    fn end_shown(self) -> bool {
        matches!(
            self,
            Self::WhenSeen {
                end_shown: true,
                ..
            }
        )
    }
}

/// How a read request ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Outcome {
    Done,
    /// Try again later; nothing is lost.
    Retry,
    /// The server refused it for good.
    Refused,
}

impl Outcome {
    fn of(result: &Result<(), ClientError>) -> Self {
        match result {
            Ok(()) => Self::Done,
            Err(err) if err.outcome_unknown() => Self::Retry,
            Err(ClientError::Api {
                retryable: true, ..
            }) => Self::Retry,
            Err(_) => Self::Refused,
        }
    }
}

/// One bot's reads on their way to the server.
#[derive(Debug, Default, PartialEq, Eq)]
pub(crate) struct ReadSync {
    /// The furthest seen here.
    observed: ReplyPosition,
    /// The furthest the server took from here.
    confirmed: ReplyPosition,
    /// Seen, not sent yet.
    pending: Option<ReplyPosition>,
    /// Sent, not answered yet.
    inflight: Option<ReplyPosition>,
}

impl ReadSync {
    /// The owner saw replies through `position`; the server has them read
    /// through `server`. Returns whether there is something new to send.
    pub(crate) fn saw(&mut self, position: ReplyPosition, server: ReplyPosition) -> bool {
        if position <= self.observed {
            return false;
        }
        self.observed = position;
        if position <= self.confirmed.max(server) {
            return false;
        }
        self.advance(position);
        true
    }

    fn advance(&mut self, position: ReplyPosition) {
        self.pending = Some(self.pending.map_or(position, |p| p.max(position)));
    }

    /// The position to send now, when one waits and none is in flight.
    pub(crate) fn next(&mut self) -> Option<ReplyPosition> {
        if self.inflight.is_some() {
            return None;
        }
        self.inflight = self.pending.take();
        self.inflight
    }

    /// The request in flight ended with `outcome`.
    pub(crate) fn finished(&mut self, outcome: Outcome) {
        let Some(sent) = self.inflight.take() else {
            return;
        };
        match outcome {
            Outcome::Done => self.confirmed = self.confirmed.max(sent),
            Outcome::Retry => self.advance(sent),
            Outcome::Refused => {}
        }
    }
}

thread_local! {
    static READS: RefCell<HashMap<Uuid, ReadSync>> = RefCell::default();
}

/// Forgets the reads of the server left, as a switch of servers does.
pub(crate) fn forget() {
    READS.with(|reads| reads.borrow_mut().clear());
}

/// Where the server has `bot` read through.
fn server_read_through(bot: Uuid) -> ReplyPosition {
    session::bots().with_untracked(|b| {
        b.list
            .iter()
            .find(|it| it.id == bot)
            .and_then(|it| it.read_state.as_ref())
            .map(|read| read.read_through)
            .unwrap_or_default()
    })
}

/// The owner saw `bot`'s replies through `position`.
fn saw(bot: Uuid, position: ReplyPosition) {
    let server = server_read_through(bot);
    let changed = READS.with(|reads| {
        reads
            .borrow_mut()
            .entry(bot)
            .or_default()
            .saw(position, server)
    });
    if changed {
        send(bot);
    }
}

/// Sends `bot`'s waiting read, unless one is in flight.
fn send(bot: Uuid) {
    let Ok(server) = session::current() else {
        return;
    };
    let Some(position) = READS.with(|reads| reads.borrow_mut().get_mut(&bot)?.next()) else {
        return;
    };
    let client = server.client.clone();
    // Under the server's owner: a switch of servers ends it.
    session::spawn_held(async move {
        let result = client.read(bot, ReadCommand::Through { position }).await;
        let outcome = Outcome::of(&result);
        let pause = match outcome {
            Outcome::Retry => Some(RETRY_DELAY),
            Outcome::Done => Some(READ_SPACING),
            Outcome::Refused => None,
        };
        if let Some(pause) = pause {
            timer(pause).await;
        }
        if !session::is_current(&server) {
            return;
        }
        READS.with(|reads| {
            if let Some(sync) = reads.borrow_mut().get_mut(&bot) {
                sync.finished(outcome);
            }
        });
        send(bot);
    });
}

/// The latest reply of `conversation` and how much of it is loaded.
pub(crate) fn latest_position(conversation: &Conversation) -> Option<(Uuid, ReplyPosition)> {
    let item = conversation.latest_reply()?;
    Some((
        item.id,
        ReplyPosition {
            item_seq: item.seq,
            text_bytes: item.text.len() as i64,
        },
    ))
}

/// Where the server has `bot` read through, when it has replies unread.
pub(crate) fn unread_since(bot: Uuid) -> Option<ReplyPosition> {
    session::bots().with_untracked(|b| {
        b.list
            .iter()
            .find(|it| it.id == bot)
            .and_then(|it| it.read_state.as_ref())
            .filter(|read| read.unread && !read.marked_unread)
            .map(|read| read.read_through)
    })
}

impl Room {
    /// Whether the end of the latest reply is in view, as the page reports
    /// it. A chat read while open ignores it.
    pub(crate) fn seeing(&self, shown: bool) {
        self.reading.update(|reading| {
            if let Reading::WhenSeen { end_shown, .. } = reading {
                *end_shown = shown;
            }
        });
    }

    /// Reads by sight: from now on the bot is read through what the owner
    /// has seen, with a divider above what is unread now. A chat kept warm
    /// and shown again gets its divider anew.
    pub(crate) fn read_when_seen(&self) {
        let reading = self.reading.get_untracked();
        if !reading.end_shown() {
            let divider = unread_since(self.bot).or(reading.divider());
            self.reading.set(Reading::WhenSeen {
                end_shown: false,
                divider,
            });
        }
    }
}

/// Marks the bot read through its latest reply while that reply's end is
/// in view and the window has the focus, and takes the divider away once
/// the owner has looked at the latest reply for a while.
pub(crate) fn keep_read_when_seen(room: &Room) {
    let bot = room.bot;
    let chat = room.chat;
    let reading = room.reading;
    let latest = computed(move || chat.with(|c| c.conversation().and_then(latest_position)));
    effect(move || {
        let now = reading.get();
        if !now.end_shown() || lifecycle() != Lifecycle::Active {
            return;
        }
        let Some((_, position)) = latest.get() else {
            return;
        };
        if position.text_bytes > 0 {
            untracked(|| saw(bot, position));
        }
        let Some(since) = now.divider() else {
            return;
        };
        if position <= since {
            return;
        }
        spawn(async move {
            timer(DIVIDER_DELAY).await;
            let still = untracked(|| reading.try_get()).is_some_and(Reading::end_shown)
                && lifecycle() == Lifecycle::Active;
            if still {
                session::try_update(reading, |reading| {
                    if let Reading::WhenSeen { divider, .. } = reading {
                        *divider = None;
                    }
                });
            }
        });
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(item_seq: i64, text_bytes: i64) -> ReplyPosition {
        ReplyPosition {
            item_seq,
            text_bytes,
        }
    }

    #[test]
    fn a_read_goes_once_and_later_ones_merge_into_the_next_request() {
        let mut sync = ReadSync::default();
        assert!(sync.saw(at(4, 10), at(0, 0)));
        assert_eq!(sync.next(), Some(at(4, 10)));
        // While it is in flight, two more reads wait as one.
        assert!(sync.saw(at(4, 20), at(0, 0)));
        assert!(sync.saw(at(6, 5), at(0, 0)));
        assert_eq!(sync.next(), None);
        sync.finished(Outcome::Done);
        assert_eq!(sync.next(), Some(at(6, 5)));
        sync.finished(Outcome::Done);
        assert_eq!(sync.next(), None);
    }

    #[test]
    fn reads_only_move_forward() {
        let mut sync = ReadSync::default();
        assert!(sync.saw(at(6, 5), at(0, 0)));
        assert!(!sync.saw(at(4, 10), at(0, 0)));
        assert!(!sync.saw(at(6, 5), at(0, 0)));
        assert_eq!(sync.next(), Some(at(6, 5)));
    }

    #[test]
    fn what_the_server_has_read_already_is_not_sent() {
        let mut sync = ReadSync::default();
        assert!(!sync.saw(at(4, 10), at(5, 0)));
        assert_eq!(sync.next(), None);
    }

    #[test]
    fn a_read_the_server_could_not_take_is_sent_again_with_newer_ones() {
        let mut sync = ReadSync::default();
        sync.saw(at(4, 10), at(0, 0));
        assert_eq!(sync.next(), Some(at(4, 10)));
        sync.finished(Outcome::Retry);
        assert_eq!(sync.next(), Some(at(4, 10)));
        sync.saw(at(5, 1), at(0, 0));
        sync.finished(Outcome::Retry);
        assert_eq!(sync.next(), Some(at(5, 1)));
    }

    #[test]
    fn a_refused_read_is_dropped_and_a_newer_one_still_goes() {
        let mut sync = ReadSync::default();
        sync.saw(at(4, 10), at(0, 0));
        sync.next();
        sync.finished(Outcome::Refused);
        assert_eq!(sync.next(), None);
        assert!(sync.saw(at(4, 11), at(0, 0)));
        assert_eq!(sync.next(), Some(at(4, 11)));
    }

    #[test]
    fn an_answer_with_nothing_in_flight_changes_nothing() {
        let mut sync = ReadSync::default();
        sync.finished(Outcome::Done);
        assert_eq!(sync, ReadSync::default());
    }

    #[test]
    fn unknown_and_retryable_failures_retry_and_others_are_refused() {
        let api = |status: u16, retryable: bool| ClientError::Api {
            status,
            code: "x".into(),
            message: "x".into(),
            retryable,
        };
        assert_eq!(Outcome::of(&Ok(())), Outcome::Done);
        assert_eq!(Outcome::of(&Err(api(503, false))), Outcome::Retry);
        assert_eq!(Outcome::of(&Err(api(429, true))), Outcome::Retry);
        assert_eq!(Outcome::of(&Err(api(404, false))), Outcome::Refused);
        assert_eq!(
            Outcome::of(&Err(ClientError::Unauthorized)),
            Outcome::Refused
        );
    }

    #[test]
    fn only_a_chat_read_by_sight_keeps_a_divider() {
        assert_eq!(
            Reading::of(Policy::WhenSeen, Some(at(3, 0))).divider(),
            Some(at(3, 0))
        );
        assert_eq!(
            Reading::of(Policy::WhileOpen, Some(at(3, 0))).divider(),
            None
        );
    }
}
