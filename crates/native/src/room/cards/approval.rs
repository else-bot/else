//! An approval card, as the GPUI card draws it: the action a bot wants to
//! take, the exact command or request, and how long the approval lasts.
//! The owner picks one scope from the choices the server offered, so the
//! main button says exactly what they agree to. Once settled, a question
//! folds to a receipt that expands to its context.

use else_client::model::{
    APPROVE, APPROVE_FOREVER, APPROVE_ROUTINE, APPROVE_TASK, APPROVE_TOOL, DENY,
};
use else_client::request::Request;
use else_wire::questions::{
    Question, QuestionAction, QuestionAnswer, QuestionChoice, QuestionKind, QuestionStatus,
    QuestionUse,
};
use nsh_core::prelude::*;

use super::CardOp;
use super::markdown::{CardText, restricted};
use crate::tsx::wire_name;

/// A card's context: its exact characters, and the Markdown that shows them
/// formatted when only the card's light markup is in it.
#[derive(Debug, Clone, Default, PartialEq, JsObject)]
pub struct ContextItem {
    pub text: String,
    /// Shown instead of `text` when set.
    pub markdown: Option<String>,
}

/// One way an approval can last.
#[derive(Debug, Clone, Default, PartialEq, JsObject)]
pub struct ScopeItem {
    /// What `answerQuestion` takes.
    pub id: String,
    /// "Just this once", "Always for this task".
    pub title: String,
    /// What it covers; empty for a choice this build does not know.
    pub detail: String,
}

/// The bot a deletion removes.
#[derive(Debug, Clone, Default, PartialEq, JsObject)]
pub struct DeletionItem {
    pub name: String,
    pub avatar_shape: String,
    pub avatar_color: String,
    /// "model · category", or empty.
    pub detail: String,
}

/// An email attachment an approval would open.
#[derive(Debug, Clone, Default, PartialEq, JsObject)]
pub struct MailFileItem {
    pub name: String,
    /// "PDF · 1.2 MB".
    pub detail: String,
}

/// The attachments of one email an approval would open.
#[derive(Debug, Clone, Default, PartialEq, JsObject)]
pub struct MailFilesItem {
    /// "subject · address · from sender".
    pub origin: String,
    pub files: Vec<MailFileItem>,
}

/// A pending approval's card.
#[derive(Debug, Clone, Default, PartialEq, JsObject)]
pub struct ApprovalCard {
    /// `"triangle-alert"`, `"file-text"` or `"send"`.
    pub icon: String,
    /// What it acts on: "task · target", "integration · tool" or the tool.
    pub source: String,
    /// It is destructive: the card says "Hard to undo".
    pub hard_to_undo: bool,
    pub deletion: Option<DeletionItem>,
    pub mail: Option<MailFilesItem>,
    /// The whole context; none when it is empty or files show instead.
    pub context: Option<ContextItem>,
    /// Its first lines, when it is long enough to fold behind "Show all".
    pub preview: Option<ContextItem>,
    /// The whole context shows ("Show less").
    pub expanded: bool,
    /// The ways it can last; shown only when there are several.
    pub scopes: Vec<ScopeItem>,
    /// The scope chosen.
    pub selected: Option<String>,
    /// The footer's note for the chosen scope.
    pub note: String,
    /// Deny's label, when the server offered Deny.
    pub deny: Option<String>,
    /// The main button: "Approve once", "Always allow", "Delete {name}",
    /// or "Sending…" and "Recorded" once pressed.
    pub approve: Option<String>,
    /// What screen readers say of it, with the scope's title.
    pub approve_label: String,
}

/// A settled question, folded to one line that expands to its context.
#[derive(Debug, Clone, Default, PartialEq, JsObject)]
pub struct ReceiptItem {
    /// It was answered (approved, or a choice taken): a check, else muted.
    pub done: bool,
    pub title: String,
    /// What happened: "Approved once. Ran at 3 Dec, 09:14."
    pub outcome: String,
    /// A choice's divider above it: "Resumed · 14:02".
    pub marker: Option<String>,
    pub context: Option<ContextItem>,
}

