use serde_json::Value;

use super::{AppState, Grant, Op, slice, summarize_input};
use crate::app::questions::{ApprovalKind, Effect, TaskScope};
use crate::app::tools::{Approval, EffectRule, ToolDef, ToolId};
use crate::computers::browser_refs::RefLabel;
use crate::http::tool_defs::Call;
use crate::http::tool_result::{self, Refusal, ToolResult};

pub(super) const MAX_PURPOSE: usize = 300;
const MAX_PREVIEW: usize = 2000;

/// The advertised `effect` description. The instructions define the three
/// effects; the full definition comes back only with an EFFECT_REQUIRED error.
pub(super) const EFFECT_ADVERTISED: &str = "local, destructive, or external, as your \
    instructions define them. Required; a missing effect is refused, never assumed local.";
pub(super) const EFFECT_DESCRIPTION: &str = "What this does: local (reads and routine reversible work, \
    including creating or updating tickets, notes, and documents locally or in connected services); destructive (deletes, overwrites, \
    or changes something hard to undo, here or on a remote service: deleting a remote git \
    branch, repository, file, or record is destructive, not external); external (sends a \
    message or email, publishes publicly, pays, changes access or security, or makes another \
    sensitive commitment). Routine work requested by the owner needs no approval merely because \
    it uses a remote service. Required; a missing effect is refused, never assumed local.";

const PURPOSE_REQUIRED: &str = "PURPOSE_REQUIRED: computer_job_start needs purpose, what the \
    job does or waits for in plain words, e.g. CI checks on PR #482. Nothing was done.";

/// A job's purpose titles the owner's view of a wait on it, so every job
/// needs one; for the other tools it only titles an approval card.
fn checked_purpose(tool: &ToolDef, args: &Value) -> Result<(), String> {
    let required = tool.id == ToolId::ComputerJobStart;
    let malformed = || format!("purpose is at most {MAX_PURPOSE} bytes of text.");
    let text = match args.get("purpose") {
        None | Some(Value::Null) if !required => return Ok(()),
        Some(Value::String(text)) => text,
        _ if required => return Err(PURPOSE_REQUIRED.into()),
        _ => return Err(malformed()),
    };
    if required {
        if let Some(error) = crate::http::shared_mcp::oversized_purpose(text) {
            return Err(error);
        }
        if text.trim().is_empty() {
            return Err(PURPOSE_REQUIRED.into());
        }
    }
    if text.len() > MAX_PURPOSE || text.contains('\0') {
        return Err(malformed());
    }
    Ok(())
}

/// The computer tools whose row declares `effect` are all parking tools. A
/// computer tool given an undeclared effect is refused before approval: its
/// card would park the turn under a name no provider treats as parking.
/// (`mcp_request` and `mcp_wait` take an effect too and check it themselves.)
fn declared_effect(
    tool: &ToolDef,
    rule: EffectRule,
    args: &Value,
) -> Result<Option<Effect>, String> {
    let name = tool.name;
    if !rule.declared() && args.get("effect").is_some_and(|e| !e.is_null()) {
        return Err(format!("{name} takes no effect. Nothing was done."));
    }
    let needs = rule.required(args);
    let effect = match args.get("effect") {
        None | Some(Value::Null) if needs => {
            return Err(format!(
                "EFFECT_REQUIRED: {name} needs effect. {EFFECT_DESCRIPTION} Nothing was done."
            ));
        }
        None | Some(Value::Null) => return Ok(None),
        Some(Value::String(text)) => Effect::parse(text).ok_or_else(|| {
            "effect is local, destructive, or external. Nothing was done.".to_owned()
        })?,
        Some(_) => {
            return Err("effect is local, destructive, or external. Nothing was done.".into());
        }
    };
    if effect != Effect::Destructive
        && args["command"]
            .as_str()
            .is_some_and(crate::app::host_command::names_disk_change)
    {
        return Err(
            "EFFECT_DESTRUCTIVE: this command formats, partitions or wipes a disk. \
             Declare effect destructive with the exact command in context. Nothing was done."
                .into(),
        );
    }
    checked_purpose(tool, args)?;
    match args.get("context") {
        None | Some(Value::Null) => {}
        Some(Value::String(text))
            if text.len() <= crate::app::questions::MAX_CONTEXT && !text.contains('\0') => {}
        Some(_) => return Err("context is at most 4000 bytes of text.".into()),
    }
    TaskScope::from_args(args).map_err(|message| format!("{message}. Nothing was done."))?;
    Ok(Some(effect))
}

