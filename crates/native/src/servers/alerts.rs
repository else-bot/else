//! Which system notifications one server's bot list calls for, as the GPUI
//! desktop app decides them: one per new reply the owner has not read and
//! is not looking at, once its bot handed the turn back, and one when a bot
//! starts needing the owner. Each is tagged by its server and bot, so a
//! newer one replaces the older, and it is taken down once the owner read
//! the reply or settled the ask. The first list seen is the baseline:
//! nothing in it is announced.

use std::collections::HashMap;

use else_wire::bots::{Bot, Phase, ReplyPosition, SidebarStatus};
use uuid::Uuid;

/// A notification to show.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Alert {
    pub bot: Uuid,
    pub title: String,
    pub body: String,
}

/// What a server's notifications need now.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Changes {
    pub show: Vec<Alert>,
    /// Bots whose notification goes: read, settled, deleted or gone.
    pub close: Vec<Uuid>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum AskKey {
    Notice(Uuid),
    Legacy(String),
}

fn open_ask(bot: &Bot) -> Option<AskKey> {
    match &bot.sidebar_status {
        Some(SidebarStatus::NeedsYou {
            notice_id: Some(id),
            ..
        }) => Some(AskKey::Notice(*id)),
        Some(SidebarStatus::NeedsYou { since, preview, .. }) => {
            Some(AskKey::Legacy(format!("{since:?} {preview}")))
        }
        _ => None,
    }
}

/// The bot has nothing left to run, or its turn is parked on its waits or
/// the owner. Replies before then are progress updates and stay silent.
fn handed_back(bot: &Bot) -> bool {
    bot.activity
        .as_ref()
        .is_none_or(|a| a.phase == Phase::Idle || a.waiting_on.is_some())
        || matches!(
            bot.sidebar_status,
            Some(
                SidebarStatus::WaitingForAnswer { .. }
                    | SidebarStatus::NeedsApproval { .. }
                    | SidebarStatus::NeedsCredentials { .. }
            )
        )
}

fn unread(bot: &Bot) -> bool {
    crate::bots::BotRow::of(bot).unread
}

/// One bot's notification, as the announcer last left it.
#[derive(Debug, Clone, Default, PartialEq)]
struct Seen {
    /// The newest reply seen.
    head: Option<ReplyPosition>,
    /// A newer reply waits for its bot to hand the turn back.
    due: bool,
    /// The ask last seen open.
    ask: Option<AskKey>,
    /// What shows: none, the reply at a position, or an ask.
    shown: Shown,
}

#[derive(Debug, Clone, Default, PartialEq)]
enum Shown {
    #[default]
    Nothing,
    Reply(ReplyPosition),
    Ask,
}

/// The notifications of one server.
#[derive(Debug, Default)]
pub struct Announcer {
    bots: HashMap<Uuid, Seen>,
    baseline: bool,
}

impl Announcer {
    /// Takes a new bot list. `viewing` says whether the owner is looking at
    /// a bot's conversation right now.
    pub fn observe(&mut self, bots: &[Bot], viewing: impl Fn(Uuid) -> bool) -> Changes {
        let first = !self.baseline;
        self.baseline = true;
        let mut changes = Changes::default();
        for bot in bots.iter().filter(|bot| bot.is_active()) {
            let seen = self.bots.entry(bot.id).or_default();
            let ask = open_ask(bot);
            let new_ask = ask.is_some() && ask != seen.ask;
            seen.ask = ask;
            if new_ask
                && !first
                && !viewing(bot.id)
                && let Some(SidebarStatus::NeedsYou { preview, .. }) = &bot.sidebar_status
            {
                seen.shown = Shown::Ask;
                changes.show.push(Alert {
                    bot: bot.id,
                    title: format!("{} needs you", bot.name),
                    body: preview.clone(),
                });
                continue;
            }
            let Some(latest) = bot.read_state.as_ref().and_then(|s| s.latest.as_ref()) else {
                continue;
            };
            let before = seen.head.replace(latest.position);
            if !first && before.is_none_or(|at| latest.position > at) {
                seen.due = true;
            }
            if !seen.due || !handed_back(bot) {
                continue;
            }
            seen.due = false;
            // The reply shares the ask's notification, so its prose would
            // replace what the owner has to act on.
            if seen.shown == Shown::Ask || !unread(bot) || viewing(bot.id) {
                continue;
            }
            seen.shown = Shown::Reply(latest.position);
            changes.show.push(Alert {
                bot: bot.id,
                title: bot.name.clone(),
                body: latest.plain_preview(),
            });
        }
        changes.close = self.settle(bots);
        changes.show.sort_by_key(|alert| alert.bot);
        changes
    }