/// How long an approval choice lasts, as the scope list shows it.
pub(super) fn scope(choice: &QuestionChoice, question: &Question, bot: &str) -> (String, String) {
    let tool = question.action.as_ref().and_then(QuestionAction::tool);
    match choice.id.as_str() {
        APPROVE => (
            "Just this once".into(),
            "Covers exactly this action.".into(),
        ),
        APPROVE_TASK if tool == Some("computer_resize") => {
            let up_to = question
                .task_scope()
                .map_or_else(|| "this size".to_owned(), |scope| scope.target.clone());
            (
                format!("Always allow {up_to}"),
                format!(
                    "{bot} can raise its computer's memory {up_to} without asking. It still asks before re-running a job."
                ),
            )
        }
        APPROVE_TASK => (
            "Always for this task".into(),
            question.task_scope().map_or_else(
                || format!("Remembers this task and action type for {bot}'s future chats and scheduled routine runs."),
                |scope| {
                    format!(
                        "Remembers {} on {} for {bot}'s future chats and scheduled routine runs.",
                        scope.task, scope.target
                    )
                },
            ),
        ),
        APPROVE_TOOL => (
            question.mcp_tool_scope().map_or_else(
                || match tool {
                    Some(tool) => format!("Always allow {tool}"),
                    None => "Always allow this tool".to_owned(),
                },
                |(integration, tool)| format!("Always allow {integration} · {tool}"),
            ),
            format!(
                "For {} actions with this tool in {bot}'s chats, routine runs and tasks.",
                question.kind.as_str()
            ),
        ),
        APPROVE_ROUTINE if question.kind == QuestionKind::External => (
            "Always for this routine".into(),
            "Allows external computer and host actions for its saved task. Changing the task clears this.".into(),
        ),
        APPROVE_ROUTINE => (
            "Always for this routine".into(),
            "Allows destructive actions for its saved task. Changing the task clears this.".into(),
        ),
        APPROVE_FOREVER => (
            format!("Always for {bot}"),
            format!("{bot} can take destructive actions without asking."),
        ),
        _ => (choice.label.clone(), String::new()),
    }
}

/// The byte `chars` characters into `text`, or its length when shorter.
fn char_end(text: &str, chars: usize) -> usize {
    text.char_indices()
        .nth(chars)
        .map_or(text.len(), |(at, _)| at)
}

/// `end` moved back to the last break between words in `text`, with the
/// space before it trimmed. One word that fills everything up to `end` is
/// cut at `end`.
fn word_end(text: &str, end: usize) -> usize {
    let head = &text[..end];
    if end == text.len() || text[end..].starts_with(char::is_whitespace) {
        return head.trim_end().len();
    }
    match head.rfind(char::is_whitespace) {
        Some(at) if !head[..at].trim().is_empty() => head[..at].trim_end().len(),
        _ => end,
    }
}

/// Whether hiding `hidden` is worth a control to reveal it: more than one
/// line, or at least a quarter of the `chars` budget. A code fence's own
/// marker line draws nothing, so it does not count.
fn hides_enough(hidden: &str, chars: usize) -> bool {
    let lines = hidden
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty() && !line.starts_with("```"))
        .count();
    lines > 1 || hidden.trim().chars().count() >= chars / 4
}

/// The most of a context shown before "Show all".
const PREVIEW_LINES: usize = 6;
const PREVIEW_CHARS: usize = 480;

/// The first lines of a long context, or `None` when it fits whole or the
/// rest is too little to hide. A line cut partway ends between words with an
/// ellipsis; "Show all" marks the hidden lines.
pub(super) fn preview(context: &str) -> Option<String> {
    let lines = context
        .match_indices('\n')
        .nth(PREVIEW_LINES - 1)
        .map_or(context.len(), |(ix, _)| ix);
    let end = char_end(&context[..lines], PREVIEW_CHARS);
    if !hides_enough(&context[end..], PREVIEW_CHARS) {
        return None;
    }
    let words = word_end(context, end);
    let mid_line = !context[words..]
        .trim_start_matches([' ', '\t'])
        .starts_with(['\n', '\r']);
    let close = if mid_line { "…" } else { "" };
    Some(format!("{}{close}", &context[..words]))
}

