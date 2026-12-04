use serde_json::{Value, json};
use uuid::Uuid;

use super::AppState;
use crate::app::questions::{Spec, Standing};
use crate::db::owner_questions::{self, Approver, Gate, RequestError};
use crate::grants::Grant;
use crate::http::tool_result::{Done, Refusal, ToolResult};

pub(super) fn secret_schema() -> Value {
    json!({
        "description": "Ask the owner for a login or credentials when a computer_secrets search finds none. \
            The owner types them into a private card; they are saved in the Vault for every bot \
            and never shown to you. For a website login, pass website and env USERNAME and \
            PASSWORD. At most one per attempt.",
        "inputSchema": {
            "type": "object",
            "properties": {
                "name": { "type": "string", "pattern": "^[a-z][a-z0-9_-]{0,39}$",
                          "description": "The Vault entry to store, e.g. smtp or x-login." },
                "reason": { "type": "string", "minLength": 1,
                            "maxLength": crate::db::secret_requests::MAX_REASON,
                            "description": "Shown to the owner: what it is for." },
                "env": { "type": "array", "minItems": 1, "maxItems": 16, "uniqueItems": true,
                         "items": { "type": "string", "pattern": "^[A-Z_][A-Z0-9_]{0,63}$" },
                         "description": "Variable names, e.g. USERNAME, PASSWORD, or SMTP_PASSWORD." },
                "description": { "type": "string", "maxLength": crate::db::task_secrets::MAX_DESCRIPTION,
                                 "description": "How the Vault lists it, e.g. X account @example." },
                "website": { "type": "string", "maxLength": 2000,
                             "description": "The site it signs in to, e.g. x.com. Needed to type it in the browser." },
            },
            "required": ["name", "reason", "env"],
            "additionalProperties": false,
        },
        "annotations": { "readOnlyHint": false, "destructiveHint": false,
                         "idempotentHint": true, "openWorldHint": false },
    })
}

pub(super) fn choice_schema() -> Value {
    json!({
        "description": "Ask the owner a question in a card: 2 to 5 descriptive choices when a pick settles \
            it, or no choices for an open question answered in chat. Without multiple, the card also \
            takes a typed answer, so list only real options. A new owner message skips the card. At most one per attempt.",
        "inputSchema": {
            "type": "object",
            "properties": {
                "question": { "type": "string", "minLength": 1,
                              "maxLength": crate::app::questions::MAX_TITLE,
                              "description": "One short question." },
                "choices": { "type": "array", "minItems": 0,
                             "maxItems": crate::app::questions::MAX_CHOICES, "uniqueItems": true,
                             "items": { "type": "string", "minLength": 1,
                                        "maxLength": crate::app::questions::MAX_CHOICE_LABEL },
                             "description": "2 to 5 short labels, in the order shown. Unless multiple, the card ends with a field to type any other answer: never add an \"Other\" or \"Another time\" choice. Omit or leave empty for a chat answer." },
                "multiple": { "type": "boolean", "default": false,
                              "description": "False or omitted: one choice, submitted on click. True: several, confirmed with \
                                  Done; requires choices. Never approves destructive or external actions." },
                "context": { "type": "string", "maxLength": crate::app::questions::MAX_CONTEXT,
                             "description": "Optional: what the choice is about, such as a draft. Put code, commands and file contents in fenced code blocks." },
            },
            "required": ["question"],
            "additionalProperties": false,
        },
        "annotations": { "readOnlyHint": false, "destructiveHint": false,
                         "idempotentHint": true, "openWorldHint": false },
    })
}

