//! Routine runs that completed with no news fold to one line each, and
//! consecutive no-news runs of one routine to a single line, unless the
//! owner opened them.

use std::collections::HashSet;

use else_client::model::Conversation;
use uuid::Uuid;

use super::Row;

/// The no-news runs and groups of runs the owner opened, by turn.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Unfolded {
    /// Groups opened, by their first run when opened.
    groups: HashSet<Uuid>,
    /// Single runs whose messages show.
    runs: HashSet<Uuid>,
}

impl Unfolded {
    /// Whether a group of runs lists its runs. It is keyed by any of its
    /// runs, so it stays open as older runs load or newer ones join it,
    /// and a run opened in it keeps it open.
    fn group_open(&self, runs: &[Uuid]) -> bool {
        runs.iter()
            .any(|turn| self.groups.contains(turn) || self.runs.contains(turn))
    }

    /// Opens the run of `turn`, and the group it is in, to show one of its
    /// messages.
    pub fn open_run(&mut self, turn: Uuid) {
        self.runs.insert(turn);
    }

    /// Opens or folds the line of `runs`: a group of runs, or one run.
    pub fn toggle(&mut self, runs: &[Uuid]) {
        match runs {
            [] => {}
            [run] => {
                if !self.runs.remove(run) {
                    self.runs.insert(*run);
                }
            }
            [first, ..] => {
                if self.group_open(runs) {
                    for run in runs {
                        self.groups.remove(run);
                        self.runs.remove(run);
                    }
                } else {
                    self.groups.insert(*first);
                }
            }
        }
    }
}

/// The turn a row belongs to. A note may be a turn's own status line,
/// keyed by the turn.
pub(crate) fn turn_of(row: &Row, conversation: &Conversation) -> Option<Uuid> {
    match row {
        Row::Note { id, .. } => conversation
            .item(*id)
            .map(|item| item.turn_id)
            .or_else(|| conversation.turn(*id).map(|turn| turn.id)),
        Row::Owner { id, .. }
        | Row::Bot { id, .. }
        | Row::Rule { id, .. }
        | Row::Event(super::Event { id, .. }) => conversation.item(*id).map(|item| item.turn_id),
        Row::Exchange(exchange) => conversation.item(exchange.id).map(|item| item.turn_id),
        Row::Mail { turn, .. } => Some(*turn),
        Row::Gap { .. } | Row::Quiet { .. } => None,
    }
}

/// `rows` with each no-news run folded to a [`Row::Quiet`], and runs of
/// one routine next to each other to one, except what `unfolded` opened.
pub fn quiet(rows: Vec<Row>, conversation: &Conversation, unfolded: &Unfolded) -> Vec<Row> {
    let quiet_turn =
        |row: &Row| turn_of(row, conversation).filter(|&turn| conversation.no_news(turn));
    let routine = |turn: Uuid| {
        conversation
            .turn(turn)
            .and_then(|turn| turn.routine.as_ref())
            .map(|run| run.routine_id)
    };
    let mut folded = Vec::with_capacity(rows.len());
    let mut rows = rows.into_iter().peekable();
    while let Some(row) = rows.next() {
        let Some(first) = quiet_turn(&row) else {
            folded.push(row);
            continue;
        };
        let mut runs: Vec<(Uuid, Vec<Row>)> = vec![(first, vec![row])];
        while let Some(turn) = rows.peek().and_then(quiet_turn)
            && routine(turn) == routine(first)
        {
            let Some(next) = rows.next() else { break };
            match runs.last_mut() {
                Some((last, its)) if *last == turn => its.push(next),
                _ => runs.push((turn, vec![next])),
            }
        }
        let turns: Vec<Uuid> = runs.iter().map(|(turn, _)| *turn).collect();
        if turns.len() > 1 {
            let open = unfolded.group_open(&turns);
            folded.push(Row::Quiet { runs: turns, open });
            if !open {
                continue;
            }
        }
        for (turn, its) in runs {
            let open = unfolded.runs.contains(&turn);
            folded.push(Row::Quiet {
                runs: vec![turn],
                open,
            });
            if open {
                folded.extend(its);
            }
        }
    }
    folded
}

#[cfg(test)]
mod tests {
    use super::*;
    use else_wire::conversation::Snapshot;
    use serde_json::json;

    const ROUTINE: &str = "00000000-0000-0000-0000-0000000000f0";

    fn id(n: u8) -> Uuid {
        format!("00000000-0000-0000-0000-0000000000{n:02x}")
            .parse()
            .unwrap()
    }

