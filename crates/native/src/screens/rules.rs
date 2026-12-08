//! A bot's rules and their history, as the desktop's rules dialog has
//! them: who changed what and when, and which version Undo or Restore
//! brings back. Restoring saves a new version; the server refuses it when
//! the rules moved on meanwhile, so the owner restores what they looked at.

use chrono::{DateTime, Local, Utc};
use else_wire::rules::{RuleAuthor, RulesFile, RulesVersion};
use uuid::Uuid;

use crate::session;

/// What a restore's confirmation says.
pub const RESTORE_NOTE: &str =
    "This saves a new version of the rules. The bot follows it from its next turn.";
pub const RULES_NOTE: &str = "Ask the bot in the chat to add, change or remove a rule.";
pub const HISTORY_NOTE: &str = "Open a version to see what changed, and to undo or restore it.";
pub const NO_RULES: &str = "No rules right now.";

fn when(at: DateTime<Utc>) -> String {
    let local = at.with_timezone(&Local);
    if local.date_naive() == Local::now().date_naive() {
        local.format("today %H:%M").to_string()
    } else {
        local.format("%b %-d").to_string()
    }
}

fn bot_name(bot: Uuid) -> String {
    session::bots().with_untracked(|b| {
        b.list
            .iter()
            .find(|it| it.id == bot)
            .map_or_else(|| "The bot".to_owned(), |it| it.name.clone())
    })
}

/// "v4 · You · today 09:12", and "Undone" when the owner undid it.
pub fn byline(bot: Uuid, version: &RulesVersion) -> String {
    let by = if version.author == RuleAuthor::Owner {
        "You".to_owned()
    } else {
        bot_name(bot)
    };
    let mut line = format!("v{} · {by} · {}", version.version, when(version.created_at));
    if let Some(at) = version.undone_at {
        line.push_str(&format!(" · Undone {}", when(at)));
    }
    line
}

/// The version to restore from this one, and its button: Undo on the
/// newest restores the one before it (or clears the rules), Restore on an
/// older one brings it back.
pub fn target(file: &RulesFile, version: i64) -> Option<(i64, String)> {
    if version == file.version {
        let previous = version - 1;
        if previous < 0 {
            return None;
        }
        Some((
            previous,
            if previous == 0 {
                "Clear All Rules".to_owned()
            } else {
                "Undo This Change".to_owned()
            },
        ))
    } else {
        Some((version, format!("Restore v{version}")))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn file(version: i64) -> RulesFile {
        serde_json::from_value(json!({
            "version": version, "markdown": "", "sections": [], "history": [],
        }))
        .unwrap()
    }

    #[test]
    fn the_newest_version_undoes_and_an_older_one_restores() {
        assert_eq!(target(&file(3), 3), Some((2, "Undo This Change".into())));
        assert_eq!(target(&file(1), 1), Some((0, "Clear All Rules".into())));
        assert_eq!(target(&file(3), 2), Some((2, "Restore v2".into())));
    }
}