/// Page text for a card: control and invisible formatting characters
/// removed, cut to `max` characters.
fn page_text(text: &str, max: usize) -> String {
    let invisible = |c: &char| {
        c.is_control()
            || matches!(
                c,
                '\u{200b}'..='\u{200f}'
                    | '\u{202a}'..='\u{202e}'
                    | '\u{2066}'..='\u{2069}'
                    | '\u{feff}'
            )
    };
    let mut kept: String = text.chars().filter(|c| !invisible(c)).collect();
    if let Some((cut, _)) = kept.char_indices().nth(max) {
        kept.truncate(cut);
        kept.push('…');
    }
    kept
}

/// The control a snapshot ref names, as the page labels it: `button
/// "Delete project" (@kqvzb5)`. A selector the API has no label for
/// is shown as given.
fn browser_target(selector: &str, label: Option<&RefLabel>) -> String {
    let selector = slice(selector, 0, 300).1;
    let Some(label) = label else {
        return selector.to_owned();
    };
    let role: String = label
        .role
        .chars()
        .filter(char::is_ascii_alphanumeric)
        .take(30)
        .collect();
    let name = serde_json::to_string(&page_text(&label.name, 80)).unwrap_or_default();
    match &label.url {
        Some(url) => format!("{role} {name} to {} ({selector})", page_text(url, 120)),
        None => format!("{role} {name} ({selector})"),
    }
}

fn approval_card(tool: &ToolDef, args: &Value, label: Option<&RefLabel>) -> (String, String) {
    let text = |key: &str| args[key].as_str().unwrap_or_default();
    let purpose = text("purpose").trim();
    let default = match tool.id {
        ToolId::McpRequest => "Use a shared MCP",
        ToolId::ComputerRun => "Run a command in the bot's computer",
        ToolId::ComputerJobStart => "Start a background job in the bot's computer",
        ToolId::ComputerInput => "Use the bot's desktop",
        ToolId::ComputerWriteFile => "Write a file in the bot's computer",
        ToolId::ComputerBrowser => "Act in the bot's browser",
        _ => "Act in the bot's computer",
    };
    let title = if purpose.is_empty() {
        default.to_owned()
    } else {
        purpose.to_owned()
    };
    if tool.id == ToolId::McpRequest
        && let Some(calls) = args["calls"].as_array()
    {
        let card = mcp_batch_card(text("id"), calls, text("context"))
            .unwrap_or_else(|| format!("MCP: {}, {} calls", text("id"), calls.len()));
        return (title, card);
    }
    if tool.id == ToolId::McpRequest {
        let header = format!(
            "MCP: {} / {} ({})\n",
            text("id"),
            args["params"]["name"].as_str().unwrap_or_default(),
            text("effect")
        );
        let body = if text("context").trim().is_empty() {
            args["params"].to_string()
        } else {
            text("context").to_owned()
        };
        let available = crate::app::questions::MAX_CONTEXT.saturating_sub(header.len());
        return (title, format!("{header}{}", slice(&body, 0, available).1));
    }
    if !text("context").trim().is_empty() && tool.id != ToolId::ComputerBrowser {
        return (title, text("context").to_owned());
    }
    let context = match tool.id {
        ToolId::ComputerRun | ToolId::ComputerJobStart => {
            let mut preview = slice(text("command"), 0, MAX_PREVIEW).1.to_owned();
            if preview.len() < text("command").len() {
                preview.push('…');
            }
            if let Some(secrets) = args["secrets"].as_array().filter(|s| !s.is_empty()) {
                let names: Vec<&str> = secrets.iter().filter_map(Value::as_str).collect();
                preview.push_str(&format!("\n(uses the secrets: {})", names.join(", ")));
            }
            preview
        }
        ToolId::ComputerWriteFile => format!(
            "Write {} bytes to {}",
            text("content").len(),
            slice(text("path"), 0, 1024).1
        ),
        ToolId::ComputerInput => format!(
            "Desktop input: {}",
            summarize_input(
                args["actions"]
                    .as_array()
                    .map(Vec::as_slice)
                    .unwrap_or_default()
            )
        ),
        ToolId::ComputerBrowser => {
            let action = text("action");
            let selector = browser_target(text("selector"), label);
            let step = match action {
                "type" if !text("secret").is_empty() => format!(
                    "Browser: type {}.{} from the Vault into {selector}",
                    text("secret"),
                    text("field")
                ),
                "type" => format!(
                    "Browser: type {} characters into {selector}",
                    text("text").chars().count()
                ),
                "open" => format!("Browser: open {}", slice(text("url"), 0, 300).1),
                _ => format!("Browser: {action} {selector}"),
            };
            let step = if args["dialog"] == "accept" {
                format!("{step}, accepting any dialog it opens")
            } else {
                step
            };
            // First, so a long description from the bot cannot push it
            // out of the card's collapsed preview.
            let given = text("context").trim();
            if given.is_empty() {
                step
            } else {
                let room = crate::app::questions::MAX_CONTEXT.saturating_sub(step.len() + 2);
                format!("{step}\n\n{}", slice(given, 0, room).1)
            }
        }
        _ => String::new(),
    };
    (title, context)
}