/// The longest reply a receipt quotes before cutting it short.
const QUOTE_CHARS: usize = 240;

/// A question's context as its card shows it: an approval's formats only
/// with a fenced block, so an unfenced command keeps every character.
pub(super) fn context(question: &Question) -> Option<ContextItem> {
    let text = question.context.clone().filter(|c| !c.trim().is_empty())?;
    let kind = if question.is_approval() {
        CardText::Action
    } else {
        CardText::Prose
    };
    Some(ContextItem {
        markdown: kind.markdown(&text),
        text,
    })
}

/// A pending approval's card. `scope` is the one the owner picked, if any;
/// `request` is the card's answer in flight.
pub(super) fn card(
    question: &Question,
    bot: &str,
    picked: Option<&str>,
    expanded: bool,
    request: &Request<CardOp>,
) -> ApprovalCard {
    let destructive = question.kind == QuestionKind::Destructive;
    let attachments = question.mail_attachments();
    let deletion = question.bot_deletion();
    let mut source = Vec::new();
    if let Some(scope) = question.task_scope() {
        source.extend([scope.task.clone(), scope.target.clone()]);
    } else if let Some((integration, tool)) = question.mcp_tool_scope() {
        source.extend([integration.to_owned(), tool.to_owned()]);
    } else if let Some(tool) = question.action.as_ref().and_then(QuestionAction::tool) {
        source.push(tool.to_owned());
    }
    let whole = context(question).filter(|_| attachments.is_none());
    let preview = whole.as_ref().and_then(|whole| {
        let text = preview(&whole.text)?;
        Some(ContextItem {
            markdown: whole.markdown.as_ref().and_then(|_| restricted(&text)),
            text,
        })
    });
    let mut grants: Vec<_> = question.choices.iter().filter(|c| c.id != DENY).collect();
    grants.sort_by_key(|choice| choice.id != APPROVE);
    let sent = match request.pending() {
        Some(CardOp::Answer(_, answer)) => Some(answer),
        _ => None,
    };
    let selected = sent
        .and_then(QuestionAnswer::single)
        .or(picked)
        .and_then(|chosen| grants.iter().find(|c| c.id == chosen))
        .or(grants.first())
        .copied();
    let sending = |choice: &str| match request {
        Request::Sending {
            op: CardOp::Answer(_, answer),
            ..
        }
        | Request::Resending {
            op: CardOp::Answer(_, answer),
            ..
        } if answer.contains(choice) => Some("Sending…"),
        Request::Accepted(CardOp::Answer(_, answer)) if answer.contains(choice) => Some("Recorded"),
        _ => None,
    };
    let note = match selected.map(|choice| choice.id.as_str()) {
        _ if deletion.is_some() => "Deletes only this bot, once. Sending a new message skips this.",
        _ if attachments.is_some() => {
            "Lets the bot read and search only these files. Sending a new message skips this."
        }
        Some(APPROVE) | None => {
            "Covers exactly this action, once. Sending a new message skips this."
        }
        Some(APPROVE_ROUTINE) => {
            "Covers this routine until its task changes. Replying \"Always allow\" also chooses this."
        }
        Some(APPROVE_FOREVER) => "Covers destructive actions from now on.",
        Some(_) => {
            "Covers this tool or task and effect from now on. Replying \"Always allow\" also chooses this."
        }
    };
    let approve = selected.map(|choice| match (sending(&choice.id), deletion) {
        (Some(state), _) => state.to_owned(),
        (None, Some(deletion)) => format!("Delete {}", deletion.name),
        (None, None) if choice.id == APPROVE => "Approve once".into(),
        (None, None) => "Always allow".into(),
    });
    ApprovalCard {
        icon: if destructive {
            "triangle-alert"
        } else if attachments.is_some() {
            "file-text"
        } else {
            "send"
        }
        .into(),
        source: source.join(" · "),
        hard_to_undo: destructive,
        deletion: deletion.map(|deletion| DeletionItem {
            name: deletion.name.clone(),
            avatar_shape: wire_name(&deletion.avatar.shape),
            avatar_color: wire_name(&deletion.avatar.color),
            detail: [deletion.model.as_deref(), deletion.category.as_deref()]
                .into_iter()
                .flatten()
                .collect::<Vec<_>>()
                .join(" · "),
        }),
        mail: attachments.map(|mail| {
            let mut origin = mail.address.clone();
            if let Some(subject) = &mail.subject {
                origin = format!("{subject} · {origin}");
            }
            if !mail.from.is_empty() {
                origin = format!("{origin} · from {}", mail.from.join(", "));
            }
            MailFilesItem {
                origin,
                files: mail
                    .files
                    .iter()
                    .map(|file| MailFileItem {
                        name: file.name.clone(),
                        detail: format!(
                            "{} · {}",
                            file.kind(),
                            crate::files::size_label(file.size)
                        ),
                    })
                    .collect(),
            }
        }),
        expanded: expanded && preview.is_some(),
        context: whole,
        preview,
        scopes: if grants.len() > 1 {
            grants
                .iter()
                .map(|choice| {
                    let (title, detail) = scope(choice, question, bot);
                    ScopeItem {
                        id: choice.id.clone(),
                        title,
                        detail,
                    }
                })
                .collect()
        } else {
            Vec::new()
        },
        selected: selected.map(|choice| choice.id.clone()),
        note: note.into(),
        deny: question
            .choices
            .iter()
            .any(|c| c.id == DENY)
            .then(|| sending(DENY).unwrap_or("Deny").to_owned()),
        approve_label: match (&approve, selected) {
            (Some(label), Some(choice)) => format!("{label}: {}", scope(choice, question, bot).0),
            _ => String::new(),
        },
        approve,
    }
}

