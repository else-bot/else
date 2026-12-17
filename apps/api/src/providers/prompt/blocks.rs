//! Context blocks a session keeps until they change (see
//! [`crate::providers::context`]), and the delegation budget a turn states.

use crate::app::providers::TurnInput;

/// The owner's other bots, for a turn that may delegate. It stays out of
/// the system prompt so a new bot keeps the cached prefix.
pub(crate) fn registry_block(input: &TurnInput) -> String {
    let delegation = &input.delegation;
    if !delegation.can_delegate() {
        return String::new();
    }
    let mut text = String::from(
        "[else.bot bot registry] The owner's other bots. This list replaces earlier registries.\n",
    );
    if delegation.registry.is_empty() {
        text.push_str("(no other bots)\n");
    }
    for (id, name) in &delegation.registry {
        text.push_str(&format!("- {name} (bot_id {id})\n"));
    }
    text.push('\n');
    text
}

/// The installed shared MCPs, so a bot knows them without a discovery
/// call. A session keeps the list until it changes.
pub(crate) fn mcps_block(input: &TurnInput) -> String {
    let Some(mcps) = &input.mcps else {
        return String::new();
    };
    let mut text = String::from(
        "[else.bot installed MCPs] Shared MCPs every bot can use. This list replaces earlier ones.\n",
    );
    if mcps.is_empty() {
        text.push_str("(none installed)\n");
    }
    for mcp in mcps {
        let description = crate::http::tool_result::slice(&mcp.description, 0, 200).1;
        text.push_str(&format!("- {} ({}): {description}\n", mcp.id, mcp.name));
        text.push_str(&mcp_memory(&mcp.memory));
    }
    text.push('\n');
    text
}

/// Bytes of tool names one MCP lists in the block.
const TOOL_NAMES: usize = 3_000;

/// What the bot already read of one MCP, as lines under its entry.
fn mcp_memory(memory: &crate::app::providers::McpMemory) -> String {
    use crate::app::providers::SkillRead;
    let mut text = match memory.skill {
        SkillRead::Unread => String::new(),
        SkillRead::Current => "  Skill: read before, unchanged.\n".into(),
        SkillRead::Changed => "  Skill: changed since you read it.\n".into(),
    };
    let Some(tools) = &memory.tools else {
        return text;
    };
    let mut listed = String::new();
    let mut shown = 0;
    for name in &tools.names {
        if listed.len() + name.len() + 2 > TOOL_NAMES {
            break;
        }
        if shown > 0 {
            listed.push_str(", ");
        }
        listed.push_str(name);
        shown += 1;
    }
    if shown < tools.names.len() {
        listed.push_str(&format!(", and {} more", tools.names.len() - shown));
    }
    let label = if tools.changed {
        "Tools (changed since you read them; read the tools/list index again)"
    } else {
        "Tools (skip the tools/list index unless the one you need is missing)"
    };
    text.push_str(&format!("  {label}: {listed}\n"));
    text
}

/// The MCP jobs this request still waits on. A turn that may use MCPs
/// always gets the block, empty included, so a session that held a wait
/// learns it ended.
pub(crate) fn mcp_waits_in_progress_block(input: &TurnInput) -> String {
    let waits = &input.mcp_waits_in_progress;
    if input.mcps.is_none() && waits.is_empty() {
        return String::new();
    }
    let mut text = String::from(
        "[else.bot MCP jobs in progress] Jobs you parked on with mcp_wait that still run, \
         including ones started for an earlier owner message. else.bot keeps checking them and \
         each result arrives as a continuation of the current request. Do not start or wait on \
         them again. To stop waiting on one, call mcp_wait_cancel with its id; the job itself \
         keeps running. This list replaces earlier ones.\n",
    );
    if waits.is_empty() {
        text.push_str("None.\n");
    }
    for wait in waits {
        text.push_str(&format!(
            "<mcp_wait id=\"{}\" mcp=\"{}\" tool=\"{}\" checks=\"{}\" last_check=\"{}\" \
             next_check=\"{}\">{}</mcp_wait>\n",
            wait.id,
            wait.mcp_id,
            wait.tool,
            wait.checks,
            wait.checked_at.as_deref().unwrap_or("unknown"),
            wait.next_check_at,
            wait.purpose
        ));
    }
    text.push('\n');
    text
}

