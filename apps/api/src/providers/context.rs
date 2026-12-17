//! Context a native session keeps until it changes: the bot's rules file,
//! the bot registry, the saved-permission snapshot, the installed shared
//! MCPs, the delegated tasks and MCP jobs still in progress, the installed
//! skills the bot may use, whether the owner still holds its computer, how
//! full the host's disk is, and the approved calls that ran in turns that
//! did not complete. Each block rides in the turn packet only when its
//! content hash differs from the one the session acknowledged, so the
//! system prompt stays byte-identical across turns and the provider's
//! cached prefix survives a new bot, a delegation, or a permission change.

use std::collections::BTreeMap;

use sha2::{Digest, Sha256};

use crate::app::providers::{SessionState, TurnInput};
use crate::providers::prompt;

pub struct Update {
    pub text: Option<String>,
    /// Content hashes the session holds once this turn is accepted.
    pub applied: BTreeMap<String, String>,
}

/// The blocks for this turn, by receipt key. An empty block does not apply
/// to this turn (a webhook wake has no saved-permission snapshot): it is not
/// sent and the session keeps the receipt of the copy it holds.
fn blocks(input: &TurnInput) -> [(&'static str, String); 10] {
    [
        // The bot's rules file, verbatim; a cleared file renders its own block,
        // so a session that held rules learns they are gone.
        (
            "rules",
            input
                .rules
                .as_deref()
                .map(crate::app::rules::prompt_block)
                .unwrap_or_default(),
        ),
        ("registry", prompt::registry_block(input)),
        ("permissions", prompt::permissions_block(input)),
        ("mcps", prompt::mcps_block(input)),
        ("in_progress", prompt::in_progress_block(input)),
        ("mcp_waits", prompt::mcp_waits_in_progress_block(input)),
        ("skills", prompt::skills_block(input)),
        ("computer_control", prompt::computer_control_block(input)),
        (HOST_DISK, prompt::host_disk_block(input)),
        ("ran_actions", prompt::ran_actions_block(input)),
    ]
}

const HOST_DISK: &str = "host_disk";

pub fn for_session(input: &TurnInput, session: Option<&SessionState>) -> Update {
    let mut applied = session.map(|s| s.context.clone()).unwrap_or_default();
    let mut text = String::new();
    for (key, block) in blocks(input) {
        if block.is_empty() {
            continue;
        }
        let hash = hex::encode(&Sha256::digest(block.as_bytes())[..16]);
        if applied.get(key) != Some(&hash) {
            text.push_str(&block);
            applied.insert(key.to_owned(), hash);
        }
    }
    // A host disk with room again sends no block, so a session warned
    // earlier hears that it ended once, and a later warning is sent anew.
    if matches!(
        input.host_disk.as_ref().map(|notice| notice.disk),
        Some(crate::computers::disk::HostDisk::Ok(_))
    ) && applied.remove(HOST_DISK).is_some()
    {
        text.push_str(prompt::HOST_DISK_CLEARED);
    }
    Update {
        text: (!text.is_empty()).then_some(text),
        applied,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::providers::Origin;
    use uuid::Uuid;

    fn input() -> TurnInput {
        let mut input = crate::providers::cli::session::tests::input();
        input.delegation.origin = Origin::OwnerRequest;
        input.delegation.main_bot = true;
        input.delegation.registry = vec![(Uuid::nil(), "Researcher".into())];
        input
    }

    fn session(context: BTreeMap<String, String>) -> SessionState {
        SessionState {
            native_id: "n".into(),
            fingerprint: "f".into(),
            considered_through_turn: 1,
            memory_revision: None,
            default_skills: BTreeMap::new(),
            context,
        }
    }

    #[test]
    fn a_block_is_sent_once_and_again_only_after_it_changes() {
        let mut turn = input();
        let fresh = for_session(&turn, None);
        let text = fresh.text.unwrap();
        assert!(text.contains("Researcher (bot_id 00000000-0000-0000-0000-000000000000)"));
        assert!(text.contains("[else.bot saved permissions]"));

        let held = session(fresh.applied.clone());
        let unchanged = for_session(&turn, Some(&held));
        assert_eq!(unchanged.text, None);
        assert_eq!(unchanged.applied, fresh.applied);

        turn.delegation
            .registry
            .push((Uuid::max(), "Writer".into()));
        let grown = for_session(&turn, Some(&held)).text.unwrap();
        assert!(grown.contains("Writer"));
        assert!(!grown.contains("[else.bot saved permissions]"));
    }

    #[test]
    fn a_block_that_does_not_apply_is_skipped_and_its_receipt_kept() {
        let mut turn = input();
        let held = for_session(&turn, None).applied;
        turn.delegation.origin = Origin::RoutineRun;
        let routine = for_session(&turn, Some(&session(held.clone())));
        assert_eq!(routine.text, None);
        assert_eq!(routine.applied, held);
    }

    #[test]
    fn the_system_prompt_ignores_the_registry_and_the_delegation_budget() {
        let mut turn = input();
        let before = prompt::instructions(&turn, "/p");
        turn.delegation
            .registry
            .push((Uuid::max(), "Writer".into()));
        turn.delegation.remaining = 0;
        assert_eq!(prompt::instructions(&turn, "/p"), before);
        assert!(!before.contains("Researcher"));
    }

    #[test]
    fn a_session_learns_which_delegated_tasks_are_still_in_progress() {
        let mut turn = input();
        let idle = for_session(&turn, None);
        assert!(idle.text.unwrap().contains("[else.bot tasks in progress]"));
        turn.delegation.in_progress = vec![crate::app::providers::DelegationInProgress {
            id: Uuid::from_u128(7),
            target_bot_id: Uuid::from_u128(8),
            target_name: "Growth".into(),
            task: "Check the X Ads funding status".into(),
        }];
        let waiting = for_session(&turn, Some(&session(idle.applied.clone())));
        let text = waiting.text.unwrap();
        assert!(text.contains("bot=\"Growth\""), "{text}");
        assert!(text.contains("Check the X Ads funding status"), "{text}");
        assert!(!text.contains("[else.bot bot registry]"), "{text}");

        turn.delegation.in_progress.clear();
        let done = for_session(&turn, Some(&session(waiting.applied)));
        assert!(done.text.unwrap().contains("None."));

        turn.delegation.task_depth = 1;
        assert!(
            prompt::in_progress_block(&turn).contains("None."),
            "a task that can hand work on learns its own tasks"
        );
        turn.delegation.task_depth = crate::db::delegations::MAX_DEPTH;
        assert!(prompt::in_progress_block(&turn).is_empty());
    }

    #[test]
    fn a_session_learns_which_mcp_jobs_it_still_waits_on() {
        let mut turn = input();
        assert_eq!(prompt::mcp_waits_in_progress_block(&turn), "");
        turn.mcps = Some(vec![]);
        let idle = for_session(&turn, None);
        assert!(
            idle.text
                .unwrap()
                .contains("[else.bot MCP jobs in progress]")
        );
        turn.mcp_waits_in_progress = vec![crate::app::providers::McpWaitInProgress {
            id: Uuid::from_u128(7),
            mcp_id: "t3-code".into(),
            tool: "t3_thread_wait".into(),
            purpose: "Review the PR once the thread finishes.".into(),
            checks: 3,
            checked_at: Some("2026-12-08T12:46:00.000+00:00".into()),
            next_check_at: "2026-12-08T12:51:00.000+00:00".into(),
        }];
        let waiting = for_session(&turn, Some(&session(idle.applied.clone())));
        let text = waiting.text.unwrap();
        assert!(
            text.contains(
                "mcp=\"t3-code\" tool=\"t3_thread_wait\" checks=\"3\" \
                 last_check=\"2026-12-08T12:46:00.000+00:00\" \
                 next_check=\"2026-12-08T12:51:00.000+00:00\""
            ),
            "{text}"
        );
        assert!(
            text.contains("Review the PR once the thread finishes."),
            "{text}"
        );

        turn.mcp_waits_in_progress.clear();
        let done = for_session(&turn, Some(&session(waiting.applied)));
        assert!(done.text.unwrap().contains("None."));
    }

    #[test]
    fn the_installed_mcps_are_listed_when_known() {
        let mut turn = input();
        assert!(!for_session(&turn, None).applied.contains_key("mcps"));
        turn.mcps = Some(vec![crate::app::providers::InstalledMcp {
            id: "github".into(),
            name: "GitHub".into(),
            description: "Issues and pull requests".into(),
            memory: Default::default(),
        }]);
        let text = for_session(&turn, None).text.unwrap();
        assert!(text.contains("- github (GitHub): Issues and pull requests\n"));
        assert!(
            !text.contains("Skill:"),
            "an unread MCP says nothing it read"
        );
    }

    #[test]
    fn the_mcps_block_says_what_the_bot_read_and_is_resent_when_it_changes() {
        use crate::app::providers::{InstalledMcp, McpMemory, SkillRead};
        use crate::db::mcp_reads::ToolsRead;
        let mut turn = input();
        let read = |skill, changed| {
            Some(vec![InstalledMcp {
                id: "github".into(),
                name: "GitHub".into(),
                description: "Issues".into(),
                memory: McpMemory {
                    skill,
                    tools: Some(ToolsRead {
                        names: vec!["issue_read".into(), "list_pull_requests".into()],
                        changed,
                    }),
                },
            }])
        };
        turn.mcps = read(SkillRead::Current, false);
        let first = for_session(&turn, None);
        assert!(first.text.unwrap().contains(
            "- github (GitHub): Issues\n  Skill: read before, unchanged.\n  \
             Tools (skip the tools/list index unless the one you need is missing): \
             issue_read, list_pull_requests\n"
        ));
        let held = session(first.applied);
        assert_eq!(for_session(&turn, Some(&held)).text, None);
        turn.mcps = read(SkillRead::Changed, true);
        assert!(for_session(&turn, Some(&held)).text.unwrap().contains(
            "  Skill: changed since you read it.\n  \
             Tools (changed since you read them; read the tools/list index again): \
             issue_read, list_pull_requests\n"
        ));
    }

    #[test]
    fn a_host_disk_warning_is_sent_while_it_lasts_and_its_end_once() {
        use crate::computers::disk::{DiskUse, HostDisk, HostNotice, Space};
        const GIB: u64 = 1 << 30;
        let mut turn = input();
        let host = |free| {
            HostDisk::of(
                Space {
                    free,
                    total: 400 * GIB,
                },
                10,
            )
        };
        let used = |bot: &str, gib, own| DiskUse {
            bot: bot.into(),
            bytes: gib * GIB,
            own,
        };
        turn.host_disk = Some(HostNotice::new(host(80 * GIB), vec![used("Main", 9, true)]));
        let roomy = for_session(&turn, None);
        assert!(!roomy.text.unwrap().contains("host disk"));
        assert!(!roomy.applied.contains_key(HOST_DISK));

        turn.host_disk = Some(HostNotice::new(
            host(50 * GIB),
            vec![
                used("Writer", 3, false),
                used("Main", 2, true),
                used("Research", 20, false),
                used("Growth", 12, false),
            ],
        ));
        let low = for_session(&turn, Some(&session(roomy.applied)));
        assert_eq!(
            low.text.unwrap(),
            "[else.bot host disk] The server's disk is getting full: 12% of its 400 GB is free, \
             and 10% is kept in reserve. Below the reserve, routines and other background work \
             cannot use computers, and no computer is created or upgraded. The server keeps the \
             space your computer already used, but deleting files you no longer need (package \
             manager caches, build outputs such as target/ and node_modules) lets your computer \
             reuse it instead of taking more. Clean up now, and tell the owner if your computer \
             needs more space. Host space by computer: Research 20 GB, Growth 12 GB, Writer 3 \
             GB, Main 2 GB (yours). This replaces earlier host disk notes.\n\n"
        );
        let warned = session(low.applied);
        assert_eq!(for_session(&turn, Some(&warned)).text, None, "said once");
        turn.host_disk = Some(HostNotice::new(
            HostDisk::of(
                Space {
                    free: 49 * GIB,
                    total: 400 * GIB,
                },
                10,
            ),
            vec![used("Main", 2, true)],
        ));
        let held = session(for_session(&turn, Some(&warned)).applied);
        turn.host_disk = Some(HostNotice::new(
            HostDisk::of(
                Space {
                    free: 48 * GIB,
                    total: 400 * GIB,
                },
                10,
            ),
            vec![DiskUse {
                bytes: 2 * GIB + (1 << 20),
                ..used("Main", 0, true)
            }],
        ));
        assert_eq!(
            for_session(&turn, Some(&held)).text,
            None,
            "a change within a percent or a gigabyte is not sent"
        );

        turn.host_disk = Some(HostNotice::new(host(30 * GIB), vec![]));
        let full = for_session(&turn, Some(&warned)).text.unwrap();
        assert!(
            full.contains("use your computer only to delete files"),
            "{full}"
        );
        assert!(
            full.contains("tell them: The server's disk is almost full (7% free, 10% is kept"),
            "{full}"
        );

        turn.host_disk = Some(HostNotice::new(host(80 * GIB), vec![]));
        let cleared = for_session(&turn, Some(&warned));
        assert_eq!(cleared.text.as_deref(), Some(prompt::HOST_DISK_CLEARED));
        assert!(!cleared.applied.contains_key(HOST_DISK));
        assert_eq!(
            for_session(&turn, Some(&session(cleared.applied))).text,
            None,
            "the end is said once"
        );
    }

    #[test]
    fn rules_are_sent_once_again_when_they_change_and_when_cleared() {
        let mut turn = input();
        turn.rules = Some("## New issue\nSend `fix issue {ID}`.\n".into());
        let first = for_session(&turn, None);
        assert!(
            first
                .text
                .as_deref()
                .unwrap()
                .contains("Send `fix issue {ID}`.")
        );
        let held = session(first.applied);
        assert_eq!(
            for_session(&turn, Some(&held)).text,
            None,
            "unchanged rules stay out"
        );
        turn.rules = Some(String::new());
        let cleared = for_session(&turn, Some(&held)).text.unwrap();
        assert!(cleared.contains("You have no saved rules now."));
    }
}