    /// The bots whose notification shows, to take down when the server is
    /// removed: pressing one would name a server no longer saved.
    pub fn dismiss(self) -> Vec<Uuid> {
        let mut shown: Vec<Uuid> = self
            .bots
            .into_iter()
            .filter(|(_, seen)| seen.shown != Shown::Nothing)
            .map(|(id, _)| id)
            .collect();
        shown.sort();
        shown
    }

    /// Notifications to take down: their reply was read, their ask settled,
    /// or their bot is gone.
    fn settle(&mut self, bots: &[Bot]) -> Vec<Uuid> {
        let live: HashMap<_, _> = bots
            .iter()
            .filter(|bot| bot.is_active())
            .map(|bot| (bot.id, bot))
            .collect();
        let mut gone = Vec::new();
        self.bots.retain(|id, seen| {
            let bot = live.get(id);
            let still = match seen.shown {
                Shown::Nothing => true,
                Shown::Reply(_) => bot.is_some_and(|bot| unread(bot)),
                Shown::Ask => bot.is_some_and(|bot| open_ask(bot).is_some()),
            };
            if !still {
                seen.shown = Shown::Nothing;
                gone.push(*id);
            }
            bot.is_some()
        });
        gone.sort();
        gone
    }
}

/// A notification's tag: its server and its bot.
pub fn tag(server: Uuid, bot: Uuid) -> String {
    format!("else-bot:{server}:{bot}")
}

