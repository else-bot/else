//! Runtime task grants: short-lived credentials for one provider task.
//!
//! A grant is an opaque random token whose digest maps to a server-owned
//! record of the bot, conversation, turn, and tool allowlist. Identity comes
//! only from that record: request payloads, native session IDs, or object IDs
//! never select a bot. Grants live in process memory, so an API restart
//! revokes all of them; they also expire, and are revoked when their turn
//! ends or their bot is stopped or deleted. They never authenticate owner
//! routes, and the owner token never authenticates tool routes.

use std::collections::HashMap;
use std::time::{Duration, Instant};

use crate::actor::Actor;
use crate::app::host_command::{Danger, approves};
use crate::db::owner_questions::Approver;

pub mod policy;

use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use sha2::{Digest, Sha256};
use uuid::Uuid;

pub const DEFAULT_TTL: Duration = Duration::from_secs(15 * 60);

/// Tools a grant may call. Only implemented operations exist.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tool {
    /// Read this conversation's own history.
    ReadHistory,
    /// Read the bot's memory and memory the owner shared with it.
    ReadMemory,
    /// Hand a task to another registered bot (a bot's own owner
    /// conversation, never a delegated task).
    Delegate,
    /// Register a new bot in its own conversation for an owner request.
    CreateBot,
    /// Rename a bot or set its model for work rooted in an owner request.
    EditBot,
    /// Use the bot's own computer (commands, jobs, files, browser).
    Computer,
    /// Run long commands on the owner's machine past the turn: only where
    /// the provider gets the host shell too.
    HostJobs,
    /// Ask the owner for credentials (owner conversations only).
    RequestSecret,
    /// Ask the owner a question or for permission (owner conversations only).
    AskOwner,
    /// Draft an email for the owner's approval card and send an approved
    /// one (a connected account's `send_draft` also needs Mail): owner work,
    /// and mail events, whose drafts the owner reviews.
    DraftEmail,
    /// Draft a message or post for the owner's approval card, list the
    /// native chats it may name, and send an approved one through its
    /// connection: owner work, and tasks handed on from email, whose drafts
    /// the owner reviews. Asking, connecting, and other social reads and
    /// actions need their own grants.
    DraftMessage,
    /// Check a host action against the owner's approvals; the gate decides
    /// whether this turn may use a saved grant or show a card.
    AskPermission,
    /// Manage the bot's own routines (work rooted in an owner message,
    /// including a task delegated for one; never a routine run or its tasks).
    Routines,
    /// Edit the bot's own rules file (a turn answering the owner in the
    /// bot's own conversation only).
    Rules,
    /// Discover and use shared MCP packages and installed skills in
    /// host-enabled tasks.
    Mcp,
    /// Install shared MCP packages and skills for an owner request.
    ManageMcp,
    Mail,
    Social,
    /// Read this installation's version and component status.
    Diagnose,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Grant {
    pub bot_id: Uuid,
    pub conversation_id: Uuid,
    pub turn_id: Uuid,
    pub tools: Vec<Tool>,
    /// When set, memory may be read only from these bots (a delegated task
    /// does not inherit its bot's unrelated standing permissions).
    pub memory_scope: Option<Vec<Uuid>>,
    expires_at: Instant,
}

impl Grant {
    pub fn allows(&self, tool: Tool) -> bool {
        self.tools.contains(&tool)
    }

    /// Drafts messages without the social tools: a task handed on from
    /// email, which names only chats its connection already lists and
    /// attaches no files.
    pub fn drafts_only(&self) -> bool {
        self.allows(Tool::DraftMessage) && !self.allows(Tool::Social)
    }

    /// Whether it holds any of `tools`.
    pub fn allows_any(&self, tools: &[Tool]) -> bool {
        tools.iter().any(|tool| self.allows(*tool))
    }
}

#[derive(Default)]
pub struct Grants {
    state: Actor<State>,
}

#[derive(Default)]
struct State {
    by_digest: HashMap<[u8; 32], Grant>,
    parked: std::collections::HashSet<Uuid>,
    /// Host actions approved through `ask_permission` in each running
    /// turn, not yet spent by the host shell hook.
    approved_host: HashMap<Uuid, Vec<(String, Approver)>>,
    /// Cards whose approved host command the hook let run, per turn.
    spent_cards: HashMap<Uuid, std::collections::HashSet<Uuid>>,
}

