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

use super::details::{DetailsItem, Lines, TriggerActions, item};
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
        .map(|w| {
            item(
                format!("watcher-{}", w.id),
                "watcher",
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

/// The Triggers list's items: mail, then social triggers, then webhooks.
pub fn triggers(extras: &BotExtras) -> Vec<DetailsItem> {
    let trigger =
        |item: DetailsItem, on: bool, sheet: String, delete: &str, note: &str| DetailsItem {
            sheet_title: sheet,
            trigger: Some(TriggerActions {
                on,
                delete_label: delete.to_owned(),
                delete_note: note.to_owned(),
            }),
            ..item
        };
    let mail = extras.mail_triggers.iter().map(|t| {
        trigger(
            item(
                format!("mail-{}", t.account_id),
                "mail",
                t.account_id,
                t.address.clone(),
                mail_lines(t),
            ),
            t.wake,
            format!("New mail at {}", t.address),
            "Delete Trigger",
            DELETE_TRIGGER,
        )
    });
    let social = extras.social_triggers.iter().map(|t| {
        trigger(
            item(
                format!("social-{}", t.id),
                "social",
                t.id,
                t.title().to_owned(),
                social_lines(t),
            ),
            t.enabled,
            t.title().to_owned(),
            "Delete Trigger",
            DELETE_TRIGGER,
        )
    });
    let webhooks = extras.webhooks.iter().map(|w| {
        trigger(
            item(
                format!("webhook-{}", w.id),
                "webhook",
                w.id,
                w.name.clone(),
                webhook_lines(w),
            ),
            w.enabled,
            w.name.clone(),
            "Delete Webhook",
            DELETE_WEBHOOK,
        )
    });
    mail.chain(social).chain(webhooks).collect()
}

/// Turns a trigger (`kind` `"mail"`, `"social"` or `"webhook"`) on or off;
/// why it failed, if it did. Turning mail back on never grants read the
/// owner withdrew, nor brings back a trigger deleted meanwhile.
pub async fn set_trigger(bot: Uuid, kind: &str, id: Uuid, on: bool) -> Result<(), String> {
    let client = session::current()?.client.clone();
    match kind {
        "mail" if on => run(bot, Gone::Failure, client.resume_email_trigger(id, bot)).await,
        "mail" => run(bot, Gone::Failure, client.set_email_wake(id, bot, false)).await,
        "social" => {
            run(bot, Gone::Failure, async {
                client
                    .set_social_trigger_enabled(bot, id, on)
                    .await
                    .map(drop)
            })
            .await
        }
        "webhook" => run(bot, Gone::Failure, client.set_webhook_enabled(bot, id, on)).await,
        other => Err(format!("{other} is not a trigger.")),
    }
}

/// Deletes a trigger or webhook; why it failed, if it did.
pub async fn delete_trigger(bot: Uuid, kind: &str, id: Uuid) -> Result<(), String> {
    let client = session::current()?.client.clone();
    match kind {
        "mail" => run(bot, Gone::Done, client.delete_email_trigger(id, bot)).await,
        "social" => run(bot, Gone::Done, client.delete_social_trigger(bot, id)).await,
        "webhook" => run(bot, Gone::Done, client.delete_webhook(bot, id)).await,
        other => Err(format!("{other} is not a trigger.")),
    }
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
        assert_eq!(
            items[0].trigger,
            Some(TriggerActions {
                on: false,
                delete_label: "Delete Webhook".into(),
                delete_note: DELETE_WEBHOOK.into(),
            })
        );
    }

    #[test]
    fn lines_start_with_a_capital() {
        assert_eq!(capitalized("checked 5 min ago".into()), "Checked 5 min ago");
        assert_eq!(capitalized(String::new()), "");
    }
}