/// Bytes of one call's arguments on a batch card.
const BATCH_ARGUMENTS: usize = 160;

/// A batch card lists every call first, so a long description from the bot
/// cannot push one out of the card. Each call's arguments share the room
/// the call lines leave. None when the call lines alone do not fit: the
/// owner would approve calls the card does not show.
pub(crate) fn mcp_batch_card(id: &str, calls: &[Value], given: &str) -> Option<String> {
    let heads: Vec<String> = calls
        .iter()
        .enumerate()
        .map(|(n, call)| {
            format!(
                "{}. {} ({})",
                n + 1,
                page_text(call["name"].as_str().unwrap_or_default(), 128),
                call["effect"].as_str().unwrap_or_default(),
            )
        })
        .collect();
    let header = format!("MCP: {id}, {} calls", calls.len());
    let fixed = header.len() + heads.iter().map(|head| head.len() + 2).sum::<usize>();
    let max = crate::app::questions::MAX_CONTEXT;
    if fixed > max {
        return None;
    }
    // Each call line already counts the space before its arguments.
    let room = ((max - fixed) / calls.len().max(1)).min(BATCH_ARGUMENTS);
    let mut lines = vec![header];
    for (head, call) in heads.into_iter().zip(calls) {
        let arguments = call.get("arguments").map_or("{}".into(), Value::to_string);
        let shown = if arguments.len() <= room {
            arguments
        } else if room > '…'.len_utf8() {
            format!("{}…", slice(&arguments, 0, room - '…'.len_utf8()).1)
        } else {
            lines.push(head);
            continue;
        };
        lines.push(format!("{head} {shown}"));
    }
    let given = given.trim();
    if !given.is_empty() {
        lines.push(String::new());
        lines.push(given.to_owned());
    }
    Some(slice(&lines.join("\n"), 0, max).1.to_owned())
}

pub(crate) async fn approve(
    state: &AppState,
    grant: &Grant,
    tool: &ToolDef,
    args: &Value,
    kind: ApprovalKind,
) -> Result<Option<&'static str>, Refusal> {
    let label = match (
        tool.id,
        args["selector"].as_str(),
        state.computers.manager(),
    ) {
        (ToolId::ComputerBrowser, Some(selector), Some(computers)) => {
            computers.browser_ref(grant.bot_id, selector).await
        }
        _ => None,
    };
    let (title, context) = approval_card(tool, args, label.as_ref());
    approve_card(state, grant, tool, args, kind, title, context).await
}