/// Approved host actions kept per turn; the oldest is dropped past this.
const MAX_APPROVED_HOST: usize = 32;

fn digest(token: &str) -> [u8; 32] {
    Sha256::digest(token.as_bytes()).into()
}

impl Grants {
    /// Issue a grant and return its token. Only the digest is kept.
    pub async fn issue(
        &self,
        bot_id: Uuid,
        conversation_id: Uuid,
        turn_id: Uuid,
        tools: Vec<Tool>,
        ttl: Duration,
    ) -> String {
        self.issue_scoped(bot_id, conversation_id, turn_id, tools, None, ttl)
            .await
    }

    /// Issue a grant whose memory reads are limited to `memory_scope`.
    pub async fn issue_scoped(
        &self,
        bot_id: Uuid,
        conversation_id: Uuid,
        turn_id: Uuid,
        tools: Vec<Tool>,
        memory_scope: Option<Vec<Uuid>>,
        ttl: Duration,
    ) -> String {
        let mut bytes = [0u8; 32];
        getrandom::fill(&mut bytes).expect("system random source");
        let token = format!("tg_{}", URL_SAFE_NO_PAD.encode(bytes));
        let key = digest(&token);
        self.state
            .call(move |state| {
                state.parked.remove(&turn_id);
                state.by_digest.insert(
                    key,
                    Grant {
                        bot_id,
                        conversation_id,
                        turn_id,
                        tools,
                        memory_scope,
                        expires_at: Instant::now() + ttl,
                    },
                );
            })
            .await;
        token
    }

    /// The live grant for a presented token. Expired grants are removed.
    pub async fn resolve(&self, token: &str) -> Option<Grant> {
        let key = digest(token);
        self.state
            .call(move |state| {
                let map = &mut state.by_digest;
                match map.get(&key) {
                    Some(grant) if grant.expires_at > Instant::now() => Some(grant.clone()),
                    Some(_) => {
                        map.remove(&key);
                        None
                    }
                    None => None,
                }
            })
            .await
    }

    /// Whether `grant` is still live: Stop and a finished attempt revoke it.
    pub async fn holds(&self, grant: &Grant) -> bool {
        let grant = grant.clone();
        self.state
            .call(move |state| {
                state
                    .by_digest
                    .values()
                    .any(|live| *live == grant && live.expires_at > Instant::now())
            })
            .await
    }

    /// The attempt of `turn_id` delegated or asked for a secret and must end.
    pub async fn park(&self, turn_id: Uuid) {
        self.state
            .call(move |state| {
                state.parked.insert(turn_id);
            })
            .await;
    }

    pub async fn is_parked(&self, turn_id: Uuid) -> bool {
        self.state
            .call(move |state| state.parked.contains(&turn_id))
            .await
    }

    /// Record that `by` approved this host action in `turn_id`.
    pub async fn approve_host(&self, turn_id: Uuid, action: &str, by: Approver) {
        let action = action.to_owned();
        self.state
            .call(move |state| {
                let approved = state.approved_host.entry(turn_id).or_default();
                if approved.len() == MAX_APPROVED_HOST {
                    approved.remove(0);
                }
                approved.push((action, by));
            })
            .await;
    }

    /// Spend an approval recorded for exactly `command` in `turn_id`, unless
    /// its attempt is parked. A disk change is never covered by the owner's
    /// quoted words alone.
    pub async fn take_host_approval(&self, turn_id: Uuid, command: &str, danger: Danger) -> bool {
        let command = command.to_owned();
        self.state
            .call(move |state| {
                if state.parked.contains(&turn_id) {
                    return false;
                }
                let Some(approved) = state.approved_host.get_mut(&turn_id) else {
                    return false;
                };
                let found = approved.iter().position(|(action, by)| {
                    approves(action, &command)
                        && !(danger == Danger::Disk && *by == Approver::OwnerMessage)
                });
                found.map(|i| approved.remove(i)).is_some()
            })
            .await
    }

