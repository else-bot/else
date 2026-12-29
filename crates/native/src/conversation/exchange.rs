//! How a task between bots reads, as the desktop's exchange blocks say it:
//! where it stands ("Needs you", "Replied", "Working"…), whether it shows
//! open or as one line, the line it wrote for the owner, and why it failed.

use else_client::model::Conversation;
use else_wire::items::{BotReplyStatus, Item, OwnerNeed};
use else_wire::notices::OwnerNoticeStatus;
use else_wire::turns::TurnStatus;

/// Where a task between bots stands, for the owner.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Activity {
    NeedsYou,
    Failed,
    Stopped,
    /// Replied, and the task declared one line for the owner.
    Fyi,
    /// Replied, and the task declared it needs nothing from the owner.
    NothingForYou,
    Replied,
    Received,
    Uncertain,
    Waiting,
    Working,
}

impl Activity {
    /// What the block's end says.
    pub fn label(self) -> &'static str {
        match self {
            Self::NeedsYou => "Needs you",
            Self::Failed => "Failed",
            Self::Stopped => "Stopped",
            Self::Fyi => "FYI",
            Self::NothingForYou => "Nothing for you",
            Self::Replied => "Replied",
            Self::Received => "Task received",
            Self::Uncertain => "Unknown result",
            Self::Waiting => "Waiting",
            Self::Working => "Working",
        }
    }

    /// The task is over, so a missing reply will not arrive.
    pub fn settled(self) -> bool {
        !matches!(
            self,
            Self::Received | Self::Uncertain | Self::Waiting | Self::Working
        )
    }

    /// How the block shows until the owner folds or opens it: open when it
    /// needs the owner, went wrong, or is this bot's own finished reply.
    pub fn opens(self, received: bool) -> bool {
        match self {
            Self::NeedsYou | Self::Failed | Self::Stopped => true,
            Self::Fyi | Self::Replied => received,
            _ => false,
        }
    }
}

/// Where the task behind `item` (a received task or a delegated task's
/// reply) stands.
pub fn activity(item: &Item, conversation: &Conversation) -> Activity {
    let received = item.bot_task.is_some();
    let pending_ask = item.bot_reply.as_ref().is_some_and(|reply| {
        reply
            .asks
            .iter()
            .any(|ask| ask.status == OwnerNoticeStatus::Pending)
    });
    let turn = conversation.turn(item.turn_id);
    let waits_on_owner = turn.is_some_and(|turn| {
        turn.owner_notices
            .iter()
            .any(|notice| notice.status == OwnerNoticeStatus::Pending)
    });
    if pending_ask || (received && waits_on_owner) {
        return Activity::NeedsYou;
    }
    let outcome = match (&item.bot_reply, received) {
        (Some(reply), _) => Some(reply.status.clone()),
        (None, true) => match turn.map(|turn| turn.status) {
            Some(TurnStatus::Failed) => Some(BotReplyStatus::Failed),
            Some(TurnStatus::Interrupted) => Some(BotReplyStatus::Cancelled),
            _ => None,
        },
        (None, false) => None,
    };
    match outcome {
        Some(BotReplyStatus::Failed) => return Activity::Failed,
        Some(BotReplyStatus::Cancelled) => return Activity::Stopped,
        _ => {}
    }
    let task_status = if received {
        turn.map(|turn| turn.status)
    } else {
        None
    };
    if item.bot_reply.is_some() || task_status == Some(TurnStatus::Completed) {
        return match declared(item) {
            Some(OwnerNeed::Fyi(_)) => Activity::Fyi,
            Some(OwnerNeed::Nothing) => Activity::NothingForYou,
            _ => Activity::Replied,
        };
    }
    match task_status {
        None | Some(TurnStatus::Queued) => Activity::Received,
        Some(TurnStatus::Uncertain) => Activity::Uncertain,
        Some(TurnStatus::Waiting) => Activity::Waiting,
        _ => Activity::Working,
    }
}

fn declared(item: &Item) -> Option<OwnerNeed<'_>> {
    match (&item.bot_reply, &item.bot_task) {
        (Some(reply), _) => reply.declared(),
        (None, Some(task)) => task.declared(),
        (None, None) => None,
    }
}

/// The one line the task wrote for the owner, when it declared one.
pub fn owner_line(item: &Item) -> Option<String> {
    match declared(item)? {
        OwnerNeed::Fyi(line) => Some(line.to_owned()),
        _ => None,
    }
}

/// Why a received task failed or stopped, from the turn that ran it: its
/// error's first line.
pub fn turn_reason(item: &Item, conversation: &Conversation) -> Option<String> {
    let message = conversation
        .turn(item.turn_id)?
        .error
        .as_ref()?
        .message
        .clone()?;
    message
        .lines()
        .map(str::trim)
        .find(|line| !line.is_empty())
        .map(str::to_owned)
}

/// This bot's reply to the received task `item`, as one text: what the
/// block previews.
pub fn answer(item: &Item, conversation: &Conversation) -> String {
    // Two receipts in one turn share its answers; the first keeps them.
    let first = conversation
        .task_receipt(item.turn_id)
        .is_some_and(|receipt| receipt.id == item.id);
    if !first {
        return String::new();
    }
    conversation
        .task_answers(item)
        .iter()
        .map(|answer| answer.text.trim())
        .filter(|text| !text.is_empty())
        .collect::<Vec<_>>()
        .join("\n\n")
}