pub(super) fn permission_schema() -> Value {
    json!({
        "description": "Ask the owner to approve one destructive or external action you will take with your \
            HOST shell or file tools, which the API cannot gate. Computer and MCP tools declare \
            effect instead. Pass authorization only with the owner's exact words from the \
            current message asking for this exact action. Returns approved when a saved \
            permission or that authorization covers it; otherwise it parks.",
        "inputSchema": {
            "type": "object",
            "properties": {
                "kind": { "type": "string", "enum": ["destructive", "external"] },
                "action": { "type": "string", "minLength": 1,
                            "maxLength": crate::app::questions::MAX_CONTEXT,
                            "description": "Exactly what will be done: the command, or the message and its recipients. Put commands, scripts and file contents in fenced code blocks, one per file." },
                "reason": { "type": "string", "maxLength": crate::app::questions::MAX_TITLE,
                            "description": "Shown as the card's title: what it is for." },
                "authorization": { "type": "string", "minLength": 1,
                                   "maxLength": crate::app::questions::MAX_CONTEXT,
                                   "description": "Optional: the owner's exact words from the current message that ask for this action. Approves it for this request only; saves nothing." },
                "task_scope": {
                    "type": "object",
                    "properties": {
                        "task": { "type": "string", "minLength": 1, "maxLength": crate::app::questions::MAX_TASK_SCOPE,
                            "description": "Recurring work category, e.g. Manage Tailscale. At most 200 UTF-8 bytes." },
                        "target": { "type": "string", "minLength": 1, "maxLength": crate::app::questions::MAX_TASK_SCOPE,
                            "description": "Specific resource and access method, e.g. SSH host omarchy-m1. At most 200 UTF-8 bytes." },
                    },
                    "required": ["task", "target"],
                    "additionalProperties": false,
                },
            },
            "required": ["kind", "action"],
            "additionalProperties": false,
        },
        "annotations": { "readOnlyHint": false, "destructiveHint": false,
                         "idempotentHint": true, "openWorldHint": false },
    })
}

pub(super) fn confirm_permission_schema() -> Value {
    json!({
        "description": "Record the owner's explicit instruction, in the current message, to always allow a \
            type of work; quote their exact words. Scopes: task for recurring host or computer work \
            (never MCP), mcp_tool for one MCP tool, computer_tool for one computer tool's \
            external calls, routine for one routine's runs, bot for ALL destructive actions. Keep \
            every limit the owner gave; save nothing if no scope keeps it.",
        "inputSchema": {
            "type": "object",
            "properties": {
                "target": {
                    "type": "object",
                    "properties": {
                        "scope": { "type": "string", "enum": ["bot", "routine", "mcp_tool", "computer_tool", "task"] },
                        "task": { "type": "string", "minLength": 1, "maxLength": crate::app::questions::MAX_TASK_SCOPE,
                            "description": "Required only for task scope: recurring category of host or computer work, at most 200 UTF-8 bytes." },
                        "target": { "type": "string", "minLength": 1, "maxLength": crate::app::questions::MAX_TASK_SCOPE,
                            "description": "Required only for task scope: specific resource and access method, at most 200 UTF-8 bytes." },
                        "routine_id": { "type": "string", "format": "uuid",
                            "description": "Required for routine scope; omit for bot scope." },
                        "prompt_revision": { "type": "integer", "minimum": 1,
                            "description": "Required for routine scope; omit for bot scope." },
                        "mcp_id": { "type": "string", "description": "Required only for mcp_tool scope." },
                        "tool": { "type": "string", "minLength": 1, "maxLength": 128,
                            "description": "Exact discovered MCP tool name for mcp_tool scope, or computer tool name such as computer_browser for computer_tool scope." },
                        "kind": { "type": "string", "enum": ["destructive", "external"],
                            "description": "Effect to remember. Required for mcp_tool, computer_tool or task scope; computer_tool is external only; routine defaults to destructive." },
                        "covers": { "type": "string", "enum": ["host", "computer"],
                            "description": "Required only for task scope: host for ask_permission actions, computer for computer tool calls. MCP work needs mcp_tool scope." },
                    },
                    "required": ["scope"],
                    "additionalProperties": false,
                },
                "authorization": { "type": "string", "minLength": 1,
                    "maxLength": crate::app::questions::MAX_CONTEXT,
                    "description": "Exact quote from the current owner message explicitly granting standing approval." },
            },
            "required": ["target", "authorization"],
            "additionalProperties": false,
        },
        "annotations": { "readOnlyHint": false, "destructiveHint": false,
            "idempotentHint": true, "openWorldHint": false },
    })
}