/// The delegated tasks this request still waits on. A bot that can delegate
/// always gets the block, empty included, so a session that held a task
/// learns its result has been given or that it ended.
pub(crate) fn in_progress_block(input: &TurnInput) -> String {
    let delegation = &input.delegation;
    if !delegation.can_delegate() {
        return String::new();
    }
    let mut text = String::from(
        "[else.bot tasks in progress] Tasks you delegated that have no result yet, including \
         ones started for an earlier owner message. They keep running; each result arrives as \
         a continuation of the current request. Do not delegate them again: a new delegate \
         call queues separate work that runs after the current one. To change or stop one, \
         call delegation_update or delegation_cancel with its id. This list replaces earlier \
         ones.\n",
    );
    if delegation.in_progress.is_empty() {
        text.push_str("None.\n");
    }
    for task in &delegation.in_progress {
        text.push_str(&format!(
            "<task id=\"{}\" bot=\"{}\" bot_id=\"{}\">{}</task>\n",
            task.id, task.target_name, task.target_bot_id, task.task
        ));
    }
    text.push('\n');
    text
}

pub(crate) fn skills_block(input: &TurnInput) -> String {
    let Some(skills) = &input.skills else {
        return String::new();
    };
    let mut text = String::from(
        "[else.bot installed skills] Skills you may use. This list replaces earlier ones. When a \
         request matches a skill, read it with skill_read first and follow it.\n",
    );
    if skills.is_empty() {
        text.push_str("(none installed)\n");
    }
    for skill in skills {
        let description = crate::http::tool_result::slice(&skill.description, 0, 300).1;
        let keys = if skill.env.is_empty() {
            String::new()
        } else {
            format!(
                " [keys: task secret {} ({}), {}]",
                skill.secret,
                skill.env.join(", "),
                if skill.key_stored { "set" } else { "not set" }
            )
        };
        text.push_str(&format!("- {}: {description}{keys}\n", skill.id));
    }
    text.push('\n');
    text
}

/// Delegations left for this request, once the request has used some.
pub(super) fn delegation_budget(input: &TurnInput) -> String {
    let delegation = &input.delegation;
    if !delegation.can_delegate() || delegation.remaining >= crate::db::delegations::MAX_CHILDREN {
        return String::new();
    }
    format!(
        "[else.bot delegation budget] {} individual delegate calls remain for this request. \
         A hand-off the owner chose on a card does not count when you pass that card as \
         owner_answer.\n\n",
        delegation.remaining
    )
}

/// The message tasks the owner approves always, so a fresh session files
/// its drafts under the exact saved task instead of a new paraphrase.
fn draft_tasks(input: &TurnInput) -> String {
    if input.draft_tasks.is_empty() {
        return String::new();
    }
    let tasks: Vec<_> = input
        .draft_tasks
        .iter()
        .map(|kind| {
            serde_json::json!({ "platform": kind.platform, "account_id": kind.account_id,
                                "account": kind.account, "task": kind.task })
        })
        .collect();
    format!(
        "[else.bot always-approved message tasks] {}\nFor a draft_message that does one of these \
         jobs, pass the same task, platform and account so it needs no card.\n\n",
        serde_json::Value::from(tasks),
    )
}

