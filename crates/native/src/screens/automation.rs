//! What wakes or watches a bot, as its details list them, and the owner's
//! controls on them: watchers can be stopped; mail, social and webhook
//! triggers turned off or on and deleted. Each request sets a value or
//! removes the item, so a repeat is harmless; the bot's live update shows
//! the result.

use std::future::Future;

use chrono::{DateTime, Local, NaiveDate, Utc};
use else_wire::conversation::BotExtras;
use else_wire::email::{AccountState, MailTrigger};
use else_wire::routines::{Watcher, WatcherStatus, Webhook};
use else_wire::schedule::{
    last_woke, watcher_deadline, watcher_last_check, watcher_next, webhook_pace,
};
use else_wire::socials::Trigger;
use uuid::Uuid;

use nsh_core::prelude::*;

use super::details::{DetailsItem, ItemKind, ItemSwitch, Lines, TriggerActions, item};
use crate::api::ClientError;
use crate::session;

/// What deleting a mail or social trigger's confirmation says.
pub const DELETE_TRIGGER: &str =
    "It leaves the list and won't wake the bot again. Work already in progress finishes.";

/// What deleting a webhook's confirmation says.
pub const DELETE_WEBHOOK: &str = "Its URL stops working: calls are refused and won't wake the bot again. Work already in progress finishes.";

/// How a change that removes an item treats an item already gone.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Gone {
    /// Stopping or deleting: an item already gone is done.
    Done,
    /// Turning it off or on: an item gone is a failure to report.
    Failure,
}

/// Runs a change, then reads the bot's lists again so the row shows what
/// the server kept even without live updates; why it failed, if it did.
pub async fn run(
    bot: Uuid,
    gone: Gone,
    change: impl Future<Output = Result<(), ClientError>>,
) -> Result<(), String> {
    let result = match change.await {
        Ok(()) => Ok(()),
        Err(err)
            if gone == Gone::Done && matches!(err.code(), Some("not_found" | "not_active")) =>
        {
            Ok(())
        }
        Err(err) => Err(session::redact_keys(err.to_string())),
    };
    session::reload_chat(bot);
    result
}

/// What the bot watches, leaving out what has ended.
pub fn watchers(extras: &BotExtras) -> impl Iterator<Item = &Watcher> {
    extras
        .watchers
        .iter()
        .filter(|w| w.status != WatcherStatus::Ended)
}

/// A watcher's lines: its last check, then until when it watches and its
/// next check.
pub fn watcher_lines(watcher: &Watcher, now: DateTime<Utc>, today: NaiveDate) -> Vec<String> {
    let until = format!(
        "Until {}",
        watcher_deadline(watcher.until.with_timezone(&Local), today)
    );
    let mut lines = vec![capitalized(watcher_last_check(watcher, now))];
    lines.extend(watcher_next(watcher, now).map(|next| format!("{until} · {next}")));
    if lines.len() == 1 {
        lines.push(until);
    }
    lines
}

pub fn capitalized(line: String) -> String {
    let mut chars = line.chars();
    match chars.next() {
        Some(first) => first.to_uppercase().chain(chars).collect(),
        None => line,
    }
}

fn parse(at: &Option<String>) -> Option<DateTime<Utc>> {
    at.as_deref().and_then(|at| at.parse().ok())
}

/// A mail trigger's lines.
pub fn mail_lines(trigger: &MailTrigger) -> Lines {
    let mut lines = vec!["Email · New mail".to_owned()];
    if !trigger.wake {
        lines.push("Off".to_owned());
    }
    lines.extend(parse(&trigger.last_woke_at).map(last_woke));
    Lines {
        lines,
        warning: (trigger.state == AccountState::Paused).then(|| "Inbox paused".to_owned()),
        body: trigger.instructions.clone(),
    }
}

/// A social trigger's lines.
pub fn social_lines(trigger: &Trigger) -> Lines {
    let connection = trigger
        .username
        .as_ref()
        .map(|u| format!("@{u}"))
        .unwrap_or_else(|| trigger.connection_name.clone());
    let mut lines = vec![format!(
        "{} · {connection} · {}",
        trigger.provider.label(),
        trigger.wake.label()
    )];
    if !trigger.enabled {
        lines.push("Off".to_owned());
    }
    lines.extend(parse(&trigger.last_woke_at).map(last_woke));
    Lines {
        lines,
        warning: None,
        body: Some(trigger.instructions.clone()),
    }
}

/// A webhook's lines.
pub fn webhook_lines(hook: &Webhook) -> Lines {
    let mut lines = vec![format!(
        "Webhook · {}",
        webhook_pace(hook.min_interval_minutes)
    )];
    if !hook.enabled {
        lines.push("Off".to_owned());
    }
    lines.extend(hook.last_wake.as_ref().map(|wake| last_woke(wake.woke_at)));
    Lines {
        lines,
        warning: None,
        body: Some(hook.prompt.clone()),
    }
}

/// The Watching list's items.
pub fn watching(extras: &BotExtras, now: DateTime<Utc>, today: NaiveDate) -> Vec<DetailsItem> {
    watchers(extras)
        .map(|w| DetailsItem {
            log: w.last_output.clone().filter(|log| !log.trim().is_empty()),
            ..item(
                format!("watcher-{}", w.id),
                ItemKind::Watcher,
                w.id,
                w.purpose.clone(),
                Lines {
                    lines: watcher_lines(w, now, today),
                    ..Lines::default()
                },
            )
        })
        .collect()
}

/// What wakes a bot, as the details' actions name it.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, PropEnum)]
pub enum TriggerKind {
    /// New mail at a connected account; its id is the account's.
    #[default]
    Mail,
    Social,
    Webhook,
}