pub(super) async fn confirm_permission(
    state: &AppState,
    grant: &Grant,
    args: &Value,
) -> ToolResult {
    use crate::app::questions::{Covers, PermissionTarget};
    use crate::db::owner_questions::standing::{self, ConfirmError};

    #[derive(serde::Deserialize)]
    #[serde(deny_unknown_fields)]
    struct Args {
        target: PermissionTarget,
        authorization: String,
    }
    let target = &args["target"];
    if target["scope"] == "task" && !matches!(target["covers"].as_str(), Some("host" | "computer"))
    {
        let result = json!({
            "error": "INVALID_COVERS: task scope covers host (ask_permission actions) or computer (computer tool calls). Nothing was saved.",
            "next": "A task grant never covers MCP tools/call. For MCP work, save an mcp_tool grant for that one tool; if it would drop a limit the owner gave, save nothing and tell them.",
        });
        return Err(Refusal::text(result.to_string()).logged("rejected INVALID_COVERS"));
    }
    let args = match serde_json::from_value::<Args>(args.clone()) {
        Ok(args) => args,
        Err(_) => {
            return Err(Refusal::text(
                "INVALID_REQUEST: pass target and authorization; task scope requires task, target, kind and covers; routine scope requires routine_id and prompt_revision",
            ));
        }
    };
    let target = args.target.clone();
    match standing::confirm(&state.db, grant.turn_id, args.target, &args.authorization).await {
        Ok(confirmed) => Ok(Done::json(json!({
                "status": if confirmed.active { "approved" } else { "revoked" },
                "target": target,
                "question_id": confirmed.question.id,
                "next": if !confirmed.active {
                    "The owner withdrew this permission. This retry grants nothing; a new explicit owner request is required."
                } else if let PermissionTarget::Task { covers, .. } = target {
                    match covers {
                        Covers::Computer => "Standing permission is recorded for computer tool calls \
                            declaring this task_scope. Host actions and MCP tools/call are not covered. \
                            Declare each effect honestly. Sensitive actions outside this scope still need approval.",
                        Covers::Host => "Standing permission is recorded for host actions \
                            declaring this task_scope; call ask_permission before each one. Computer \
                            tool calls and MCP tools/call are not covered. Sensitive actions outside \
                            this scope still need approval.",
                        Covers::Both => "Standing permission is recorded for host actions and \
                            computer tool calls declaring this task_scope. MCP tools/call is not \
                            covered. Sensitive actions outside this scope still need approval.",
                    }
                } else if let PermissionTarget::Routine { kind, .. } = target {
                    match kind {
                        crate::app::questions::Kind::External => "Standing permission is recorded \
                            for external host actions and computer tool calls in this routine's own \
                            runs only. It does not cover MCP tools, drafted messages, or the bots it \
                            delegates to.",
                        _ => "Standing permission is recorded for destructive actions in this routine's own \
                            runs only. It does not cover drafted messages or the bots it delegates to: a \
                            message is sent without a card only after the owner approves a draft for that \
                            destination always, on its card or in chat (confirm_draft_approval always).",
                    }
                } else {
                    "Standing permission is recorded for this scope. Declare each effect honestly. \
                     Routine reversible work needs no card. Sensitive actions outside this scope still need approval."
                },
            })).logged(format!("standing permission {}", confirmed.question.id))),
        Err(ConfirmError::Request(err)) => Err(err.into()),
        Err(err) => {
            let code = match err {
                ConfirmError::NotAuthorized => "NOT_AUTHORIZED",
                ConfirmError::RoutineChanged => "ROUTINE_CHANGED",
                ConfirmError::AuthorizationUsed => "AUTHORIZATION_USED",
                ConfirmError::NoSkippedCard => "NO_SKIPPED_CARD",
                ConfirmError::CardAnswered => "CARD_ANSWERED",
                ConfirmError::Request(_) => unreachable!(),
            };
            Err(Refusal::coded(code, err))
        }
    }
}

pub(super) fn handoff_schema() -> Value {
    json!({
        "description": "Ask the owner to take over your computer when only they can get past something \
            on screen: a captcha, a 2FA prompt, a login not in the Vault, or a broken page. Pins a Take \
            over bar, shares your current screen, and returns parked: leave the screen as it is, \
            link the shared image and say what you need in your reply, and end the attempt. You \
            continue once they hand it back, decline, or message you.",
        "inputSchema": {
            "type": "object",
            "properties": {
                "reason": { "type": "string", "minLength": 1,
                            "maxLength": crate::db::computer_handoffs::MAX_REASON,
                            "description": "Shown on the bar and beside your screen while the owner works: what is on screen and what you need, e.g. X Chat is blank at x.com/messages." },
            },
            "required": ["reason"],
            "additionalProperties": false,
        },
        "annotations": { "readOnlyHint": false, "destructiveHint": false,
                         "idempotentHint": false, "openWorldHint": false },
    })
}

