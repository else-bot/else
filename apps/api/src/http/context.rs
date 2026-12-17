//! Offline context for tool-use evals, built without an installation or credentials.

use serde_json::{Value, json};
use uuid::Uuid;

use crate::app::providers::{
    DelegationContext, InstalledMcp, McpMemory, Origin, SkillRead, TurnInput,
};

/// Which representative turn to export.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Turn {
    /// The main bot answering the owner in its own conversation.
    Owner,
    /// [`Turn::Owner`] for a bot that read GitHub's skill and tool index in
    /// earlier conversations.
    McpRead,
    /// A task the main bot delegated to Research for an owner request, at
    /// the depth limit so it cannot delegate.
    DelegatedTask,
    /// A task the main bot delegated to Research during a routine run.
    RoutineTask,
    /// Research woken by new mail in an inbox it watches.
    MailEvent,
    /// A task the main bot delegated to Research during a routine run,
    /// with the owner's answer on a card that run asked.
    AnsweredTask,
    /// A task the main bot delegated to Research for an owner request, one
    /// hop deep, so it may hand part of its work to GitHub.
    HandingTask,
    /// A task the Inbox bot handed on to Research from an incoming email.
    EmailTask,
}

/// A representative turn. Keep schemas on the same path as MCP tools/list.
pub fn export(turn: Turn) -> Value {
    let delegation = match turn {
        Turn::Owner | Turn::McpRead => DelegationContext {
            origin: Origin::OwnerRequest,
            main_bot: true,
            can_create_bot: true,
            registry: vec![
                (Uuid::from_u128(4), "Research".into()),
                (Uuid::from_u128(5), "GitHub".into()),
            ],
            remaining: crate::db::delegations::MAX_CHILDREN,
            ..DelegationContext::default()
        },
        Turn::HandingTask => DelegationContext {
            origin: Origin::OwnerRequest,
            task_depth: 1,
            delegated_by: Some((Uuid::from_u128(1), "Main".into())),
            registry: vec![(Uuid::from_u128(5), "GitHub".into())],
            remaining: crate::db::delegations::MAX_CHILDREN,
            ..DelegationContext::default()
        },
        Turn::DelegatedTask | Turn::RoutineTask | Turn::AnsweredTask => DelegationContext {
            origin: if matches!(turn, Turn::RoutineTask | Turn::AnsweredTask) {
                Origin::RoutineRun
            } else {
                Origin::OwnerRequest
            },
            task_depth: crate::db::delegations::MAX_DEPTH,
            delegated_by: Some((Uuid::from_u128(1), "Main".into())),
            owner_answer: (turn == Turn::AnsweredTask).then(|| {
                crate::app::providers::OwnerAnswer {
                    question: "Apply the lead filter change to Research's Leads routine?".into(),
                    context: Some(
                        "Drop the 14-day trading requirement; the cap is 5 DMs per 24h now.".into(),
                    ),
                    chosen: vec!["Apply it, raise to 20 DMs per 24h".into()],
                    answered_at: chrono::DateTime::from_timestamp(1_794_000_000, 0)
                        .expect("valid timestamp"),
                }
            }),
            ..DelegationContext::default()
        },
        Turn::EmailTask => DelegationContext {
            origin: Origin::ConnectorEvent,
            task_depth: 1,
            delegated_by: Some((Uuid::from_u128(1), "Inbox".into())),
            ..DelegationContext::default()
        },
        Turn::MailEvent => DelegationContext {
            origin: Origin::ConnectorEvent,
            registry: vec![(Uuid::from_u128(5), "Marketing Manager".into())],
            remaining: crate::db::delegations::MAX_CHILDREN,
            ..DelegationContext::default()
        },
    };
    let input = TurnInput {
        bot_id: match turn {
            Turn::Owner | Turn::McpRead => Uuid::from_u128(1),
            Turn::DelegatedTask
            | Turn::RoutineTask
            | Turn::MailEvent
            | Turn::AnsweredTask
            | Turn::HandingTask
            | Turn::EmailTask => Uuid::from_u128(4),
        },
        conversation_id: Uuid::from_u128(2),
        turn_id: Uuid::from_u128(3),
        turn_no: 1,
        bot_name: match turn {
            Turn::Owner | Turn::McpRead => "Main".into(),
            Turn::DelegatedTask
            | Turn::RoutineTask
            | Turn::MailEvent
            | Turn::AnsweredTask
            | Turn::HandingTask
            | Turn::EmailTask => "Research".into(),
        },
        text: "Help me with my tasks.".into(),
        parts: vec![],
        steered: Vec::new(),
        files: vec![],
        profile: None,
        history: vec![],
        session: None,
        tool_grant: None,
        memory: None,
        attempt: 1,
        delegation,
        secrets: vec![],
        questions: vec![],
        standing_permissions: vec![],
        draft_tasks: Vec::new(),
        outgoing_drafts: vec![],
        social_setups: vec![],
        mcp_waits: vec![],
        mcp_waits_in_progress: vec![],
        job_waits: vec![],
        skill_installs: Vec::new(),
        computer_handoffs: Vec::new(),
        computer_control: None,
        host_disk: None,
        ran_actions: Vec::new(),
        earlier_replies: Vec::new(),
        limit_continuation: None,
        skills: None,
        mcps: Some(vec![InstalledMcp {
            id: "github".into(),
            name: "GitHub".into(),
            description: "Repositories, issues, and pull requests.".into(),
            memory: if turn == Turn::McpRead {
                McpMemory {
                    skill: SkillRead::Current,
                    tools: Some(crate::db::mcp_reads::ToolsRead {
                        names: ["get_pull_request", "issue_read", "list_pull_requests"]
                            .map(String::from)
                            .to_vec(),
                        changed: false,
                    }),
                }
            } else {
                McpMemory::default()
            },
        }]),
        handoff: None,
        jobs: vec![],
        run: None,
        // The owner's standing setup, as an email task reads it: its own
        // conversation holds none of the owner's chat.
        rules: (turn == Turn::EmailTask).then(|| {
            "## Newsletters\nWhen Inbox hands you the Proliquid weekly newsletter, post it to \
             the Proliquid Community WhatsApp group once the owner approves the draft.\n"
                .to_owned()
        }),
    };
    let instructions = crate::providers::prompt::instructions(&input, "/eval/project");
    let deferred: Vec<Value> = super::tool_search::deferred()
        .map(|(_, definition)| definition)
        .collect();
    let listed = super::tool_search::listed();
    // What a first turn's packet carries ahead of the message.
    let blocks = crate::providers::context::for_session(&input, None)
        .text
        .unwrap_or_default();
    json!({
        "sizes": {
            "instructions": instructions.len(),
            "listed_tools": serde_json::to_vec(&listed).expect("tool JSON").len(),
            "deferred_tools": serde_json::to_vec(&deferred).expect("tool JSON").len(),
            "context_blocks": blocks.len(),
        },
        "instructions": instructions,
        "listed_tools": listed,
        "deferred_tools": deferred,
        "context_blocks": blocks,
        "server_instructions": super::mcp::SERVER_INSTRUCTIONS,
        "codex_deferred_tools": crate::providers::codex::deferred_tools(),
        "grok_tool_note": crate::providers::grok::tool_note(),
        "parked_next": super::mcp::PARKED_NEXT,
        "parking_tools": crate::app::tools::TOOLS
            .iter()
            .filter(|tool| tool.parks())
            .map(|tool| tool.name)
            .collect::<Vec<_>>(),
        "host_tools": crate::providers::claude_home::HOST_TOOLS,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::tools::{DEFERRED_TOOLS, TOOL_NAMES};
    use std::collections::BTreeSet;

    #[test]
    fn exported_context_is_valid_and_lists_the_allowed_tools() {
        let value: Value = serde_json::from_str(&export(Turn::Owner).to_string()).unwrap();
        assert!(value["instructions"].as_str().unwrap().contains("main bot"));
        for (key, expected) in [
            ("listed_tools", TOOL_NAMES),
            ("deferred_tools", DEFERRED_TOOLS),
        ] {
            let tools = value[key].as_array().unwrap();
            let names: BTreeSet<_> = tools.iter().map(|t| t["name"].as_str().unwrap()).collect();
            assert_eq!(names, expected.iter().copied().collect());
            assert_eq!(tools.len(), expected.len());
            assert!(tools.iter().all(|t| t["inputSchema"].is_object()));
            assert_eq!(
                value["sizes"][key],
                serde_json::to_vec(tools).unwrap().len()
            );
        }
        assert_eq!(
            value["sizes"]["instructions"],
            value["instructions"].as_str().unwrap().len()
        );
        assert_eq!(value, export(Turn::Owner), "export must be deterministic");
    }

    #[test]
    fn a_delegated_task_exports_its_own_instructions_without_a_registry() {
        let value = export(Turn::DelegatedTask);
        let instructions = value["instructions"].as_str().unwrap();
        assert!(instructions.contains("task delegated to you by the bot Main"));
        assert!(
            !value["context_blocks"]
                .as_str()
                .unwrap()
                .contains("bot registry")
        );
        assert_eq!(value["listed_tools"], export(Turn::Owner)["listed_tools"]);
        let routine = export(Turn::RoutineTask);
        let instructions = routine["instructions"].as_str().unwrap();
        assert!(instructions.contains("A routine run started this task"));
        assert!(instructions.contains("draft_message"), "{instructions}");
    }
}