impl TriggerKind {
    fn wire_name(self) -> &'static str {
        match self {
            Self::Mail => "mail",
            Self::Social => "social",
            Self::Webhook => "webhook",
        }
    }

    /// Its item in the Triggers list: unique key, title, lines and sheet.
    fn item(self, id: Uuid, title: &str, lines: Lines, sheet: String, on: bool) -> DetailsItem {
        let (delete_label, delete_note) = match self {
            Self::Mail | Self::Social => ("Delete Trigger", DELETE_TRIGGER),
            Self::Webhook => ("Delete Webhook", DELETE_WEBHOOK),
        };
        // The desktop's meta line says a trigger that is off is paused,
        // as the GPUI panel does.
        let meta = lines
            .lines
            .iter()
            .map(|line| {
                if line == "Off" {
                    "Paused".to_owned()
                } else {
                    line.clone()
                }
            })
            .collect();
        DetailsItem {
            sheet_title: sheet,
            meta,
            switch: Some(ItemSwitch {
                on,
                ..ItemSwitch::default()
            }),
            trigger: Some(TriggerActions {
                kind: self,
                on,
                delete_label: delete_label.to_owned(),
                delete_note: delete_note.to_owned(),
            }),
            ..item(
                format!("{}-{id}", self.wire_name()),
                ItemKind::Trigger,
                id,
                title.to_owned(),
                lines,
            )
        }
    }

    /// Turns trigger `id` on or off; why it failed, if it did. Turning mail
    /// back on never grants read the owner withdrew, nor brings back a
    /// trigger deleted meanwhile.
    pub async fn set(self, bot: Uuid, id: Uuid, on: bool) -> Result<(), String> {
        let client = session::current()?.client.clone();
        match self {
            Self::Mail if on => run(bot, Gone::Failure, client.resume_email_trigger(id, bot)).await,
            Self::Mail => run(bot, Gone::Failure, client.set_email_wake(id, bot, false)).await,
            Self::Social => {
                run(bot, Gone::Failure, async {
                    client
                        .set_social_trigger_enabled(bot, id, on)
                        .await
                        .map(drop)
                })
                .await
            }
            Self::Webhook => run(bot, Gone::Failure, client.set_webhook_enabled(bot, id, on)).await,
        }
    }

    /// Deletes trigger `id`; why it failed, if it did.
    pub async fn delete(self, bot: Uuid, id: Uuid) -> Result<(), String> {
        let client = session::current()?.client.clone();
        match self {
            Self::Mail => run(bot, Gone::Done, client.delete_email_trigger(id, bot)).await,
            Self::Social => run(bot, Gone::Done, client.delete_social_trigger(bot, id)).await,
            Self::Webhook => run(bot, Gone::Done, client.delete_webhook(bot, id)).await,
        }
    }
}

/// The Triggers list's items: mail, then social triggers, then webhooks.
pub fn triggers(extras: &BotExtras) -> Vec<DetailsItem> {
    let mail = extras.mail_triggers.iter().map(|t| {
        TriggerKind::Mail.item(
            t.account_id,
            &t.address,
            mail_lines(t),
            format!("New mail at {}", t.address),
            t.wake,
        )
    });
    let social = extras.social_triggers.iter().map(|t| {
        TriggerKind::Social.item(
            t.id,
            t.title(),
            social_lines(t),
            t.title().to_owned(),
            t.enabled,
        )
    });
    let webhooks = extras.webhooks.iter().map(|w| {
        TriggerKind::Webhook.item(w.id, &w.name, webhook_lines(w), w.name.clone(), w.enabled)
    });
    mail.chain(social).chain(webhooks).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_webhook_offers_its_sheet_actions() {
        let extras: BotExtras = serde_json::from_value(serde_json::json!({
            "webhooks": [{
                "id": Uuid::nil(), "name": "Deploys", "prompt": "Check it",
                "enabled": false, "min_interval_minutes": 0, "last_wake": null,
            }],
        }))
        .unwrap();
        let items = triggers(&extras);
        assert_eq!(items[0].sheet_title, "Deploys");
        assert_eq!(items[0].key, format!("webhook-{}", Uuid::nil()));
        assert_eq!(items[0].kind, ItemKind::Trigger);
        assert_eq!(
            items[0].trigger,
            Some(TriggerActions {
                kind: TriggerKind::Webhook,
                on: false,
                delete_label: "Delete Webhook".into(),
                delete_note: DELETE_WEBHOOK.into(),
            })
        );
    }

    #[test]
    fn a_watcher_offers_its_last_output_as_its_log() {
        let watcher = |output: serde_json::Value| -> BotExtras {
            serde_json::from_value(serde_json::json!({
                "watchers": [{
                    "id": Uuid::nil(), "purpose": "PR checks", "until": "2026-12-30T00:00:00Z",
                    "status": "active", "outcome": null, "last_status": null,
                    "last_checked_at": null, "next_check_at": null, "last_output": output,
                    "created_turn_id": null,
                }],
            }))
            .unwrap()
        };
        let log = |output| {
            let now = "2026-12-23T12:00:00Z".parse().unwrap();
            let today = NaiveDate::from_ymd_opt(2026, 12, 23).unwrap();
            watching(&watcher(output), now, today)[0].log.clone()
        };
        assert_eq!(
            log("2 checks pending".into()).as_deref(),
            Some("2 checks pending")
        );
        assert_eq!(log(" \n".into()), None);
        assert_eq!(log(serde_json::Value::Null), None);
    }

    #[test]
    fn lines_start_with_a_capital() {
        assert_eq!(capitalized("checked 5 min ago".into()), "Checked 5 min ago");
        assert_eq!(capitalized(String::new()), "");
    }
}