pub(super) async fn computer_handoff(state: &AppState, grant: &Grant, args: &Value) -> ToolResult {
    use crate::db::computer_handoffs::{self, CreateError};
    let reason = match computer_handoffs::parse_reason(args["reason"].as_str()) {
        Ok(reason) => reason,
        Err(message) => return Err(Refusal::text(format!("INVALID_REQUEST: {message}"))),
    };
    let screen = super::guest_tools::current_screen(state, grant).await;
    match computer_handoffs::create(&state.db, grant.turn_id, &reason).await {
        Ok(handoff) => {
            state.grants.park(grant.turn_id).await;
            const END: &str = "end this attempt now without more computer actions. You \
                continue when the owner hands your computer back, declines, or messages you.";
            let mut result =
                json!({ "status": "pending", "parked": true, "handoff_id": handoff.id });
            let mut log = format!("pending {}", handoff.id);
            let shared = match &screen {
                Some((id, png)) => super::guest_tools::shared(state, grant, *id, png)
                    .await
                    .ok(),
                None => None,
            };
            match shared {
                Some(rel) => {
                    result["next"] = json!(format!(
                        "Show the owner this screen by writing ![screen]({rel}) in your reply, \
                         then {END}"
                    ));
                    log.push_str(&format!(", shared {rel}"));
                    result["shared"] = json!(rel);
                }
                None => result["next"] = json!(format!("Say what you need, then {END}")),
            }
            Ok(Done::json(result).parked(true).logged(log))
        }
        Err(err) => {
            let code = match err {
                CreateError::NotAllowed => "NOT_ALLOWED",
                CreateError::NotRunning => "NOT_RUNNING",
                CreateError::AttemptParked => "ATTEMPT_PARKED",
                CreateError::OwnerInControl => "OWNER_IN_CONTROL",
                CreateError::OwnerAsked => "HANDOFF_PENDING",
                CreateError::Db => "UNAVAILABLE",
            };
            Err(Refusal::coded(code, err))
        }
    }
}

pub(super) fn notice_schema() -> Value {
    use crate::db::owner_notices::{MAX_SUMMARY, MAX_TRIED};
    json!({
        "description": "In a delegated task, flag before your final message that it ends needing the \
            owner: a decision, or a blocker only they can clear. Shows a Needs you card in both \
            chats. Otherwise declare fyi or nothing. Not for what a card asks (ask_owner, \
            ask_permission, request_secret, drafts, computer_handoff) or work the owner already \
            chose for another bot. Calling again rewrites it. Still give the full result.",
        "inputSchema": {
            "type": "object",
            "properties": {
                "kind": { "type": "string", "enum": ["nothing", "fyi", "decision", "blocked"],
                          "description": "decision: waits on the owner's choice, incl. whether to start work you propose. blocked: only they can clear it. fyi: you decided something they'd want to know. nothing: the rest, e.g. routine counts." },
                "summary": { "type": "string", "minLength": 1, "maxLength": MAX_SUMMARY,
                             "description": "Required unless nothing. For the owner: the ask in one or two sentences, e.g. Approve the Romow DM before I send it; for fyi one line under 200 bytes, e.g. Declined MIRAY myself." },
                "tried": { "type": "string", "minLength": 1, "maxLength": MAX_TRIED,
                           "description": "For decision or blocked: what you already tried, e.g. Delegated to Dev; refused, no eligible session." },
            },
            "required": ["kind"],
            "additionalProperties": false,
        },
        "annotations": { "readOnlyHint": false, "destructiveHint": false,
                         "idempotentHint": true, "openWorldHint": false },
    })
}

pub(super) async fn notify_owner(state: &AppState, grant: &Grant, args: &Value) -> ToolResult {
    use crate::db::owner_notices::{self, CreateError, Declaration, Declared};
    let declaration = match Declaration::parse(args) {
        Ok(declaration) => declaration,
        Err(message) => return Err(Refusal::text(format!("INVALID_REQUEST: {message}"))),
    };
    match owner_notices::declare(&state.db, grant.turn_id, &declaration).await {
        Ok(Declared::Ask(notice)) => Ok(Done::json(json!({
            "status": "pending",
            "notice_id": notice.id,
            "next": "The owner sees this card in your chat with them and on the exchange. \
                     Finish the task: your final message still goes back to the bot that \
                     delegated it.",
        }))
        .logged(format!("pending {}", notice.id))),
        Ok(Declared::Quiet(need)) => Ok(Done::json(json!({
            "status": "recorded",
            "kind": need,
            "next": "Now write your final message with the full result.",
        }))
        .logged(format!("declared {}", need.as_str()))),
        Err(err) => {
            let code = match err {
                CreateError::NotDelegated => "NOT_DELEGATED",
                CreateError::NotRunning => "NOT_RUNNING",
                CreateError::AttemptParked => "ATTEMPT_PARKED",
                CreateError::AskPending => "ASK_PENDING",
                CreateError::Db => "UNAVAILABLE",
            };
            Err(Refusal::coded(code, err))
        }
    }
}

