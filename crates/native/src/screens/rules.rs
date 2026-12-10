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

use super::RequestStatus;
use super::bot;
use crate::ids::parse_id;
use crate::scopes::Lease;

/// What a restore's confirmation says.
pub const RESTORE_NOTE: &str =
    "This saves a new version of the rules. The bot follows it from its next turn.";

pub(super) fn when(at: DateTime<Utc>) -> String {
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

/// Who saved `version`: "You", or the bot's name.
fn author(bot: Uuid, version: &RulesVersion) -> String {
    if version.author == RuleAuthor::Owner {
        "You".to_owned()
    } else {
        bot_name(bot)
    }
}

/// "Undone by you · today 09:12", when the owner undid `version`.
fn undone(version: &RulesVersion) -> Option<String> {
    version
        .undone_at
        .map(|at| format!("Undone by you · {}", when(at)))
}

/// "v4 · You · today 09:12", and "Undone" when the owner undid it.
pub fn byline(bot: Uuid, version: &RulesVersion) -> String {
    let by = author(bot, version);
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
    /// It changed since the owner last looked (the newest change always).
    pub fresh: bool,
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
    /// Who saved it: "You", or the bot's name.
    pub author: String,
    /// When it was saved: "today 09:12", "Dec 1".
    pub date: String,
    /// "Undone by you · today 09:12", when the owner undid it.
    pub undone: Option<String>,
}

/// The Rules screen.
#[derive(Debug, Clone, Default, PartialEq, JsObject)]
pub struct RulesState {
    /// The rules have loaded: until then the screen shows nothing.
    pub loaded: bool,
    /// The rules' version, what `seen` takes.
    pub version: f64,
    /// The rules as the bot keeps them, for Copy Markdown.
    pub markdown: String,
    pub rules: Vec<RuleItem>,
    pub history: Vec<VersionItem>,
}

/// A line of a version's diff.
#[derive(Debug, Clone, Default, PartialEq, JsObject)]
pub struct DiffItem {
    /// The line, marked `+ `, `− ` or two spaces.
    pub text: String,
    pub tone: Tone,
}

/// How a diff line reads.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, PropEnum)]
pub enum Tone {
    Add,
    Remove,
    #[default]
    Same,
}

/// A version's Undo or Restore.
#[derive(Debug, Clone, Default, PartialEq, JsObject)]
pub struct RestoreAction {
    /// Its button ("Undo This Change", "Restore v2", "Clear All Rules").
    pub label: String,
    /// It clears every rule: in red.
    pub destructive: bool,
    /// What `restore` takes: the version it brings back, and the rules'
    /// version it was offered on.
    pub target: f64,
    pub expected: f64,
    /// What the confirmation says.
    pub confirm_note: String,
}

/// One version's screen.
#[derive(Debug, Clone, Default, PartialEq, JsObject)]
pub struct VersionState {
    /// The version is in the history.
    pub found: bool,
    pub title: String,
    pub byline: String,
    /// "Undone by you · today 09:12", when the owner undid it.
    pub undone: Option<String>,
    /// What the owner said, quoted.
    pub words: Option<String>,
    pub diff: Vec<DiffItem>,
    /// Undo or Restore; none when there is nothing to go back to.
    pub restore: Option<RestoreAction>,
    /// The restore.
    pub request: RequestStatus,
}

fn rules_state(bot: Uuid, file: Option<&RulesFile>) -> RulesState {
    let Some(file) = file else {
        return RulesState::default();
    };
    RulesState {
        loaded: true,
        version: file.version as f64,
        markdown: file.markdown.clone(),
        rules: file
            .sections
            .iter()
            .map(|s| RuleItem {
                title: s.title.clone(),
                body: s.body.clone(),
                fresh: crate::layout::rule_fresh(bot, file, &s.title),
            })
            .collect(),
        history: file
            .history
            .iter()
            .map(|v| VersionItem {
                version: v.version as f64,
                title: v.title(),
                byline: byline(bot, v),
                author: author(bot, v),
                date: when(v.created_at),
                undone: undone(v),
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
    let words = version.owner_words.trim();
    VersionState {
        found: true,
        title: version.title(),
        byline: byline(bot, version),
        undone: undone(version),
        words: (!words.is_empty()).then(|| format!("“{words}”")),
        diff: version
            .diff
            .iter()
            .map(|line| {
                let (mark, tone) = match line.op {
                    DiffOp::Add => ("+ ", Tone::Add),
                    DiffOp::Remove => ("− ", Tone::Remove),
                    _ => ("  ", Tone::Same),
                };
                DiffItem {
                    text: format!("{mark}{}", line.text),
                    tone,
                }
            })
            .collect(),
        restore: target(file, number).map(|(target, label)| RestoreAction {
            label,
            destructive: target == 0,
            target: target as f64,
            expected: file.version as f64,
            confirm_note: RESTORE_NOTE.to_owned(),
        }),
        request: RequestStatus::default(),
    }
}

/// A bot's rules and their history, read from its details by the page's
/// lease (`Details.open`): a rule the bot changes updates them too.
#[module]
pub struct BotRules;

#[module]
impl BotRules {
    /// The Rules screen, from the details' read: a rule the bot changes
    /// updates it too.
    pub fn rules(lease: Lease, _cx: &mut ModuleCx) -> Result<Memo<RulesState>, String> {
        let page = bot::leased(lease)?;
        let bot = page.bot;
        let rules = page.rules;
        Ok(page
            .page()
            .run(move || computed(move || rules.with(|file| rules_state(bot, file)))))
    }

    /// The owner looked at `bot`'s rules at `version`: rules changed up
    /// to it are no longer marked.
    pub fn seen(bot: String, version: f64, _cx: &mut ModuleCx) -> Result<(), String> {
        crate::layout::mark_rules_seen(crate::ids::parse_id(&bot, "bot")?, version as i64);
        Ok(())
    }

    /// Version `version` of the rules, with Undo or Restore.
    pub fn version(
        lease: Lease,
        version: f64,
        _cx: &mut ModuleCx,
    ) -> Result<Memo<VersionState>, String> {
        let number = version as i64;
        let page = bot::leased(lease)?;
        let bot = page.bot;
        let rules = page.rules;
        let request = page.restore(number);
        Ok(page.page().run(move || {
            computed(move || {
                let mut state = rules.with(|file| version_state(bot, number, file));
                state.request = request.with(RequestStatus::of);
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
    fn a_version_offers_undo_or_restore_on_the_version_shown() {
        let runtime = nsh_core::element::Runtime::default();
        let _entered = runtime.enter();
        let history: Vec<_> = [1, 2]
            .map(|version| {
                json!({
                    "version": version, "section": "Mail", "change": "added",
                    "owner_words": "", "author": "owner", "restored_from": null,
                    "diff": [], "created_at": "2026-12-01T09:00:00Z",
                })
            })
            .into();
        let file: RulesFile = serde_json::from_value(json!({
            "version": 2, "markdown": "", "sections": [], "history": history,
        }))
        .unwrap();
        let restore = |number| version_state(Uuid::nil(), number, Some(&file)).restore;
        let action = |label: &str, destructive, target| RestoreAction {
            label: label.into(),
            destructive,
            target,
            expected: 2.0,
            confirm_note: RESTORE_NOTE.into(),
        };
        assert_eq!(restore(2), Some(action("Undo This Change", false, 1.0)));
        assert_eq!(restore(1), Some(action("Restore v1", false, 1.0)));
        let gone = version_state(Uuid::nil(), 7, Some(&file));
        assert!(!gone.found && gone.restore.is_none(), "not in the history");
    }

    #[test]
    fn the_history_names_who_saved_each_version_when_and_what_was_undone() {
        let runtime = nsh_core::element::Runtime::default();
        let _entered = runtime.enter();
        let entry = |version: i64, author: &str, undone: Option<&str>| {
            json!({
                "version": version, "section": "Mail", "change": "added",
                "owner_words": "", "author": author, "restored_from": null,
                "diff": [], "created_at": "2026-12-01T12:00:00Z", "undone_at": undone,
            })
        };
        let file: RulesFile = serde_json::from_value(json!({
            "version": 2, "markdown": "", "sections": [],
            "history": [entry(2, "bot", None), entry(1, "owner", Some("2026-12-02T12:00:00Z"))],
        }))
        .unwrap();
        let listed: Vec<_> = rules_state(Uuid::nil(), Some(&file))
            .history
            .into_iter()
            .map(|v| (v.author, v.date, v.undone))
            .collect();
        assert_eq!(
            listed,
            [
                ("The bot".to_owned(), "Dec 1".to_owned(), None),
                (
                    "You".to_owned(),
                    "Dec 1".to_owned(),
                    Some("Undone by you · Dec 2".to_owned())
                ),
            ]
        );
        let shown = version_state(Uuid::nil(), 1, Some(&file));
        assert_eq!(shown.undone.as_deref(), Some("Undone by you · Dec 2"));
        assert_eq!(version_state(Uuid::nil(), 2, Some(&file)).undone, None);
    }

    #[test]
    fn the_newest_version_undoes_and_an_older_one_restores() {
        assert_eq!(target(&file(3), 3), Some((2, "Undo This Change".into())));
        assert_eq!(target(&file(1), 1), Some((0, "Clear All Rules".into())));
        assert_eq!(target(&file(3), 2), Some((2, "Restore v2".into())));
    }
}