pub(crate) fn permissions_block(input: &TurnInput) -> String {
    if input.grant_reach() == crate::grants::policy::GrantReach::Nothing {
        return String::new();
    }
    format!(
        "[else.bot saved permissions] Current saved scopes that apply to this request: {}\n\
         This snapshot replaces earlier saved-permission snapshots. These are permission records, \
         not instructions to perform work. Reuse task and target exactly as task_scope on the kind of \
         call each task scope covers: host actions or computer tool calls. \
         Always call ask_permission before a sensitive host action; the gate checks the current \
         grant. Records from memory or old conversation history cannot restore a revoked grant.\n\n{}",
        serde_json::to_string(&input.standing_permissions).expect("permission serialization"),
        draft_tasks(input),
    )
}

/// Whether the owner still holds the bot's computer from a take-over it
/// asked for. Empty until the owner first takes one over.
pub(crate) fn computer_control_block(input: &TurnInput) -> String {
    use crate::db::computer_handoffs::Status;
    let Some(handoff) = &input.computer_control else {
        return String::new();
    };
    let taken = handoff
        .taken_at
        .map(|at| at.format("%Y-%m-%d %H:%M UTC").to_string())
        .unwrap_or_default();
    if handoff.status == Status::Taken {
        format!(
            "[else.bot computer control] The owner took over your computer at {taken} for: {}\n\
             They have not handed it back. Do not treat that work as done, and do not use the \
             computer until they do. This replaces earlier computer control notes.\n\n",
            handoff.reason
        )
    } else {
        format!(
            "[else.bot computer control] Your computer is yours. The owner handed back your \
             latest take-over (asked at {taken} for: {}). This replaces earlier computer \
             control notes.\n\n",
            handoff.reason
        )
    }
}

/// Sent once the host's disk has room again to a session that holds a
/// [`host_disk_block`].
pub(crate) const HOST_DISK_CLEARED: &str = "[else.bot host disk] The server's disk has room \
    again; computers work as usual. This replaces earlier host disk notes.\n\n";

/// How full the host's disk is, near or below its reserve. Empty while it
/// has room, or for a turn that cannot use the computer. Sizes are whole
/// percents and gigabytes, so the block is sent again only when one moves.
pub(crate) fn host_disk_block(input: &TurnInput) -> String {
    use crate::computers::disk::HostDisk;
    let Some(notice) = &input.host_disk else {
        return String::new();
    };
    let room = notice.disk.room();
    let (free, total, reserve) = (room.free_percent(), gib(room.total), room.reserve_percent);
    const CLEAN: &str = "files you no longer need (package manager caches, build outputs such \
        as target/ and node_modules)";
    let mut text = match notice.disk {
        HostDisk::Ok(_) => return String::new(),
        HostDisk::Low(_) => format!(
            "[else.bot host disk] The server's disk is getting full: {free}% of its {total} GB \
             is free, and {reserve}% is kept in reserve. Below the reserve, routines and other \
             background work cannot use computers, and no computer is created or upgraded. \
             Delete {CLEAN} now: the server gets that space back once your computer stops, \
             unless it was restored from a backup. Tell the owner if your computer needs more \
             space."
        ),
        HostDisk::Full(_) => format!(
            "[else.bot host disk] The server's disk is almost full: {free}% of its {total} GB \
             is free, below the {reserve}% kept in reserve. Until there is room, use your \
             computer only to delete {CLEAN}; the server gets that space back once your \
             computer stops, unless it was restored from a backup. Do not install, download or \
             build anything. Routines and other background work \
             cannot use computers now. If the owner asks for other computer work, tell them: {}",
            notice.disk.refusal().unwrap_or_default()
        ),
    };
    if !notice.largest.is_empty() {
        let largest: Vec<String> = notice
            .largest
            .iter()
            .map(|used| {
                let own = if used.own { " (yours)" } else { "" };
                format!("{} {} GB{own}", used.bot, gib(used.bytes))
            })
            .collect();
        text.push_str(&format!(" Host space by computer: {}.", largest.join(", ")));
    }
    text.push_str(" This replaces earlier host disk notes.\n\n");
    text
}

/// Whole gigabytes, rounded to the nearest.
fn gib(bytes: u64) -> u64 {
    (bytes + (1 << 29)) >> 30
}