pub(super) async fn request_secret(state: &AppState, grant: &Grant, args: &Value) -> ToolResult {
    use crate::db::secret_requests::{self, RequestError, Spec, Status};
    let spec = match Spec::parse(args) {
        Ok(spec) => spec,
        Err(message) => return Err(Refusal::text(format!("INVALID_REQUEST: {message}"))),
    };
    match secret_requests::create(&state.db, grant.turn_id, &spec).await {
        Ok(request) if request.status != Status::Pending => {
            let log = format!("already {:?} {}", request.status, request.id).to_lowercase();
            let result = json!({
                "status": request.status,
                "request_id": request.id,
                "secret": request.name,
                "env": request.env,
                "next": match request.status {
                    Status::Stored => "The owner saved it in the Vault; type it with computer_browser (secret, field) or name it in the secrets argument of computer_run or computer_job_start.",
                    Status::Skipped => "The owner sent a new message instead of answering; continue without it and do not ask again unless they do.",
                    Status::Pending | Status::Cancelled => "The owner declined this request; continue without it and do not ask again unless they do.",
                },
            });
            Ok(Done::json(result).logged(log))
        }
        Ok(request) => {
            state.grants.park(grant.turn_id).await;
            let log = format!("pending {} for {}", request.id, request.name);
            let result = json!({
                "status": "pending",
                "parked": true,
                "request_id": request.id,
                "secret": request.name,
                "env": request.env,
                "next": "Tell the owner briefly what you need and end this attempt now. Do not \
                         wait, poll, or call more tools; the answer arrives in a continuation.",
            });
            Ok(Done::json(result).parked(true).logged(log))
        }
        Err(err) => {
            let code = match err {
                RequestError::NotAllowed => "NOT_ALLOWED",
                RequestError::AttemptParked => "ATTEMPT_PARKED",
                RequestError::BudgetExhausted => "BUDGET_EXHAUSTED",
                RequestError::Conflict => "CONFLICT",
                RequestError::NotRunning => "NOT_RUNNING",
                RequestError::Db => "UNAVAILABLE",
            };
            let log = format!("rejected {code}");
            Err(Refusal::text(format!("{code}: {err}")).logged(log))
        }
    }
}

impl From<RequestError> for Refusal {
    fn from(err: RequestError) -> Self {
        let code = match err {
            RequestError::NotAllowed => "NOT_ALLOWED",
            RequestError::AttemptParked => "ATTEMPT_PARKED",
            RequestError::BudgetExhausted => "BUDGET_EXHAUSTED",
            RequestError::Conflict => "CONFLICT",
            RequestError::NotRunning => "NOT_RUNNING",
            RequestError::Db => "UNAVAILABLE",
        };
        Refusal::coded(code, err)
    }
}

pub(super) async fn ask_owner(state: &AppState, grant: &Grant, args: &Value) -> ToolResult {
    use crate::app::questions::{Spec, Status};
    use crate::db::owner_questions;
    let spec = match Spec::choice(args) {
        Ok(spec) => spec,
        Err(message) => return Err(Refusal::text(format!("INVALID_QUESTION: {message}"))),
    };
    match owner_questions::create(&state.db, grant.turn_id, &spec).await {
        Ok(question) if question.status != Status::Pending => {
            let log = format!("already {} {}", question.status.as_str(), question.id);
            let result = json!({
                "status": question.status,
                "question_id": question.id,
                "answer": question.chosen(),
                "answers": question.selected(),
                "next": match question.status {
                    Status::Answered => "The owner already chose; continue with that choice.",
                    _ => "The owner did not answer this; a newer message of theirs governs. Do not treat it as a choice.",
                },
            });
            Ok(Done::json(result).logged(log))
        }
        Ok(question) => {
            state.grants.park(grant.turn_id).await;
            let log = format!("pending {} {:?}", question.id, question.title);
            let result = json!({
                "status": "pending",
                "parked": true,
                "question_id": question.id,
                "choices": question.choices,
                "multiple": question.multiple,
                "next": "Tell the owner briefly what you are asking and end this attempt now. \
                         Do not wait, poll, or call more tools; their choice arrives in a \
                         continuation.",
            });
            Ok(Done::json(result).parked(true).logged(log))
        }
        Err(err) => Err(err.into()),
    }
}