/// What a settled approval decided.
fn decision(question: &Question, bot: &str) -> String {
    match question.status {
        QuestionStatus::Answered => match question.answer.as_ref().and_then(QuestionAnswer::single) {
            Some(APPROVE) => "Approved once.".into(),
            Some(APPROVE_FOREVER) => {
                format!("Approved, and destructive actions are always allowed for {bot}.")
            }
            Some(APPROVE_ROUTINE) => format!(
                "Approved. {} are allowed for this routine's saved task on future runs.",
                if question.kind == QuestionKind::External {
                    "External computer and host actions"
                } else {
                    "Destructive actions"
                }
            ),
            Some(APPROVE_TOOL) => question.mcp_tool_scope().map_or_else(
                || "Approved. This tool and action type are allowed from now on.".into(),
                |(integration, tool)| {
                    format!("Always allowed for this bot: {integration} · {tool} for this action type.")
                },
            ),
            Some(APPROVE_TASK) => question.task_scope().map_or_else(
                || "Approved. This task and action type are allowed in future chats and scheduled routine runs of this bot.".into(),
                |scope| format!("Always allowed for this bot: {} on {}.", scope.task, scope.target),
            ),
            Some(DENY) => "Denied.".into(),
            _ => format!(
                "You chose {}.",
                question.chosen().map(|c| c.label.clone()).unwrap_or_default()
            ),
        },
        QuestionStatus::Skipped => {
            "Skipped: you sent a new message instead. Nothing was approved.".into()
        }
        QuestionStatus::Cancelled => "Withdrawn: the request ended before you answered.".into(),
        QuestionStatus::Pending | QuestionStatus::Unknown => String::new(),
    }
}

/// What a settled approval decided, and whether its call ran.
fn outcome(
    question: &Question,
    bot: &str,
    stamp: impl Fn(chrono::DateTime<chrono::Utc>) -> String,
) -> String {
    let decision = decision(question, bot);
    match question.used {
        Some(QuestionUse::Completed { at }) => format!("{decision} Ran at {}.", stamp(at)),
        Some(QuestionUse::Error { at }) => {
            format!("{decision} Tried at {}; it returned an error.", stamp(at))
        }
        Some(QuestionUse::Started { at }) => {
            format!(
                "{decision} Started at {}; no result recorded yet.",
                stamp(at)
            )
        }
        Some(QuestionUse::Unknown) | None => decision,
    }
}

