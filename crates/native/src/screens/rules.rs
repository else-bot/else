//! A bot's rules and their history, as the desktop's rules dialog has
//! them: who changed what and when, and which version Undo or Restore
//! brings back. Restoring saves a new version; the server refuses it when
//! the rules moved on meanwhile, so the owner restores what they looked at.

use chrono::{DateTime, Local, Utc};
use else_wire::rules::{RuleAuthor, RulesFile, RulesVersion};
use uuid::Uuid;

use crate::session;
use else_client::request::Request;
use else_wire::rules::DiffOp;
use nsh_core::prelude::*;

use super::bot;
use super::problem;
use crate::ids::parse_id;

/// What a restore's confirmation says.
pub const RESTORE_NOTE: &str =
    "This saves a new version of the rules. The bot follows it from its next turn.";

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

/// One rule.
#[derive(Debug, Clone, Default, PartialEq, JsObject)]
pub struct RuleItem {
    pub title: String,
    pub body: String,
}

/// One saved version of the rules, in the history.
#[derive(Debug, Clone, Default, PartialEq, JsObject)]
pub struct VersionItem {
    /// What `version` takes.
    pub version: f64,
    /// What changed ("Added Weekly report").
    pub title: String,
    /// "v4 · You · today 09:12".
    pub byline: String,
}

/// The Rules screen.
#[derive(Debug, Clone, Default, PartialEq, JsObject)]
pub struct RulesState {
    /// The rules have loaded: until then the screen shows nothing.
    pub loaded: bool,
    pub rules: Vec<RuleItem>,
    pub history: Vec<VersionItem>,
}

/// A line of a version's diff.
#[derive(Debug, Clone, Default, PartialEq, JsObject)]
pub struct DiffItem {
    /// The line, marked `+ `, `− ` or two spaces.
    pub text: String,
    /// `"add"`, `"remove"` or `"same"`.
    pub tone: String,
}

/// One version's screen.
#[derive(Debug, Clone, Default, PartialEq, JsObject)]
pub struct VersionState {
    /// The version is in the history.
    pub found: bool,
    pub title: String,
    pub byline: String,
    /// What the owner said, quoted.
    pub words: Option<String>,
    pub diff: Vec<DiffItem>,
    /// Undo or Restore's button ("Undo This Change", "Restore v2").
    pub action: Option<String>,
    /// It clears every rule: in red.
    pub destructive: bool,
    /// What `restore` takes.
    pub target: f64,
    pub expected: f64,
    /// What the confirmation says.
    pub confirm_note: String,
    /// The restore is under way.
    pub busy: bool,
    pub problem: Option<String>,
}

fn rules_state(bot: Uuid, file: Option<&RulesFile>) -> RulesState {
    let Some(file) = file else {
        return RulesState::default();
    };
    RulesState {
        loaded: true,
        rules: file
            .sections
            .iter()
            .map(|s| RuleItem {
                title: s.title.clone(),
                body: s.body.clone(),
            })
            .collect(),
        history: file
            .history
            .iter()
            .map(|v| VersionItem {
                version: v.version as f64,
                title: v.title(),
                byline: byline(bot, v),
            })
            .collect(),
    }
}

fn version_state(bot: Uuid, number: i64, file: Option<&RulesFile>) -> VersionState {
    let Some((file, version)) =
        file.and_then(|f| Some((f, f.history.iter().find(|v| v.version == number)?)))
    else {
        return VersionState::default();
    };
    let action = target(file, number);
    let words = version.owner_words.trim();
    VersionState {
        found: true,
        title: version.title(),
        byline: byline(bot, version),
        words: (!words.is_empty()).then(|| format!("“{words}”")),
        diff: version
            .diff
            .iter()
            .map(|line| {
                let (mark, tone) = match line.op {
                    DiffOp::Add => ("+ ", "add"),
                    DiffOp::Remove => ("− ", "remove"),
                    _ => ("  ", "same"),
                };
                DiffItem {
                    text: format!("{mark}{}", line.text),
                    tone: tone.to_owned(),
                }
            })
            .collect(),
        destructive: action.as_ref().is_some_and(|(target, _)| *target == 0),
        target: action.as_ref().map_or(0.0, |(target, _)| *target as f64),
        action: action.map(|(_, label)| label),
        expected: file.version as f64,
        confirm_note: RESTORE_NOTE.to_owned(),
        busy: false,
        problem: None,
    }
}

/// A bot's rules and their history, read from its details (open them
/// first): a rule the bot changes updates them too.
#[module]
pub struct BotRules;

#[module]
impl BotRules {
    /// The Rules screen, from the details' read: a rule the bot changes
    /// updates it too.
    pub fn rules(bot: String, _cx: &mut ModuleCx) -> Result<Memo<RulesState>, String> {
        let bot = parse_id(&bot, "bot")?;
        let page = bot::get(bot)?;
        let rules = page.rules;
        Ok(page
            .owner()
            .run(move || computed(move || rules.with(|file| rules_state(bot, file)))))
    }

    /// Version `version` of the rules, with Undo or Restore.
    pub fn version(
        bot: String,
        version: f64,
        _cx: &mut ModuleCx,
    ) -> Result<Memo<VersionState>, String> {
        let bot = parse_id(&bot, "bot")?;
        let number = version as i64;
        let page = bot::get(bot)?;
        let rules = page.rules;
        let request = page.restore(number);
        Ok(page.owner().run(move || {
            computed(move || {
                let mut state = rules.with(|file| version_state(bot, number, file));
                request.with(|r| {
                    state.busy = r.busy();
                    state.problem = problem(r);
                });
                state
            })
        }))
    }

    /// Restores version `target` of the rules, once the owner confirmed;
    /// refused when the rules are no longer at `expected`. The history then
    /// shows what the server kept.
    pub fn restore(
        bot: String,
        version: f64,
        target: f64,
        expected: f64,
        _cx: &mut ModuleCx,
    ) -> Result<(), String> {
        let bot = parse_id(&bot, "bot")?;
        let page = bot::get(bot)?;
        let request = page.restore(version as i64);
        let rules = page.rules;
        // The resource goes with the page; a restore can outlive it.
        let owner = page.owner();
        let refetch = move || {
            if owner.is_live() {
                rules.refetch();
            }
        };
        let client = session::current()?.client.clone();
        session::submit(
            request,
            (target as i64, expected as i64),
            move |(target, expected)| async move {
                let result = client.restore_rules(bot, target, expected).await;
                // Whatever the answer, the history shows what the server
                // kept: a refused or lost restore may have saved already.
                refetch();
                result
            },
            move |()| {
                request.try_set(Request::Idle);
                refetch();
            },
        );
        Ok(())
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