pub(super) async fn ask_permission(state: &AppState, grant: &Grant, args: &Value) -> ToolResult {
    use crate::app::host_command::names_disk_change;
    use crate::app::questions::{Action, permission_authorization};
    let (spec, authorization) =
        match Spec::permission(args).and_then(|spec| Ok((spec, permission_authorization(args)?))) {
            Ok(parsed) => parsed,
            Err(message) => return Err(Refusal::text(format!("INVALID_REQUEST: {message}"))),
        };
    let Some(Action::Host { host: action, .. }) = spec.approval().map(|a| &a.action) else {
        return Err(Refusal::text("INVALID_REQUEST: action is required"));
    };
    // The owner's words can ask for a task without seeing which disk it
    // erases, so a disk change always needs a card or a saved permission
    // for destructive actions.
    let disk = names_disk_change(action);
    if disk && spec.kind() != crate::app::questions::Kind::Destructive {
        return Err(Refusal::text(
            "INVALID_REQUEST: changing a disk is destructive; ask with kind destructive.",
        ));
    }
    let authorization = authorization.filter(|_| !disk);
    let card = Card::approval(
        "Tell the owner briefly what this will do and why, then end this attempt now. Do not \
         act, wait, poll, or call more tools. The decision arrives in a continuation: approved \
         means exactly this action, once; otherwise do not do it.",
    )
    .quoting(authorization);
    let by = match consult(state, grant, &spec, card).await? {
        Answer::Approved(by) => by,
        Answer::Declined(question) => {
            return Err(
                Refusal::declined(json!({ "status": "denied", "question_id": question,
                "next": "The owner denied this action. Do not do it or an equivalent." }))
                .logged(format!("denied {question} by the owner")),
            );
        }
    };
    // A card is spent from the database by the hook, once.
    if !matches!(by, Approver::Card { .. }) {
        state.grants.approve_host(grant.turn_id, action, by).await;
    }
    let standing = by.standing();
    let (approved_by, said) = match by {
        Approver::Card { .. } => ("card", None),
        Approver::Saved(Standing::Routine) => (
            "routine_permission",
            Some("this routine's saved permission"),
        ),
        Approver::Saved(_) => ("saved_permission", Some("a saved permission")),
        Approver::OwnerMessage => (
            "owner_message",
            Some("the words of their message you quoted"),
        ),
    };
    let act = match standing {
        Some(Standing::Routine) => "Standing permission for destructive actions in this \
            routine's runs applies. Do exactly this host action now, then report what you did."
            .to_owned(),
        Some(Standing::Task) => "Saved permission for this task category, target and effect \
            applies. Do exactly this host action now, then report what you did. Keep future \
            actions within the saved scope and declare their effect honestly."
            .to_owned(),
        _ => "Do exactly this host action now, once, then report what you did.".to_owned(),
    };
    let next = match said {
        Some(said) => format!("{act} No card was shown: tell the owner it was approved by {said}."),
        None => act,
    };
    Ok(
        Done::json(json!({ "status": "approved", "approved_by": approved_by,
                "standing": standing.is_some(), "scope": standing, "next": next }))
        .logged(format!(
            "approved host action by {approved_by}: {:?}",
            spec.context
        )),
    )
}

/// What a gated tool tells the bot while the owner decides, and how it
/// refuses when the request cannot ask.
pub(crate) struct Card<'a> {
    waiting: Waiting<'a>,
    refused: Refused,
    authorization: Option<&'a str>,
}

enum Waiting<'a> {
    /// The approval result, with this guidance as its `next`.
    Approval(String),
    /// A tool's own result for the question ID, logged as `log` and the ID.
    Result {
        value: Box<dyn FnOnce(Uuid) -> Value + Send + 'a>,
        log: &'a str,
    },
}