/// How a settled choice reads: the divider above it, whether the bot
/// carried on with an answer, and the receipt's outcome line. `reply` is
/// the owner message that skipped it.
fn settled(question: &Question, reply: Option<&str>) -> (&'static str, bool, String) {
    match question.status {
        QuestionStatus::Answered => ("Resumed", true, chose(question, question.answer.as_ref())),
        QuestionStatus::Skipped => match reply.map(str::trim).filter(|r| !r.is_empty()) {
            Some(reply) => {
                let end = char_end(reply, QUOTE_CHARS);
                let quote = if hides_enough(&reply[end..], QUOTE_CHARS) {
                    format!("{}…", &reply[..word_end(reply, end)])
                } else {
                    reply.to_owned()
                };
                ("Resumed", true, format!("You answered in chat: “{quote}”"))
            }
            None => (
                "Continued in chat",
                false,
                "Skipped: you sent a new message instead.".into(),
            ),
        },
        _ => (
            "Withdrawn",
            false,
            "Withdrawn: the request ended before you answered.".into(),
        ),
    }
}

fn chose(question: &Question, answer: Option<&QuestionAnswer>) -> String {
    let chosen: Vec<_> = question
        .choices
        .iter()
        .filter(|c| answer.is_some_and(|a| a.contains(&c.id)))
        .map(|c| c.label.as_str())
        .collect();
    if chosen.is_empty() {
        "Answer sent.".into()
    } else {
        format!("You chose {}.", chosen.join(", "))
    }
}

