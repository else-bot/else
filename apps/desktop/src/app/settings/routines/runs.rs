//! A routine's recent runs, which `bot.updated` leaves out. Its card reads
//! them each time it opens, and again while open when the routine's last
//! run changes.

use super::super::BotPanel;
use crate::app::computer::DetailsTab;
use else_wire::routines::{LastRun, RecentRun};
use gpui_kit::*;
use std::collections::HashSet;
use uuid::Uuid;

/// The runs on screen and the read that replaces them.
pub(in crate::app::settings) struct RunHistory {
    /// The routine's last run when the latest read began; another one
    /// makes `runs` stale.
    after: Option<LastRun>,
    runs: Vec<RecentRun>,
    read: Read,
}

#[derive(Debug, PartialEq, Eq)]
enum Read {
    Pending(Uuid),
    Done,
    Failed,
}

impl RunHistory {
    fn new(after: Option<LastRun>, attempt: Uuid) -> Self {
        Self {
            after,
            runs: Vec::new(),
            read: Read::Pending(attempt),
        }
    }

    /// Reads again after `after`; the runs on screen stay until the answer.
    fn reload(&mut self, after: Option<LastRun>, attempt: Uuid) {
        self.after = after;
        self.read = Read::Pending(attempt);
    }

    /// Takes the answer to `attempt`, unless a later read replaced it.
    /// A failure keeps the runs on screen.
    fn answer(&mut self, attempt: Uuid, runs: Option<Vec<RecentRun>>) -> bool {
        if self.read != Read::Pending(attempt) {
            return false;
        }
        match runs {
            Some(runs) => {
                self.runs = runs;
                self.read = Read::Done;
            }
            None => self.read = Read::Failed,
        }
        true
    }

    pub(super) fn runs(&self) -> &[RecentRun] {
        &self.runs
    }

    pub(super) fn failed(&self) -> bool {
        self.read == Read::Failed
    }
}

impl BotPanel {
    pub(super) fn routine_card_opened(
        &mut self,
        routine: Uuid,
        open: bool,
        cx: &mut Context<Self>,
    ) {
        if open {
            self.open_routine_cards.insert(routine);
            self.read_routine_runs(routine, cx);
        } else {
            self.open_routine_cards.remove(&routine);
        }
    }

    /// Reads the runs of each open card whose routine's last run changed,
    /// and forgets the runs of routines that are gone. A hidden tab closes
    /// its cards without telling them.
    pub(in crate::app::settings) fn sync_routine_runs(&mut self, cx: &mut Context<Self>) {
        if self.inputs.shown != Some(DetailsTab::Details) {
            self.open_routine_cards.clear();
        }
        let Some(routines) = self.automations().and_then(|a| a.routines.as_deref()) else {
            return;
        };
        let current: HashSet<Uuid> = routines.iter().map(|r| r.id).collect();
        self.routine_runs.retain(|id, _| current.contains(id));
        self.open_routine_cards.retain(|id| current.contains(id));
        for routine in self.open_routine_cards.clone() {
            let after = self.last_run_of(routine);
            if self
                .routine_runs
                .get(&routine)
                .is_none_or(|history| history.after != after)
            {
                self.read_routine_runs(routine, cx);
            }
        }
    }

    fn last_run_of(&self, routine: Uuid) -> Option<LastRun> {
        self.automations()?
            .routines
            .as_deref()?
            .iter()
            .find(|r| r.id == routine)?
            .last_run
            .clone()
    }

    fn read_routine_runs(&mut self, routine: Uuid, cx: &mut Context<Self>) {
        let after = self.last_run_of(routine);
        let attempt = Uuid::new_v4();
        self.routine_runs
            .entry(routine)
            .and_modify(|history| history.reload(after.clone(), attempt))
            .or_insert_with(|| RunHistory::new(after, attempt));
        let (client, bot) = (self.client.clone(), self.bot);
        cx.spawn(async move |this, cx| {
            let runs = client.routine_runs(bot, routine).await.ok();
            let _ = this.update(cx, |panel, cx| {
                if panel
                    .routine_runs
                    .get_mut(&routine)
                    .is_some_and(|history| history.answer(attempt, runs))
                {
                    cx.notify();
                }
            });
        })
        .detach();
    }
}

#[cfg(test)]
mod tests {
    use super::RunHistory;
    use else_wire::routines::{LastRun, RecentRun};
    use serde_json::json;
    use uuid::Uuid;

    fn run(status: &str) -> RecentRun {
        serde_json::from_value(json!({
            "due_at": "2026-12-16T09:00:00Z", "status": status, "skip_reason": null,
            "check": null, "duration_ms": null, "input_tokens": null, "output_tokens": null,
            "tool_calls": null,
        }))
        .unwrap()
    }

    fn last(status: &str) -> Option<LastRun> {
        serde_json::from_value(json!({
            "due_at": "2026-12-16T09:00:00Z", "status": status, "skip_reason": null,
            "turn_id": null, "error": null, "finished_at": null,
        }))
        .unwrap()
    }

    #[test]
    fn a_reload_keeps_the_runs_shown_until_its_answer_and_ignores_an_older_one() {
        let (first, second) = (Uuid::new_v4(), Uuid::new_v4());
        let mut history = RunHistory::new(last("running"), first);
        assert!(history.answer(first, Some(vec![run("running")])));

        history.reload(last("completed"), second);
        assert_eq!(history.runs(), [run("running")]);
        assert!(
            !history.answer(first, Some(Vec::new())),
            "an answer the reload replaced"
        );
        assert!(history.answer(second, Some(vec![run("completed")])));
        assert_eq!(history.runs(), [run("completed")]);
    }

    #[test]
    fn a_failed_read_keeps_the_runs_shown() {
        let (first, second) = (Uuid::new_v4(), Uuid::new_v4());
        let mut history = RunHistory::new(last("completed"), first);
        assert!(history.answer(first, Some(vec![run("completed")])));

        history.reload(last("completed"), second);
        assert!(history.answer(second, None));
        assert!(history.failed());
        assert_eq!(history.runs(), [run("completed")]);
    }
}