enum Refused {
    /// Each request error as its own code.
    Coded,
    /// `NOT_ALLOWED` as this refusal, other errors as their own code.
    NotAllowed(Refusal),
    /// Every request error as this refusal.
    Always(Refusal),
}

/// What the bot reads after the owner declines, in the dialect its tool
/// already speaks.
pub(crate) enum Declined<'a> {
    /// `{"status":"denied","question_id","next"}`, logged.
    Status(&'a str),
    /// `{"status":"error","code":"owner_declined","safe_message"}`.
    SafeMessage(&'a str),
    /// An error text, logged.
    Text(String),
    /// This refusal as it is.
    Refusal(Refusal),
}

/// The owner's answer to a card [`consult`] did not refuse.
pub(crate) enum Answer {
    Approved(Approver),
    /// The owner declined the card with this question ID.
    Declined(Uuid),
}

impl<'a> Card<'a> {
    /// The approval result with guidance for while the card waits.
    pub(crate) fn approval(next: impl Into<String>) -> Self {
        Self::new(Waiting::Approval(next.into()))
    }

    /// The tool's own waiting result for the question ID, logged as `log`
    /// and the ID.
    pub(crate) fn waiting(value: impl FnOnce(Uuid) -> Value + Send + 'a, log: &'a str) -> Self {
        Self::new(Waiting::Result {
            value: Box::new(value),
            log,
        })
    }

    fn new(waiting: Waiting<'a>) -> Self {
        Self {
            waiting,
            refused: Refused::Coded,
            authorization: None,
        }
    }

    pub(crate) fn not_allowed(mut self, refusal: Refusal) -> Self {
        self.refused = Refused::NotAllowed(refusal);
        self
    }

    pub(crate) fn refused(mut self, refusal: Refusal) -> Self {
        self.refused = Refused::Always(refusal);
        self
    }

    /// Runs a host action the owner's message of this turn asks for in
    /// these words; see [`owner_questions::gate`].
    pub(crate) fn quoting(mut self, authorization: Option<&'a str>) -> Self {
        self.authorization = authorization;
        self
    }
}

/// Asks the owner about `spec` unless an approval or standing grant already
/// covers it, refusing as `declined` says when the owner declines.
pub(crate) async fn ask(
    state: &AppState,
    grant: &Grant,
    spec: &Spec,
    card: Card<'_>,
    declined: Declined<'_>,
) -> Result<Option<Standing>, Refusal> {
    let question = match consult(state, grant, spec, card).await? {
        Answer::Approved(by) => return Ok(by.standing()),
        Answer::Declined(question) => question,
    };
    let log = format!("denied {question} by the owner");
    Err(match declined {
        Declined::Status(next) => {
            Refusal::declined(json!({ "status": "denied", "question_id": question, "next": next }))
                .logged(log)
        }
        Declined::SafeMessage(message) => Refusal::declined(
            json!({"status": "error", "code": "owner_declined", "safe_message": message}),
        ),
        Declined::Text(message) => Refusal::text(message).logged(log),
        Declined::Refusal(refusal) => refusal,
    })
}

/// Asks the owner about `spec` unless an approval or standing grant already
/// covers it, for a tool that handles a decline itself. A card still waiting
/// parks the turn and refuses with the card's waiting result.
pub(crate) async fn consult(
    state: &AppState,
    grant: &Grant,
    spec: &Spec,
    card: Card<'_>,
) -> Result<Answer, Refusal> {
    let gate = owner_questions::gate(&state.db, grant.turn_id, spec, card.authorization).await;
    let question = match (gate, card.refused) {
        (Ok(Gate::Run { by }), _) => return Ok(Answer::Approved(by)),
        (Ok(Gate::Denied(question)), _) => return Ok(Answer::Declined(question.id)),
        (Ok(Gate::Pending(question)), _) => question,
        (Err(_), Refused::Always(refusal))
        | (Err(RequestError::NotAllowed), Refused::NotAllowed(refusal)) => return Err(refusal),
        (Err(err), _) => return Err(err.into()),
    };
    state.grants.park(grant.turn_id).await;
    Err(match card.waiting {
        Waiting::Approval(next) => Refusal::parked(json!({ "status": "pending", "parked": true,
            "question_id": question.id, "kind": question.kind, "next": next }))
        .logged(format!("awaiting approval {}", question.id)),
        Waiting::Result { value, log } => {
            Refusal::parked(value(question.id)).logged(format!("{log} {}", question.id))
        }
    })
}