/// The receipt a settled question folds to. `reply` is the owner message
/// that skipped a choice; `stamp` writes a time as the transcript does.
pub(crate) fn receipt(
    question: &Question,
    bot: &str,
    reply: Option<&str>,
    stamp: impl Fn(chrono::DateTime<chrono::Utc>) -> String,
) -> ReceiptItem {
    let connects = question.mcp_connection().is_some() || question.email_connection().is_some();
    let (done, outcome, marker) = if connects {
        let connected = question.status == QuestionStatus::Answered
            && question.answer.as_ref().and_then(QuestionAnswer::single) == Some(APPROVE);
        let outcome = match question.status {
            _ if connected && question.email_connection().is_some() => {
                "Every bot can use it when you ask."
            }
            _ if connected => "Connected. Every bot can use it when you ask.",
            QuestionStatus::Skipped => "Skipped: you sent a new message instead.",
            _ => "Cancelled before the connection finished.",
        };
        (connected, outcome.to_owned(), None)
    } else if question.is_approval() {
        let approved = question.status == QuestionStatus::Answered
            && question
                .answer
                .as_ref()
                .and_then(QuestionAnswer::single)
                .is_some_and(|answer| answer != DENY);
        (approved, outcome(question, bot, stamp), None)
    } else {
        let (marker, resumed, outcome) = settled(question, reply);
        let at = question
            .settled_at
            .map(|at| {
                at.with_timezone(&chrono::Local)
                    .format(" · %H:%M")
                    .to_string()
            })
            .unwrap_or_default();
        (resumed, outcome, Some(format!("{marker}{at}")))
    };
    let title = match question.email_connection() {
        Some(email) if done && connects => format!("{} connected", email.provider.label()),
        _ => question.title.clone(),
    };
    ReceiptItem {
        done,
        title,
        outcome,
        marker,
        context: context(question),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use uuid::Uuid;

    fn question(kind: &str, choices: &[&str], extra: serde_json::Value) -> Question {
        let mut value = json!({
            "id": Uuid::nil(), "kind": kind, "title": "Run it?",
            "choices": choices.iter().map(|id| json!({"id": id, "label": id})).collect::<Vec<_>>(),
            "status": "pending",
        });
        value
            .as_object_mut()
            .unwrap()
            .extend(extra.as_object().unwrap().clone());
        serde_json::from_value(value).unwrap()
    }

    fn stamp(_: chrono::DateTime<chrono::Utc>) -> String {
        "3 Dec, 09:14".into()
    }

    #[test]
    fn a_context_that_fits_or_barely_overflows_shows_whole() {
        assert_eq!(preview("rm -rf ./dist"), None);
        let over = format!("{}done.", "word ".repeat(96));
        assert_eq!(preview(&over), None, "a few characters over the limit");
        let one_word = format!("Run {}", "é".repeat(477));
        assert_eq!(preview(&one_word), None, "one character over the limit");
        let fenced = "```sh\npwd\nls\ndate\nwhoami\nid\n```\n.";
        assert_eq!(preview(fenced), None, "a closing fence draws nothing");
        let seven = "1\n2\n3\n4\n5\n6\nlast line";
        assert_eq!(preview(seven), None, "one short line over the limit");
    }

    #[test]
    fn a_long_context_collapses_between_words() {
        let context = "alpha beta ".repeat(80);
        let short = preview(&context).unwrap();
        let shown = short.strip_suffix('…').expect("a mid-line cut ends in …");
        assert!(shown.chars().count() <= 480, "{shown}");
        assert!(
            context[shown.len()..].starts_with(' '),
            "cut between words: {short}"
        );
        let wide = "é".repeat(800);
        let short = preview(&wide).unwrap();
        assert_eq!(short.chars().count(), 481, "one word is cut at the limit");
        let code = format!("```sh\n{}xx\n```\n{}", "é ".repeat(234), "word ".repeat(40));
        assert!(
            preview(&code).unwrap().ends_with("xx\n```"),
            "a cut at a line end adds no ellipsis to the code"
        );
    }

    #[test]
    fn many_lines_collapse_to_the_first_six() {
        let lines = (1..=8)
            .map(|n| n.to_string())
            .collect::<Vec<_>>()
            .join("\n");
        assert_eq!(preview(&lines).as_deref(), Some("1\n2\n3\n4\n5\n6"));
        let tail = format!("1\n2\n3\n4\n5\n6\n{}", "word ".repeat(40));
        assert_eq!(preview(&tail).as_deref(), Some("1\n2\n3\n4\n5\n6"));
    }

    #[test]
    fn each_scope_says_what_it_covers() {
        let task = question(
            "destructive",
            &[APPROVE, APPROVE_TASK, APPROVE_FOREVER, DENY],
            json!({"action": {"permission": {"scope": "task", "kind": "destructive",
                "task": "Manage Tailscale", "target": "SSH host omarchy-m1"}}}),
        );
        let titles = |q: &Question| {
            q.choices
                .iter()
                .map(|c| scope(c, q, "Tech"))
                .collect::<Vec<_>>()
        };
        assert_eq!(
            titles(&task),
            [
                ("Just this once".into(), "Covers exactly this action.".into()),
                (
                    "Always for this task".into(),
                    "Remembers Manage Tailscale on SSH host omarchy-m1 for Tech's future chats and scheduled routine runs.".into()
                ),
                (
                    "Always for Tech".into(),
                    "Tech can take destructive actions without asking.".into()
                ),
                ("deny".into(), String::new()),
            ]
        );
        let tool = question(
            "external",
            &[APPROVE_TOOL],
            json!({"action": {"permission": {"scope": "mcp_tool", "mcp_id": "tickets",
                "tool": "create_ticket", "kind": "external"}}}),
        );
        assert_eq!(
            titles(&tool),
            [(
                "Always allow tickets · create_ticket".into(),
                "For external actions with this tool in Tech's chats, routine runs and tasks."
                    .into()
            )]
        );
        let routine = question("external", &[APPROVE_ROUTINE], json!({}));
        assert_eq!(
            titles(&routine)[0].1,
            "Allows external computer and host actions for its saved task. Changing the task clears this."
        );
    }

    #[test]
    fn the_card_lists_its_scopes_once_first_and_names_the_button_after_the_choice() {
        let asked = question(
            "destructive",
            &[APPROVE_FOREVER, DENY, APPROVE],
            json!({"context": "rm -rf ./dist"}),
        );
        let fresh = card(&asked, "Tech", None, false, &Request::Idle);
        let ids: Vec<_> = fresh.scopes.iter().map(|s| s.id.as_str()).collect();
        assert_eq!(
            ids,
            [APPROVE, APPROVE_FOREVER],
            "approve once leads; deny is a button"
        );
        assert_eq!(fresh.selected.as_deref(), Some(APPROVE));
        assert_eq!(fresh.approve.as_deref(), Some("Approve once"));
        assert_eq!(fresh.approve_label, "Approve once: Just this once");
        assert_eq!(fresh.deny.as_deref(), Some("Deny"));
        assert_eq!(fresh.icon, "triangle-alert");
        assert!(fresh.hard_to_undo);
        assert_eq!(
            fresh.context,
            Some(ContextItem {
                text: "rm -rf ./dist".into(),
                markdown: None
            })
        );
        assert_eq!(fresh.preview, None);

        let forever = card(&asked, "Tech", Some(APPROVE_FOREVER), false, &Request::Idle);
        assert_eq!(forever.approve.as_deref(), Some("Always allow"));
        assert_eq!(forever.note, "Covers destructive actions from now on.");

        let answer = CardOp::Answer(Uuid::nil(), QuestionAnswer::Single(DENY.into()));
        let denying = card(
            &asked,
            "Tech",
            Some(APPROVE_FOREVER),
            false,
            &Request::Sending {
                attempt: Uuid::nil(),
                op: answer.clone(),
            },
        );
        assert_eq!(denying.deny.as_deref(), Some("Sending…"));
        assert_eq!(
            denying.approve.as_deref(),
            Some("Approve once"),
            "deny picks no scope"
        );
        let recorded = card(
            &asked,
            "Tech",
            None,
            false,
            &Request::Accepted(CardOp::Answer(
                Uuid::nil(),
                QuestionAnswer::Single(APPROVE_FOREVER.into()),
            )),
        );
        assert_eq!(recorded.approve.as_deref(), Some("Recorded"));
        assert_eq!(recorded.selected.as_deref(), Some(APPROVE_FOREVER));
    }

    #[test]
    fn a_deletion_names_the_bot_it_removes() {
        let asked = question(
            "destructive",
            &[APPROVE, DENY],
            json!({"action": {"bot_deletion": {
                "name": "Scout", "model": "Opus", "category": "Research"}}}),
        );
        let shown = card(&asked, "Tech", None, false, &Request::Idle);
        let deletion = shown.deletion.unwrap();
        assert_eq!(deletion.name, "Scout");
        assert_eq!(deletion.detail, "Opus · Research");
        assert_eq!(shown.approve.as_deref(), Some("Delete Scout"));
        assert_eq!(
            shown.note,
            "Deletes only this bot, once. Sending a new message skips this."
        );
    }

    #[test]
    fn mail_attachments_show_instead_of_the_context() {
        let asked = question(
            "external",
            &[APPROVE, DENY],
            json!({"context": "Open the files?", "action": {"mail_attachments": {
                "address": "me@example.com", "subject": "Invoice", "from": ["Billing"],
                "files": [{"name": "march.pdf", "media_type": "application/pdf", "size": 1200}]}}}),
        );
        let shown = card(&asked, "Tech", None, false, &Request::Idle);
        assert_eq!(shown.icon, "file-text");
        assert_eq!(shown.context, None);
        assert_eq!(
            shown.mail,
            Some(MailFilesItem {
                origin: "Invoice · me@example.com · from Billing".into(),
                files: vec![MailFileItem {
                    name: "march.pdf".into(),
                    detail: "PDF · 1.2 kB".into()
                }],
            })
        );
        assert_eq!(
            shown.note,
            "Lets the bot read and search only these files. Sending a new message skips this."
        );
    }

    #[test]
    fn a_long_fenced_context_folds_to_formatted_lines() {
        let script = (1..=12)
            .map(|n| format!("echo {n}"))
            .collect::<Vec<_>>()
            .join("\n");
        let asked = question(
            "external",
            &[APPROVE, DENY],
            json!({"context": format!("```sh\n{script}\n```")}),
        );
        let folded = card(&asked, "Tech", None, false, &Request::Idle);
        let preview = folded.preview.expect("twelve lines fold");
        assert_eq!(
            preview.text,
            "```sh\necho 1\necho 2\necho 3\necho 4\necho 5"
        );
        assert!(preview.markdown.is_some(), "a cut fence still formats");
        assert!(folded.context.unwrap().markdown.is_some());
        assert!(!folded.expanded);
        assert!(card(&asked, "Tech", None, true, &Request::Idle).expanded);
    }

    #[test]
    fn settled_approvals_say_what_happened_and_whether_their_call_ran() {
        let mut asked = question(
            "external",
            &[APPROVE, DENY],
            json!({"status": "answered", "answer": APPROVE}),
        );
        let read = |q: &Question| receipt(q, "Mail", None, stamp);
        assert_eq!(read(&asked).outcome, "Approved once.");
        assert!(read(&asked).done);
        let at = "2026-11-13T07:14:47Z".parse().unwrap();
        for (used, said) in [
            (
                QuestionUse::Completed { at },
                "Approved once. Ran at 3 Dec, 09:14.",
            ),
            (
                QuestionUse::Error { at },
                "Approved once. Tried at 3 Dec, 09:14; it returned an error.",
            ),
            (
                QuestionUse::Started { at },
                "Approved once. Started at 3 Dec, 09:14; no result recorded yet.",
            ),
        ] {
            asked.used = Some(used);
            assert_eq!(read(&asked).outcome, said);
        }
        asked.answer = Some(QuestionAnswer::Single(DENY.into()));
        asked.used = None;
        assert_eq!(read(&asked).outcome, "Denied.");
        assert!(!read(&asked).done);
        asked.status = QuestionStatus::Skipped;
        assert_eq!(
            read(&asked).outcome,
            "Skipped: you sent a new message instead. Nothing was approved."
        );
        let task = question(
            "destructive",
            &[APPROVE_TASK],
            json!({"status": "answered", "answer": APPROVE_TASK, "action": {"permission": {
                "scope": "task", "kind": "destructive",
                "task": "Manage Tailscale", "target": "SSH host omarchy-m1"}}}),
        );
        assert_eq!(
            read(&task).outcome,
            "Always allowed for this bot: Manage Tailscale on SSH host omarchy-m1."
        );
    }

    #[test]
    fn a_settled_connection_says_whether_it_connected() {
        let inbox = question(
            "external",
            &[APPROVE, DENY],
            json!({"status": "answered", "answer": APPROVE, "action": {"email_connection": {
                "provider": "gmail", "address": "me@example.com"}}}),
        );
        let shown = receipt(&inbox, "Mail", None, stamp);
        assert_eq!(shown.title, "Gmail connected");
        assert_eq!(shown.outcome, "Every bot can use it when you ask.");
        let declined = question(
            "external",
            &[APPROVE, DENY],
            json!({"status": "cancelled", "action": {"mcp_connection": {
                "id": "linear", "provider": null, "scopes": []}}}),
        );
        let shown = receipt(&declined, "Mail", None, stamp);
        assert_eq!(shown.title, "Run it?");
        assert_eq!(shown.outcome, "Cancelled before the connection finished.");
        assert!(!shown.done);
    }

    #[test]
    fn a_settled_choice_quotes_the_reply_that_skipped_it() {
        let answered = question(
            "choice",
            &["a", "b"],
            json!({"status": "answered", "answer": "b"}),
        );
        let shown = receipt(&answered, "Mail", None, stamp);
        assert_eq!(shown.outcome, "You chose b.");
        assert_eq!(shown.marker.as_deref(), Some("Resumed"));
        let skipped = question("choice", &["a"], json!({"status": "skipped"}));
        assert_eq!(
            receipt(&skipped, "Mail", Some(" Markdown, for Notion "), stamp).outcome,
            "You answered in chat: “Markdown, for Notion”"
        );
        let silent = receipt(&skipped, "Mail", None, stamp);
        assert_eq!(silent.marker.as_deref(), Some("Continued in chat"));
        assert!(!silent.done);
        let long = "Markdown please ".repeat(30);
        let quoted = receipt(&skipped, "Mail", Some(&long), stamp).outcome;
        assert!(quoted.ends_with("please…”"), "{quoted}");
    }
}