    /// The owner's message and the bot's reply in turn 1, then the bot's
    /// replies in turns 2 to 2 + `quiet` runs of the routine with no news,
    /// then a reply in a turn of news.
    fn conversation(quiet: u8) -> Conversation {
        let mut items = vec![
            json!({ "id": id(0xa1), "seq": 1, "turn_id": id(1), "request_id": null,
                    "kind": "user", "text": "hi", "provider_id": "codex" }),
            json!({ "id": id(0xa2), "seq": 2, "turn_id": id(1), "request_id": null,
                    "kind": "assistant", "text": "hello", "provider_id": "codex" }),
        ];
        let turn = |n: u8, no_news: Option<bool>| {
            let mut turn = json!({
                "id": id(n), "request_id": id(0x30 + n), "turn_no": n, "provider_id": "codex",
                "status": "completed", "error": null, "effect_uncertain": false,
            });
            if let Some(no_news) = no_news {
                turn["routine"] = json!({
                    "routine_id": ROUTINE, "name": "Inbox check",
                    "due_at": "2026-12-01T09:00:00Z", "quiet": true, "no_news": no_news,
                });
            }
            turn
        };
        let mut turns = vec![turn(1, None)];
        for n in 0..=quiet {
            let t = 2 + n;
            let news = n == quiet;
            items.push(
                json!({ "id": id(0xb0 + t), "seq": 3 + i64::from(n), "turn_id": id(t),
                "request_id": null, "kind": "assistant",
                "text": if news { "Two new emails" } else { "Nothing new" },
                "provider_id": "codex" }),
            );
            turns.push(turn(t, Some(!news)));
        }
        let snapshot: Snapshot = serde_json::from_value(json!({
            "selected_provider_id": null,
            "event_cursor": "srv:bot:9",
            "items": items,
            "turns": turns,
            "activity": { "phase": "idle", "active_turn_id": null, "queued_count": 0 },
            "older_before_seq": null,
        }))
        .unwrap();
        Conversation::from_snapshot(snapshot).unwrap()
    }

    fn keys(conversation: &Conversation, unfolded: &Unfolded) -> Vec<String> {
        quiet(super::super::rows(conversation), conversation, unfolded)
            .into_iter()
            .map(|row| match row {
                Row::Quiet { runs, open } => format!(
                    "quiet {} {}",
                    runs.iter()
                        .map(|run| run.as_u128().to_string())
                        .collect::<Vec<_>>()
                        .join(","),
                    if open { "open" } else { "folded" }
                ),
                row => row.key(),
            })
            .collect()
    }

    #[test]
    fn one_run_with_no_news_folds_to_its_line_and_opens() {
        let conversation = conversation(1);
        let mut unfolded = Unfolded::default();
        assert_eq!(
            keys(&conversation, &unfolded),
            [
                "00000000-0000-0000-0000-0000000000a1",
                "00000000-0000-0000-0000-0000000000a2",
                "quiet 2 folded",
                "00000000-0000-0000-0000-0000000000b3",
            ]
        );
        unfolded.toggle(&[id(2)]);
        assert_eq!(
            keys(&conversation, &unfolded)[2..],
            [
                "quiet 2 open",
                "00000000-0000-0000-0000-0000000000b2",
                "00000000-0000-0000-0000-0000000000b3",
            ]
        );
        unfolded.toggle(&[id(2)]);
        assert_eq!(keys(&conversation, &unfolded)[2], "quiet 2 folded");
    }

    #[test]
    fn runs_of_one_routine_fold_together_and_folding_the_group_folds_its_runs() {
        let conversation = conversation(2);
        let mut unfolded = Unfolded::default();
        assert_eq!(
            keys(&conversation, &unfolded)[2..],
            ["quiet 2,3 folded", "00000000-0000-0000-0000-0000000000b4"]
        );
        unfolded.toggle(&[id(2), id(3)]);
        unfolded.toggle(&[id(3)]);
        assert_eq!(
            keys(&conversation, &unfolded)[2..],
            [
                "quiet 2,3 open",
                "quiet 2 folded",
                "quiet 3 open",
                "00000000-0000-0000-0000-0000000000b3",
                "00000000-0000-0000-0000-0000000000b4",
            ]
        );
        unfolded.toggle(&[id(2), id(3)]);
        assert_eq!(unfolded, Unfolded::default());
    }

    #[test]
    fn a_conversation_without_quiet_runs_is_unchanged() {
        let conversation = conversation(0);
        let rows = super::super::rows(&conversation);
        assert_eq!(
            quiet(rows.clone(), &conversation, &Unfolded::default()),
            rows
        );
    }
}