/// The server and bot a tag names.
pub fn parse_tag(tag: &str) -> Option<(Uuid, Uuid)> {
    let rest = tag.strip_prefix("else-bot:")?;
    let (server, bot) = rest.split_once(':')?;
    Some((server.parse().ok()?, bot.parse().ok()?))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    const WRITER: Uuid = Uuid::from_u128(1);

    fn bot(seq: i64, unread: bool, phase: &str, status: serde_json::Value) -> Bot {
        serde_json::from_value(json!({
            "id": WRITER,
            "name": "Writer",
            "activity": {"phase": phase, "active_turn_id": null, "queued_count": 0},
            "sidebar_status": status,
            "read_state": {
                "latest": {
                    "turn_id": Uuid::nil(),
                    "item_id": Uuid::nil(),
                    "position": {"item_seq": seq, "text_bytes": 5},
                    "preview": format!("reply {seq}"),
                },
                "read_through": {"item_seq": if unread { 0 } else { seq }, "text_bytes": 5},
                "marked_unread": false,
                "unread": unread,
            },
        }))
        .unwrap()
    }

    fn nobody(_: Uuid) -> bool {
        false
    }

    #[test]
    fn a_new_reply_shows_once_its_bot_is_idle_and_goes_once_read() {
        let mut announcer = Announcer::default();
        // The baseline: an unread reply from before launch is not announced.
        let first = announcer.observe(&[bot(1, true, "idle", json!(null))], nobody);
        assert_eq!(first, Changes::default());
        // A newer reply while the bot still works waits.
        let working = announcer.observe(&[bot(2, true, "running", json!(null))], nobody);
        assert_eq!(working.show, []);
        let idle = announcer.observe(&[bot(2, true, "idle", json!(null))], nobody);
        assert_eq!(
            idle.show,
            [Alert {
                bot: WRITER,
                title: "Writer".into(),
                body: "reply 2".into()
            }]
        );
        // The same list again announces nothing more.
        assert_eq!(
            announcer.observe(&[bot(2, true, "idle", json!(null))], nobody),
            Changes::default()
        );
        let read = announcer.observe(&[bot(2, false, "idle", json!(null))], nobody);
        assert_eq!(read.close, [WRITER]);
    }

    /// `bot` with its running turn parked on one job wait.
    fn parked(mut bot: Bot) -> Bot {
        bot.activity.as_mut().unwrap().waiting_on = Some(else_wire::bots::WaitingOn {
            since: chrono::DateTime::from_timestamp(5, 0).unwrap(),
            bots: Vec::new(),
            jobs: 1,
        });
        bot
    }

    #[test]
    fn each_reply_before_the_turn_parks_on_its_waits_shows() {
        let mut announcer = Announcer::default();
        announcer.observe(&[bot(1, false, "running", json!(null))], nobody);
        let first = announcer.observe(&[parked(bot(2, true, "running", json!(null)))], nobody);
        assert_eq!(first.show.len(), 1, "the parked turn's reply shows");
        // Woken, the turn's next replies are progress again.
        let woken = announcer.observe(&[bot(3, true, "running", json!(null))], nobody);
        assert_eq!(woken.show, []);
        let again = announcer.observe(&[parked(bot(3, true, "running", json!(null)))], nobody);
        assert_eq!(again.show.len(), 1, "the reply before it parks again shows");
    }

    #[test]
    fn a_reply_the_owner_is_looking_at_or_has_read_shows_nothing() {
        let mut announcer = Announcer::default();
        announcer.observe(&[bot(1, false, "idle", json!(null))], nobody);
        let viewing = announcer.observe(&[bot(2, true, "idle", json!(null))], |id| id == WRITER);
        assert_eq!(viewing.show, []);
        let read = announcer.observe(&[bot(3, false, "idle", json!(null))], nobody);
        assert_eq!(read.show, []);
    }

    #[test]
    fn an_ask_shows_in_place_of_the_reply_and_goes_once_settled() {
        let mut announcer = Announcer::default();
        announcer.observe(&[bot(1, false, "idle", json!(null))], nobody);
        let ask =
            json!({"kind": "needs_you", "preview": "Pick a date", "notice_id": Uuid::from_u128(9)});
        let asked = announcer.observe(&[bot(2, true, "idle", ask.clone())], nobody);
        assert_eq!(
            asked.show,
            [Alert {
                bot: WRITER,
                title: "Writer needs you".into(),
                body: "Pick a date".into()
            }]
        );
        let settled = announcer.observe(&[bot(2, true, "idle", json!(null))], nobody);
        assert_eq!((settled.show.len(), settled.close), (0, vec![WRITER]));
    }

    #[test]
    fn a_deleted_bots_notification_goes() {
        let mut announcer = Announcer::default();
        announcer.observe(&[bot(1, false, "idle", json!(null))], nobody);
        announcer.observe(&[bot(2, true, "idle", json!(null))], nobody);
        assert_eq!(announcer.observe(&[], nobody).close, [WRITER]);
    }

    #[test]
    fn dismissing_a_removed_servers_announcer_takes_down_what_shows() {
        let reader = Uuid::from_u128(3);
        let mut quiet = bot(1, false, "idle", json!(null));
        quiet.id = reader;
        let mut announcer = Announcer::default();
        announcer.observe(&[bot(1, false, "idle", json!(null)), quiet.clone()], nobody);
        let mut again = quiet.clone();
        again.read_state = bot(2, false, "idle", json!(null)).read_state;
        announcer.observe(&[bot(2, true, "idle", json!(null)), again], nobody);
        assert_eq!(announcer.dismiss(), [WRITER]);
        // Rejected: nothing shows, nothing to take down.
        let mut settled = Announcer::default();
        settled.observe(&[bot(1, true, "idle", json!(null))], nobody);
        assert_eq!(settled.dismiss(), Vec::<Uuid>::new());
    }

    #[test]
    fn tags_name_the_server_and_the_bot() {
        let server = Uuid::from_u128(2);
        let tag = tag(server, WRITER);
        assert_eq!(
            tag,
            "else-bot:00000000-0000-0000-0000-000000000002:00000000-0000-0000-0000-000000000001"
        );
        assert_eq!(parse_tag(&tag), Some((server, WRITER)));
        assert_eq!(parse_tag("else-bot:nope"), None);
    }
}