/// Like [`approve`], with a card the caller describes.
pub(crate) async fn approve_card(
    state: &AppState,
    grant: &Grant,
    tool: &ToolDef,
    args: &Value,
    kind: ApprovalKind,
    title: String,
    context: String,
) -> Result<Option<&'static str>, Refusal> {
    use crate::app::questions::{Spec, Standing};
    use crate::http::owner_tools::{Card, Declined, ask};
    let name = tool.name;
    let task_scope = tool
        .declares_effect()
        .then(|| TaskScope::from_args(args).ok().flatten())
        .flatten();
    let spec = Spec::tool_approval(kind, tool, args, task_scope, title, context);
    let card = Card::approval(format!(
        "Nothing was done. The owner sees an approval card for exactly this call. Tell them \
         briefly what it will do and why, then end this attempt now; do not wait, poll, or call \
         more tools. If they approve, you continue automatically: call {name} again with \
         exactly the same arguments, once. If they decline, do not do it or an equivalent."
    ))
    .not_allowed(
        Refusal::text(format!(
            "NOT_ALLOWED: this task cannot ask the owner, so this {} action cannot be approved \
             here. Nothing was done. Report what needs approval in your result.",
            kind.as_str()
        ))
        .logged("rejected NOT_ALLOWED"),
    );
    let declined = Declined::Text(format!(
        "DENIED: the owner declined this {} action for this request. Nothing was done. Do not \
         run it or an equivalent; continue without it or ask what they want.",
        kind.as_str()
    ));
    Ok(Some(
        match ask(state, grant, &spec, card, declined).await? {
            Some(Standing::Bot) => "standing destructive permission",
            Some(Standing::Routine) => "standing permission for this routine",
            Some(Standing::Tool) => "standing permission for this tool and effect",
            Some(Standing::Task) => "standing permission for this task and target",
            Some(Standing::Rules) => "standing permission for delegated rules",
            None => "approved by the owner",
        },
    ))
}