    /// Spend the first of these approving cards not yet spent in `turn_id`,
    /// unless its attempt is parked.
    pub async fn spend_card(&self, turn_id: Uuid, cards: Vec<Uuid>) -> bool {
        self.state
            .call(move |state| {
                if state.parked.contains(&turn_id) {
                    return false;
                }
                let spent = state.spent_cards.entry(turn_id).or_default();
                cards.into_iter().any(|card| spent.insert(card))
            })
            .await
    }

    pub async fn revoke_turn(&self, turn_id: Uuid) {
        self.state
            .call(move |state| {
                state.by_digest.retain(|_, grant| grant.turn_id != turn_id);
                state.parked.remove(&turn_id);
                state.approved_host.remove(&turn_id);
                state.spent_cards.remove(&turn_id);
            })
            .await;
    }

    pub async fn revoke_bot(&self, bot_id: Uuid) {
        self.state
            .call(move |state| {
                state.by_digest.retain(|_, grant| grant.bot_id != bot_id);
                let live: std::collections::HashSet<Uuid> = state
                    .by_digest
                    .values()
                    .map(|grant| grant.turn_id)
                    .collect();
                state.approved_host.retain(|turn, _| live.contains(turn));
                state.spent_cards.retain(|turn, _| live.contains(turn));
            })
            .await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn issue_resolve_expire_and_revoke() {
        let grants = Grants::default();
        let (bot, conv, turn) = (Uuid::new_v4(), Uuid::new_v4(), Uuid::new_v4());
        let token = grants
            .issue(bot, conv, turn, vec![Tool::ReadHistory], DEFAULT_TTL)
            .await;
        assert!(token.starts_with("tg_"));
        let grant = grants.resolve(&token).await.unwrap();
        assert_eq!((grant.bot_id, grant.turn_id), (bot, turn));
        assert!(grant.allows(Tool::ReadHistory));
        assert!(grants.resolve("tg_forged").await.is_none());
        grants.revoke_turn(turn).await;
        assert!(grants.resolve(&token).await.is_none());

        let token = grants.issue(bot, conv, turn, vec![], DEFAULT_TTL).await;
        grants.revoke_bot(bot).await;
        assert!(grants.resolve(&token).await.is_none());

        let token = grants.issue(bot, conv, turn, vec![], Duration::ZERO).await;
        assert!(grants.resolve(&token).await.is_none(), "expired");
    }

    #[tokio::test]
    async fn an_approved_host_command_runs_once_and_quotes_never_cover_a_disk() {
        let grants = Grants::default();
        let (turn, other) = (Uuid::new_v4(), Uuid::new_v4());
        let format = "ssh pc sudo mkfs.vfat /dev/sdb1";
        let saved = Approver::Saved(crate::app::questions::Standing::Bot);
        grants
            .approve_host(turn, &format!("```\n{format}\n```"), saved)
            .await;
        assert!(!grants.take_host_approval(other, format, Danger::Disk).await);
        assert!(grants.take_host_approval(turn, format, Danger::Disk).await);
        assert!(
            !grants.take_host_approval(turn, format, Danger::Disk).await,
            "spent"
        );

        grants
            .approve_host(turn, format, Approver::OwnerMessage)
            .await;
        assert!(!grants.take_host_approval(turn, format, Danger::Disk).await);
        let card = Uuid::new_v4();
        assert!(grants.spend_card(turn, vec![card]).await);
        assert!(
            !grants.spend_card(turn, vec![card]).await,
            "a card runs once"
        );
        grants.park(turn).await;
        grants.approve_host(turn, format, saved).await;
        assert!(
            !grants.take_host_approval(turn, format, Danger::Disk).await,
            "parked"
        );
        assert!(
            !grants.spend_card(turn, vec![Uuid::new_v4()]).await,
            "parked"
        );
        grants
            .approve_host(turn, "rm -rf ~/old", Approver::OwnerMessage)
            .await;
        grants.revoke_turn(turn).await;
        assert!(
            !grants
                .take_host_approval(turn, "rm -rf ~/old", Danger::Delete)
                .await
        );
    }
}