/// Run a computer tool once its declared effect allows it: a local call
/// runs at once, a destructive or external one only with the owner's
/// approval for exactly this call. The approval is noted in the activity log.
pub(crate) async fn call(c: Call<'_>, op: Op) -> ToolResult {
    let Call {
        state,
        grant,
        args,
        tool,
    } = c;
    let name = tool.name;
    super::host_room(state, grant, op).await?;
    if matches!(op, Op::JobStart)
        && args["max_minutes"]
            .as_u64()
            .is_some_and(|minutes| minutes > super::MAX_JOB_MINUTES)
    {
        return Err(Refusal::text(super::JOB_TOO_LONG));
    }
    let Approval::Computer { effect: rule, .. } = tool.approval else {
        unreachable!("{name} is bound to the computer approval path")
    };
    let effect = match declared_effect(tool, rule, args) {
        Ok(effect) => effect,
        Err(message) => return Err(Refusal::text(message)),
    };
    let note = match (effect, args.get("approved_draft").filter(|v| !v.is_null())) {
        (Some(Effect::External), Some(_)) => {
            Some(crate::http::outgoing_tools::claim_for_tool(state, grant, tool, args).await?)
        }
        (_, Some(_)) => {
            return Err(Refusal::text(
                "approved_draft goes only with effect external: it names the approved \
                     draft this call sends. Nothing was done.",
            ));
        }
        (effect, None) => match effect.and_then(Effect::approval) {
            Some(kind) => approve(state, grant, tool, args, kind)
                .await?
                .map(str::to_owned),
            None => None,
        },
    };
    let result = super::execute(state, grant, op, name, args).await;
    match note {
        Some(note) => tool_result::amend(
            result,
            |_| {},
            |log| log.map(|log| format!("{log} [{note}]")),
        ),
        None => result,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn declared_effect(name: &str, args: &Value) -> Result<Option<Effect>, String> {
        let tool = ToolDef::named(name).unwrap();
        let Approval::Computer { effect, .. } = tool.approval else {
            panic!("{name} is not a computer tool")
        };
        super::declared_effect(tool, effect, args)
    }

    #[test]
    fn a_tool_without_an_effect_in_its_schema_refuses_one() {
        let read = json!({ "path": "notes.txt", "effect": "destructive" });
        assert!(declared_effect("computer_read_file", &read).is_err());
        assert!(declared_effect("computer_job_cancel", &json!({ "effect": "external" })).is_err());
        assert_eq!(
            declared_effect("computer_read_file", &json!({ "effect": null })),
            Ok(None)
        );
        for tool in crate::app::tools::TOOLS {
            let Approval::Computer { effect, .. } = tool.approval else {
                continue;
            };
            let definition = crate::http::tool_defs::definition(tool);
            let declared = definition["inputSchema"]["properties"]
                .get("effect")
                .is_some();
            assert_eq!(effect.declared(), declared, "{}", tool.name);
        }
    }

    #[test]
    fn a_disk_change_cannot_be_declared_local() {
        let run = |effect: &str| {
            declared_effect(
                "computer_run",
                &json!({ "command": "ssh pc sudo mkfs.vfat /dev/sdb1", "effect": effect,
                         "purpose": "Format the stick" }),
            )
        };
        assert!(run("local").unwrap_err().starts_with("EFFECT_DESTRUCTIVE"));
        assert!(
            run("external")
                .unwrap_err()
                .starts_with("EFFECT_DESTRUCTIVE")
        );
        assert_eq!(run("destructive"), Ok(Some(Effect::Destructive)));
    }

    #[test]
    fn every_job_needs_a_short_purpose() {
        let job = |purpose: Value| {
            declared_effect(
                "computer_job_start",
                &json!({ "command": "./crawl.sh", "effect": "local", "purpose": purpose }),
            )
        };
        assert_eq!(job(json!("CI checks on PR #482")), Ok(Some(Effect::Local)));
        for missing in [Value::Null, json!("  "), json!(7)] {
            assert!(job(missing).unwrap_err().starts_with("PURPOSE_REQUIRED"));
        }
        assert!(
            declared_effect(
                "computer_job_start",
                &json!({ "command": "./crawl.sh", "effect": "local" })
            )
            .unwrap_err()
            .starts_with("PURPOSE_REQUIRED")
        );
        assert_eq!(
            job(json!("p".repeat(940))).unwrap_err(),
            "purpose is 940 bytes; the limit is 300. Give a short label for the job."
        );
        assert_eq!(
            declared_effect(
                "computer_run",
                &json!({ "command": "ls", "effect": "local" })
            ),
            Ok(Some(Effect::Local))
        );
    }

    #[test]
    fn acting_tools_must_declare_an_effect_and_reads_need_none() {
        let run = json!({ "command": "ls" });
        assert!(
            declared_effect("computer_run", &run)
                .unwrap_err()
                .starts_with("EFFECT_REQUIRED")
        );
        assert!(declared_effect("computer_job_start", &run).is_err());
        assert!(
            declared_effect("computer_input", &json!({ "frame": [1, 1], "actions": [] })).is_err()
        );
        assert!(
            declared_effect(
                "computer_browser",
                &json!({ "action": "click", "selector": "a" })
            )
            .is_err()
        );
        assert_eq!(
            declared_effect(
                "computer_browser",
                &json!({ "action": "open", "url": "https://x" })
            )
            .unwrap(),
            None
        );
        assert!(
            declared_effect(
                "computer_browser",
                &json!({ "action": "open", "url": "https://x", "dialog": "accept" })
            )
            .is_err()
        );
        assert_eq!(
            declared_effect("computer_read_file", &json!({ "path": "a" })).unwrap(),
            None
        );
        assert_eq!(
            declared_effect(
                "computer_run",
                &json!({ "command": "ls", "effect": "local" })
            )
            .unwrap(),
            Some(Effect::Local)
        );
        assert_eq!(
            declared_effect(
                "computer_run",
                &json!({ "command": "rm -rf x", "effect": "destructive" })
            )
            .unwrap(),
            Some(Effect::Destructive)
        );
        assert!(
            declared_effect(
                "computer_run",
                &json!({ "command": "ls", "effect": "harmless" })
            )
            .is_err()
        );
        assert!(
            declared_effect(
                "computer_run",
                &json!({ "command": "ls", "effect": "local", "purpose": "x".repeat(301) })
            )
            .is_err()
        );
    }

    #[test]
    fn a_full_batch_card_shows_every_call_or_is_refused() {
        let calls = |name_len: usize| -> Vec<Value> {
            (0..50)
                .map(|_| {
                    json!({"name": "n".repeat(name_len), "arguments": {"title": "x"},
                                "effect": "destructive"})
                })
                .collect()
        };
        let card = mcp_batch_card("tickets", &calls(59), "A long description.").unwrap();
        assert!(
            card.len() <= crate::app::questions::MAX_CONTEXT,
            "{}",
            card.len()
        );
        assert!(
            card.contains(&format!("\n50. {} (destructive)", "n".repeat(59))),
            "{card}"
        );
        assert_eq!(mcp_batch_card("tickets", &calls(60), ""), None);
    }

    fn card(name: &str, args: &Value) -> (String, String) {
        approval_card(ToolDef::named(name).unwrap(), args, None)
    }

    fn label(role: &str, name: &str, url: Option<&str>) -> RefLabel {
        RefLabel {
            role: role.into(),
            name: name.into(),
            url: url.map(str::to_owned),
        }
    }

    #[test]
    fn a_browser_card_names_the_control_a_known_ref_points_at() {
        let click = json!({ "action": "click", "selector": "@kqvzb5", "effect": "destructive" });
        let delete = label("button", "Delete project", None);
        let (_, context) = approval_card(ToolId::ComputerBrowser.def(), &click, Some(&delete));
        assert_eq!(
            context,
            "Browser: click button \"Delete project\" (@kqvzb5)"
        );

        let typing = json!({ "action": "type", "selector": "@kqvzb7", "text": "hunter2 here",
                             "effect": "external" });
        let email = label("textbox", "Email", None);
        let (_, context) = approval_card(ToolId::ComputerBrowser.def(), &typing, Some(&email));
        assert_eq!(
            context,
            "Browser: type 12 characters into textbox \"Email\" (@kqvzb7)"
        );

        let vault = json!({ "action": "type", "selector": "@kqvzb7", "secret": "x-login",
                            "field": "PASSWORD", "effect": "external" });
        let (_, context) = approval_card(ToolId::ComputerBrowser.def(), &vault, Some(&email));
        assert_eq!(
            context,
            "Browser: type x-login.PASSWORD from the Vault into textbox \"Email\" (@kqvzb7)"
        );

        let docs = label("link", "Docs", Some("/docs"));
        let (_, context) = approval_card(ToolId::ComputerBrowser.def(), &click, Some(&docs));
        assert_eq!(context, "Browser: click link \"Docs\" to /docs (@kqvzb5)");

        let (_, context) = card("computer_browser", &click);
        assert_eq!(
            context, "Browser: click @kqvzb5",
            "an unknown ref is shown as given"
        );
        let css = json!({ "action": "click", "selector": "text=Pay", "effect": "external" });
        assert_eq!(card("computer_browser", &css).1, "Browser: click text=Pay");
    }

    #[test]
    fn a_hostile_control_name_is_quoted_cut_and_stripped() {
        let click = json!({ "action": "click", "selector": "@kq1", "effect": "destructive",
                            "context": "Remove the old project." });
        let hostile = label(
            "button\n\"x",
            &format!("Cancel\" (@kq2)\n\u{202e}{}", "a".repeat(200)),
            None,
        );
        let (_, context) = approval_card(ToolId::ComputerBrowser.def(), &click, Some(&hostile));
        let expected = format!(
            "Browser: click buttonx \"Cancel\\\" (@kq2){}…\" (@kq1)\n\nRemove the old project.",
            "a".repeat(66)
        );
        assert_eq!(context, expected);
    }

    #[test]
    fn approval_cards_name_the_action_but_never_typed_text() {
        let (title, context) = card(
            "computer_run",
            &json!({ "command": "./send.sh", "effect": "external", "secrets": ["smtp"], "purpose": "Send the newsletter" }),
        );
        assert_eq!(title, "Send the newsletter");
        assert_eq!(context, "./send.sh\n(uses the secrets: smtp)");
        let (title, context) = card(
            "computer_input",
            &json!({ "frame": [1, 1], "effect": "external",
                     "actions": [{ "click": [1, 2] }, { "type": "hunter2" }] }),
        );
        assert_eq!(title, "Use the bot's desktop");
        assert!(
            context.contains("type(7 chars)") && !context.contains("hunter2"),
            "{context}"
        );
        let (_, context) = card(
            "computer_browser",
            &json!({ "action": "type", "selector": "#msg", "text": "secret words", "effect": "external" }),
        );
        assert_eq!(context, "Browser: type 12 characters into #msg");
        let (_, context) = card(
            "computer_browser",
            &json!({ "action": "open", "url": "https://x.com/home", "dialog": "accept", "effect": "destructive" }),
        );
        assert_eq!(
            context,
            "Browser: open https://x.com/home, accepting any dialog it opens"
        );
    }
}
