//! A bot's question to the owner, answered by choosing one option in the
//! conversation.
//!
//! Three kinds share one lifecycle. A `choice` asks the owner to pick one
//! or several of up to five options. A `destructive` or `external` question asks the
//! owner to approve one action: either a computer tool call, bound to its
//! exact arguments by `action_hash` and consumed by exactly one later call
//! with the same arguments, or a host action the bot described with
//! `ask_permission`. The attempt that asks must end; its turn waits and
//! continues once the owner answers. A newer owner message marks a pending
//! question `skipped` (it was not permission); any other end of the turn
//! marks it `cancelled` (a trigger).
//!
//! Actions may be allowed in advance, chosen on a card, typed as the whole
//! reply to the one card asked since the owner's last message (see
//! [`answer_typed`]), or explicitly
//! authorized in owner chat. The broad bot grant covers destructive actions
//! in the bot's own requests but never a routine run; host action cards no
//! longer offer it. "Always allow for this routine" covers one effect in runs
//! of that one routine admitted with its current prompt revision; editing
//! the prompt ends it. Its external grant covers only host actions and
//! computer tool calls. A tool grant covers one MCP tool and effect, or one
//! computer tool's external calls without a task scope, and a task grant one
//! declared task, target, and effect of host actions and computer tool
//! calls. Tool and task grants apply in the bot's owner requests, in tasks
//! delegated to the bot for an owner request or a routine run, whose cards
//! offer no other grant, and in scheduled runs of the bot's routines. Which
//! scope a card offers and which grant applies come from the turn's source
//! in the database; a task grant matches the declared task and target
//! exactly and never interprets the action.

use std::collections::HashMap;

use chrono::{DateTime, Utc};
use else_wire::questions as wire;
use sqlx::types::Json;
use sqlx::{SqliteConnection, SqlitePool};
use uuid::Uuid;

use super::events;
use super::turns::{self, Caller};

pub mod standing;
mod uses;

pub use uses::{RanAction, Use, UseOutcome, ran_before, ran_in_task, record_use, track_use};
use uses::{consume, mark_completed_in};

use crate::app::providers::Origin;
use crate::app::questions::{
    APPROVE, APPROVE_FOREVER, APPROVE_ROUTINE, APPROVE_RULES, APPROVE_TASK, APPROVE_TOOL, Action,
    Answer, Ask, Choice, DESTRUCTIVE_SCOPE, Kind, MAX_PER_TURN, Outcome, PermissionTarget,
    RuleUpdateApproval, Spec, Standing, Status, says_always_allow,
};
use crate::app::rules::{Applied, Edit, Rules};
use crate::db::in_ids;
use crate::grants::policy::GrantReach;

/// A question as shown to the owner and recorded in events.
#[derive(Debug, Clone, PartialEq)]
pub struct QuestionInfo {
    pub id: Uuid,
    pub bot_id: Uuid,
    pub turn_id: Uuid,
    pub kind: Kind,
    pub title: String,
    pub context: Option<String>,
    pub choices: Vec<Choice>,
    pub multiple: bool,
    pub action: Option<crate::app::questions::Action>,
    pub status: Status,
    pub answer: Option<Answer>,
    pub created_at: DateTime<Utc>,
    pub settled_at: Option<DateTime<Utc>>,
    /// What became of the approved tool call once the gate let it run.
    pub used: Option<Use>,
}

impl From<&QuestionInfo> for wire::Question {
    fn from(question: &QuestionInfo) -> Self {
        Self {
            id: question.id,
            bot_id: Some(question.bot_id),
            turn_id: Some(question.turn_id),
            kind: question.kind.into(),
            title: question.title.clone(),
            context: question.context.clone(),
            choices: question.choices.iter().map(Into::into).collect(),
            multiple: question.multiple,
            action: question.action.as_ref().map(Into::into),
            status: question.status.into(),
            answer: question.answer.clone(),
            created_at: Some(question.created_at),
            settled_at: question.settled_at,
            used: question.used.map(Into::into),
        }
    }
}

impl QuestionInfo {
    pub fn is_pending(&self) -> bool {
        self.status == Status::Pending
    }

    pub fn approved(&self) -> bool {
        self.status == Status::Answered
            && matches!(
                self.answer.as_ref().and_then(Answer::single),
                Some(APPROVE)
                    | Some(APPROVE_FOREVER)
                    | Some(APPROVE_ROUTINE)
                    | Some(APPROVE_TOOL)
                    | Some(APPROVE_TASK)
                    | Some(APPROVE_RULES)
            )
    }

    pub fn chosen(&self) -> Option<&Choice> {
        let answer = self.answer.as_ref()?.single()?;
        self.choices.iter().find(|c| c.id == answer)
    }

    pub fn selected(&self) -> Vec<Choice> {
        self.choices
            .iter()
            .filter(|choice| self.answer.as_ref().is_some_and(|a| a.contains(&choice.id)))
            .cloned()
            .collect()
    }
}

type Row = (
    Uuid,
    Uuid,
    Uuid,
    Kind,
    String,
    Option<String>,
    Json<Vec<Choice>>,
    Option<Json<crate::app::questions::Action>>,
    Status,
    Option<String>,
    DateTime<Utc>,
    Option<DateTime<Utc>>,
    bool,
    Option<DateTime<Utc>>,
    Option<UseOutcome>,
);

const COLUMNS: &str = "id, bot_id, turn_id, kind, title, context, choices, action, status, answer, \
                       created_at, settled_at, multiple, used_at, use_outcome";

fn info(
    (
        id,
        bot_id,
        turn_id,
        kind,
        title,
        context,
        choices,
        action,
        status,
        answer,
        created_at,
        settled_at,
        multiple,
        used_at,
        use_outcome,
    ): Row,
) -> Result<QuestionInfo, sqlx::Error> {
    let answer = answer
        .map(|answer| {
            if multiple {
                serde_json::from_str(&answer)
                    .map(Answer::Multiple)
                    .map_err(|err| sqlx::Error::Decode(Box::new(err)))
            } else {
                Ok(Answer::Single(answer))
            }
        })
        .transpose()?;
    Ok(QuestionInfo {
        id,
        bot_id,
        turn_id,
        kind,
        title,
        context,
        choices: choices.0,
        multiple,
        action: action.map(|a| a.0),
        status,
        answer,
        created_at,
        settled_at,
        used: Use::decode(used_at, use_outcome)?,
    })
}

#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum RequestError {
    #[error(
        "only the owner's own conversation or a task delegated for an owner request can ask the owner"
    )]
    NotAllowed,
    #[error("this attempt already asked or delegated; end it and wait for the answer")]
    AttemptParked,
    #[error("this request already asked the owner {MAX_PER_TURN} times")]
    BudgetExhausted,
    #[error("this request already asked that question with other choices")]
    Conflict,
    #[error("the request is no longer running")]
    NotRunning,
    #[error("database error")]
    Db,
}

impl From<sqlx::Error> for RequestError {
    fn from(err: sqlx::Error) -> Self {
        tracing::warn!(error = %err, "owner question failed");
        RequestError::Db
    }
}

pub(crate) async fn insert_for_turn(
    conn: &mut SqliteConnection,
    turn_id: Uuid,
    spec: &Spec,
) -> Result<QuestionInfo, RequestError> {
    let caller = turns::asking_caller(conn, turn_id)
        .await?
        .ok_or(RequestError::NotRunning)?;
    insert(conn, turn_id, &caller, spec).await
}

pub(crate) async fn find_same(
    conn: &mut SqliteConnection,
    turn_id: Uuid,
    spec: &Spec,
) -> Result<Option<QuestionInfo>, sqlx::Error> {
    let row: Option<Row> = match spec.approval() {
        Some(approval) => return find_hash(conn, turn_id, &approval.hash).await,
        None => {
            sqlx::query_as(sqlx::AssertSqlSafe(format!(
                "SELECT {COLUMNS} FROM owner_questions
                 WHERE turn_id = ?1 AND kind = 'choice' AND title = ?2
                   -- The owner's retry asks anew what the failed attempt
                   -- left cancelled.
                   AND NOT (status = 'cancelled' AND attempt <= (
                       SELECT coalesce(retried_attempt, 0) FROM turns WHERE id = ?1))
                 ORDER BY created_at DESC, id DESC LIMIT 1"
            )))
            .bind(turn_id)
            .bind(&spec.title)
            .fetch_optional(&mut *conn)
            .await?
        }
    };
    row.map(info).transpose()
}

/// The latest question of `turn_id` bound to the action `hash`.
async fn find_hash(
    conn: &mut SqliteConnection,
    turn_id: Uuid,
    hash: &[u8; 32],
) -> Result<Option<QuestionInfo>, sqlx::Error> {
    let row: Option<Row> = sqlx::query_as(sqlx::AssertSqlSafe(format!(
        "SELECT {COLUMNS} FROM owner_questions WHERE turn_id = ?1 AND action_hash = ?2
         ORDER BY created_at DESC, id DESC LIMIT 1"
    )))
    .bind(turn_id)
    .bind(hash.as_slice())
    .fetch_optional(&mut *conn)
    .await?;
    row.map(info).transpose()
}

async fn insert(
    conn: &mut SqliteConnection,
    turn_id: Uuid,
    caller: &Caller,
    spec: &Spec,
) -> Result<QuestionInfo, RequestError> {
    if !turns::may_ask_owner(conn, turn_id, caller).await? {
        return Err(RequestError::NotAllowed);
    }
    if turns::attempt_parked(conn, turn_id, caller.attempt).await? {
        return Err(RequestError::AttemptParked);
    }
    let total: i64 = sqlx::query_scalar("SELECT count(*) FROM owner_questions WHERE turn_id = ?1")
        .bind(turn_id)
        .fetch_one(&mut *conn)
        .await?;
    if total >= MAX_PER_TURN {
        return Err(RequestError::BudgetExhausted);
    }
    Ok(insert_row(conn, caller.bot_id, turn_id, caller.attempt, spec).await?)
}

async fn insert_row(
    conn: &mut SqliteConnection,
    bot_id: Uuid,
    turn_id: Uuid,
    attempt: i32,
    spec: &Spec,
) -> Result<QuestionInfo, sqlx::Error> {
    let id = Uuid::new_v4();
    let row: Row = sqlx::query_as(sqlx::AssertSqlSafe(format!(
        "INSERT INTO owner_questions (id, bot_id, turn_id, attempt, kind, title, context, choices,
             action, action_hash, multiple)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11) RETURNING {COLUMNS}"
    )))
    .bind(id)
    .bind(bot_id)
    .bind(turn_id)
    .bind(attempt)
    .bind(spec.kind().as_str())
    .bind(&spec.title)
    .bind(&spec.context)
    .bind(Json(spec.choices()))
    .bind(spec.approval().map(|a| Json(&a.action)))
    .bind(spec.approval().map(|a| a.hash.as_slice()))
    .bind(spec.multiple())
    .fetch_one(&mut *conn)
    .await?;
    info(row)
}

/// Record a question from the provider attempt of `turn_id`. Asking the
/// same thing again in this turn returns the earlier question with its
/// current status, so a retried tool call never makes a second card.
pub async fn create(
    pool: &SqlitePool,
    turn_id: Uuid,
    spec: &Spec,
) -> Result<QuestionInfo, RequestError> {
    let mut tx = pool.begin_with("BEGIN IMMEDIATE").await?;
    let caller = turns::asking_caller(&mut tx, turn_id)
        .await?
        .ok_or(RequestError::NotRunning)?;
    if let Some(found) = find_same(&mut tx, turn_id, spec).await? {
        if found.kind != spec.kind()
            || found.choices != spec.choices()
            || found.context != spec.context
            || found.multiple != spec.multiple()
        {
            return Err(RequestError::Conflict);
        }
        return Ok(found);
    }
    let question = insert(&mut tx, turn_id, &caller, spec).await?;
    events::turn_changed(&mut tx, caller.bot_id, turn_id).await?;
    tx.commit().await?;
    Ok(question)
}

/// Whether `bot_id` holds the standing grant for `scope`.
pub async fn has_permission(
    conn: &mut SqliteConnection,
    bot_id: Uuid,
    scope: &str,
) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM bot_permissions WHERE bot_id = ?1 AND scope = ?2)",
    )
    .bind(bot_id)
    .bind(scope)
    .fetch_one(&mut *conn)
    .await
}

#[derive(Debug, Clone, Copy)]
enum Scope {
    Bot,
    /// A routine's own run; `current` while its prompt is the one it ran with.
    Routine {
        current: bool,
    },
    RoutineTask,
}

async fn scope(conn: &mut SqliteConnection, turn_id: Uuid) -> Result<Scope, sqlx::Error> {
    let run: Option<bool> = sqlx::query_scalar(
        "SELECT coalesce(rr.prompt_revision = r.prompt_revision AND r.deleted_at IS NULL, false)
         FROM routine_runs rr JOIN routines r ON r.id = rr.routine_id WHERE rr.turn_id = ?1",
    )
    .bind(turn_id)
    .fetch_optional(&mut *conn)
    .await?;
    Ok(match run {
        Some(current) => Scope::Routine { current },
        None if matches!(
            super::delegations::origin(conn, turn_id).await?,
            Origin::RoutineRun | Origin::WebhookWake
        ) =>
        {
            Scope::RoutineTask
        }
        None => Scope::Bot,
    })
}

/// Whether the routine run `turn_id` holds its routine's grant for `kind`,
/// saved for the prompt revision it ran with.
async fn routine_granted(
    conn: &mut SqliteConnection,
    turn_id: Uuid,
    kind: Kind,
) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM routine_runs rr JOIN routine_grants g
             ON g.routine_id = rr.routine_id AND g.prompt_revision = rr.prompt_revision
             WHERE rr.turn_id = ?1 AND g.kind = ?2)",
    )
    .bind(turn_id)
    .bind(kind.as_str())
    .fetch_one(&mut *conn)
    .await
}

/// Which saved grants `turn_id` may use.
pub(crate) async fn grant_reach(
    conn: &mut SqliteConnection,
    turn_id: Uuid,
) -> Result<GrantReach, sqlx::Error> {
    let owner_chat: Option<bool> = sqlx::query_scalar(
        "SELECT c.kind = 'owner' FROM turns t JOIN conversations c ON c.id = t.conversation_id
         WHERE t.id = ?1",
    )
    .bind(turn_id)
    .fetch_optional(&mut *conn)
    .await?;
    Ok(GrantReach::of(
        super::delegations::origin(conn, turn_id).await?,
        owner_chat.unwrap_or(false),
    ))
}

/// What a gated computer tool call may do now.
#[derive(Debug)]
pub enum Gate {
    /// Run it, approved as `by` says.
    Run { by: Approver },
    /// The owner has not answered yet; the attempt must end.
    Pending(QuestionInfo),
    /// The owner declined this call in this request.
    Denied(QuestionInfo),
}

/// What approved a gated call to run.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Approver {
    /// The owner approved exactly this call on a card, consumed here; with
    /// `saved` when they also saved a permission that covers it.
    Card { saved: Option<Standing> },
    /// A saved permission of this scope covers it; no card was shown.
    Saved(Standing),
    /// The owner's message of this request quotes it; no card was shown.
    OwnerMessage,
}

impl Approver {
    pub fn standing(self) -> Option<Standing> {
        match self {
            Self::Card { saved } => saved,
            Self::Saved(standing) => Some(standing),
            Self::OwnerMessage => None,
        }
    }
}

/// Whether the owner's chat message of `turn_id`, or one the provider took
/// into that turn as a steer, contains `quote`. Only messages in the owner's
/// own chat count: a delegated task's request is another bot's text.
pub(crate) async fn owner_message_quotes(
    conn: &mut SqliteConnection,
    turn_id: Uuid,
    quote: &str,
) -> Result<bool, sqlx::Error> {
    let sources: Vec<String> = sqlx::query_scalar(
        "SELECT i.text FROM turns t JOIN items i ON i.id = t.owner_item_id
         JOIN conversations c ON c.id = t.conversation_id AND c.kind = 'owner'
         WHERE t.id = ?1 AND i.kind = 'user'
         UNION ALL
         SELECT i.text FROM turn_steers s
         JOIN turns t ON t.id = s.turn_id
         JOIN conversations c ON c.id = t.conversation_id AND c.kind = 'owner'
         JOIN items i ON i.id = t.owner_item_id AND i.kind = 'user'
         WHERE s.into_turn_id = ?1 AND s.status = 'delivered'",
    )
    .bind(turn_id)
    .fetch_all(&mut *conn)
    .await?;
    Ok(sources.iter().any(|text| text.contains(quote)))
}

/// Decide a destructive or external action, atomically: a broad grant of
/// the turn's scope runs a destructive call, and a routine's grant for the
/// call's effect runs it in that routine's run; a denial of exactly this
/// action in this request stands; an approval for exactly these arguments
/// is consumed by this one call; a tool or task grant matching the action
/// runs it in an owner request, in work delegated for one, and in a
/// scheduled routine run; otherwise the owner is asked, on a card offering
/// only the grant this turn's scope can receive. A routine run is offered
/// its routine's grant for a host action or computer tool call without a
/// task scope; an owner request offers no standing grant for a host action
/// without one.
///
/// For a host action the bot may say the owner asked for, `authorization`
/// quotes the request's owner message. A quote found in this
/// turn's own owner chat message runs the action without a card, in this
/// request only: it records nothing, offers no standing grant, and never
/// overrides a pending or denied card for the same action. Whether the quote
/// asks for exactly this action is the bot's judgment, as with any host
/// command; the gate enforces only its source and lifetime.
pub async fn gate(
    pool: &SqlitePool,
    turn_id: Uuid,
    spec: &Spec,
    authorization: Option<&str>,
) -> Result<Gate, RequestError> {
    let gate = decide(pool, turn_id, spec, authorization).await?;
    if matches!(gate, Gate::Run { .. }) {
        // Saved before the action runs, so a routine run that acted reports.
        super::routines::report_acted(pool, turn_id).await?;
    }
    Ok(gate)
}

async fn decide(
    pool: &SqlitePool,
    turn_id: Uuid,
    spec: &Spec,
    authorization: Option<&str>,
) -> Result<Gate, RequestError> {
    let mut tx = pool.begin_with("BEGIN IMMEDIATE").await?;
    let caller = turns::asking_caller(&mut tx, turn_id)
        .await?
        .ok_or(RequestError::NotRunning)?;
    let scope = scope(&mut tx, turn_id).await?;
    let reach = grant_reach(&mut tx, turn_id).await?;
    let standing_allowed = spec.approval().is_none_or(|a| a.action.standing_allowed());
    let target = spec
        .approval()
        .and_then(|a| PermissionTarget::for_action(spec.kind(), &a.action))
        .filter(|t| reach.covers(t));
    let mut granted = None;
    if let Some(target) = &target {
        for scope in target.covering_scopes() {
            if has_permission(&mut tx, caller.bot_id, &scope).await? {
                granted = Some(target.standing());
                break;
            }
        }
    }
    let broad = spec
        .approval()
        .is_none_or(|a| a.action.broad_grants_cover());
    let routine_covers = spec
        .approval()
        .is_some_and(|a| a.action.routine_grant_covers(spec.kind()));
    if standing_allowed && (broad || routine_covers) {
        let standing = match scope {
            Scope::Bot
                if spec.kind() == Kind::Destructive
                    && broad
                    && has_permission(&mut tx, caller.bot_id, DESTRUCTIVE_SCOPE).await? =>
            {
                Some(Standing::Bot)
            }
            Scope::Routine { current: true }
                if routine_covers && routine_granted(&mut tx, turn_id, spec.kind()).await? =>
            {
                Some(Standing::Routine)
            }
            _ => None,
        };
        if let Some(standing) = standing {
            // The card approved with a broad grant still shows that its call ran.
            if let Some(found) = find_same(&mut tx, turn_id, spec).await?
                && found.approved()
                && consume(&mut tx, &found, caller.attempt).await?
            {
                tx.commit().await?;
                return Ok(Gate::Run {
                    by: Approver::Card {
                        saved: Some(standing),
                    },
                });
            }
            return Ok(Gate::Run {
                by: Approver::Saved(standing),
            });
        }
    }
    if let Some(found) = find_same(&mut tx, turn_id, spec).await? {
        match found.status {
            Status::Pending => return Ok(Gate::Pending(found)),
            Status::Answered if found.approved() => {
                if consume(&mut tx, &found, caller.attempt).await? {
                    tx.commit().await?;
                    return Ok(Gate::Run {
                        by: Approver::Card { saved: granted },
                    });
                }
            }
            Status::Answered => return Ok(Gate::Denied(found)),
            Status::Skipped | Status::Cancelled => {}
        }
    }
    if let Some(standing) = granted {
        return Ok(Gate::Run {
            by: Approver::Saved(standing),
        });
    }
    let host = matches!(
        spec.approval().map(|a| &a.action),
        Some(Action::Host { .. })
    );
    if let Some(quote) = authorization.filter(|_| host)
        && matches!(scope, Scope::Bot)
        && caller.owner_conversation
        && owner_message_quotes(&mut tx, turn_id, quote).await?
    {
        if turns::attempt_parked(&mut tx, turn_id, caller.attempt).await? {
            return Err(RequestError::AttemptParked);
        }
        return Ok(Gate::Run {
            by: Approver::OwnerMessage,
        });
    }
    let offer = match (scope, &target) {
        _ if !standing_allowed => None,
        (Scope::Routine { current: true }, Some(PermissionTarget::ComputerTool { .. }) | None)
            if routine_covers =>
        {
            Some(Standing::Routine)
        }
        (_, Some(target)) => Some(target.standing()),
        (Scope::Bot, None) if host => None,
        (Scope::Bot, None) => Some(Standing::Bot),
        _ => None,
    };
    let mut spec = spec.clone();
    if let Ask::Approval { offer: offered, .. } = &mut spec.ask {
        // Work another bot delegated may be offered only a task or tool
        // grant, which its reach already admitted as `target`.
        *offered = offer.filter(|offer| {
            caller.owner_conversation || matches!(offer, Standing::Task | Standing::Tool)
        });
    }
    let question = insert(&mut tx, turn_id, &caller, &spec).await?;
    events::turn_changed(&mut tx, caller.bot_id, turn_id).await?;
    tx.commit().await?;
    Ok(Gate::Pending(question))
}

/// The cards on which the owner approved exactly `command` that were
/// delivered to the running attempt of `turn_id`, oldest first.
pub async fn host_cards_approving(
    pool: &SqlitePool,
    turn_id: Uuid,
    command: &str,
) -> Result<Vec<Uuid>, sqlx::Error> {
    let mut conn = pool.acquire().await?;
    let Some(caller) = turns::asking_caller(&mut conn, turn_id).await? else {
        return Ok(Vec::new());
    };
    let cards: Vec<(Uuid, Json<Action>)> = sqlx::query_as(
        "SELECT id, action FROM owner_questions
         WHERE turn_id = ?1 AND consumed_attempt = ?2
           AND json_type(action, '$.host') = 'text'
           AND answer IN ('approve', 'approve_forever', 'approve_routine', 'approve_tool',
                          'approve_task')
         ORDER BY created_at, id",
    )
    .bind(turn_id)
    .bind(caller.attempt)
    .fetch_all(&mut *conn)
    .await?;
    Ok(cards
        .into_iter()
        .filter_map(|(id, Json(action))| match action {
            Action::Host { host, .. } if crate::app::host_command::approves(&host, command) => {
                Some(id)
            }
            _ => None,
        })
        .collect())
}

/// Every question of these turns, oldest first per turn.
pub async fn for_turns(
    conn: &mut SqliteConnection,
    turn_ids: &[Uuid],
) -> Result<HashMap<Uuid, Vec<QuestionInfo>>, sqlx::Error> {
    let rows: Vec<Row> = sqlx::query_as(sqlx::AssertSqlSafe(format!(
        "SELECT {COLUMNS} FROM owner_questions
         WHERE {}
         ORDER BY created_at, id",
        in_ids("turn_id", "?1")
    )))
    .bind(Json(turn_ids))
    .fetch_all(&mut *conn)
    .await?;
    let rows = rows.into_iter().map(info).collect::<Result<Vec<_>, _>>()?;
    Ok(super::holds::by_turn(rows, |row| row.turn_id))
}

#[derive(Debug, thiserror::Error)]
pub enum SettleError {
    #[error("not found")]
    NotFound,
    #[error("the question was already {}", .0.as_str())]
    Settled(Status),
    #[error("choose one of this question's options")]
    InvalidChoice,
    #[error("The routine task changed or was deleted. Approve once to allow only this action.")]
    RoutineChanged,
    #[error("Sign in to the inbox before approving this connection.")]
    InboxNotConnected,
    #[error(transparent)]
    Db(#[from] sqlx::Error),
}

/// The outcome of submitting an answer to a question.
#[derive(Debug, Clone)]
pub enum AnswerOutcome {
    Settled(Box<Settled>),
    /// A delegated rule card's target section changed while open; nothing was
    /// saved and a replacement pending card now shows the updated diff.
    RuleRefreshed,
    /// A delegated rule card's target section changed while open and no
    /// replacement card could be opened; nothing was saved.
    RuleWithdrawn {
        requeued: bool,
    },
}

/// The result of an owner answer. `changed` is false for a retry of the
/// answer already recorded; nothing was written then.
#[derive(Debug, Clone)]
pub struct Settled {
    pub question: QuestionInfo,
    pub changed: bool,
    /// The waiting turn was queued again as a continuation.
    pub requeued: bool,
}

/// One question by its ID, in any state.
pub async fn get(
    conn: &mut SqliteConnection,
    question_id: Uuid,
) -> Result<Option<QuestionInfo>, sqlx::Error> {
    let row: Option<Row> = sqlx::query_as(sqlx::AssertSqlSafe(format!(
        "SELECT {COLUMNS} FROM owner_questions WHERE id = ?1"
    )))
    .bind(question_id)
    .fetch_optional(&mut *conn)
    .await?;
    row.map(info).transpose()
}

async fn load(
    conn: &mut SqliteConnection,
    bot_id: Uuid,
    question_id: Uuid,
) -> Result<QuestionInfo, SettleError> {
    let row: Option<Row> = sqlx::query_as(sqlx::AssertSqlSafe(format!(
        "SELECT q.{} FROM owner_questions q JOIN bots b ON b.id = q.bot_id
         WHERE q.id = ?1 AND q.bot_id = ?2 AND b.status = 'active'",
        COLUMNS.replace(", ", ", q.")
    )))
    .bind(question_id)
    .bind(bot_id)
    .fetch_optional(&mut *conn)
    .await?;
    Ok(info(row.ok_or(SettleError::NotFound)?)?)
}

/// The owner submits an answer for a pending question and its turn continues
/// once nothing else holds it, atomically. A retry of the same answer
/// changes nothing; any other answer to a settled question is refused, so
/// a stale card can never answer for a newer state.
pub async fn answer(
    pool: &SqlitePool,
    bot_id: Uuid,
    question_id: Uuid,
    answer: &Answer,
) -> Result<AnswerOutcome, SettleError> {
    let mut tx = pool.begin_with("BEGIN IMMEDIATE").await?;
    let outcome = answer_in(&mut tx, bot_id, question_id, answer, true).await?;
    let commit = match &outcome {
        AnswerOutcome::Settled(settled) => settled.changed,
        AnswerOutcome::RuleRefreshed | AnswerOutcome::RuleWithdrawn { .. } => true,
    };
    if commit {
        tx.commit().await?;
    }
    Ok(outcome)
}

/// The owner's message of turn `message`, when it says only to always
/// allow (see [`says_always_allow`]), answers the card it replies to with
/// that card's Always choice, so the grant saved is exactly the card's. It
/// replies to a card only when exactly one approval card of `bot_id` is
/// pending that was asked after the owner's previous message (of the joined
/// turn `joined`, when the message joins one). A bot-wide destructive grant
/// still needs a click. Returns the answered card; otherwise it answers
/// nothing, and the message skips cards as usual. It runs in the
/// transaction that accepts the message, so every pending card and every
/// other owner message was there before it; their millisecond stamps may
/// tie with the message's, so only the previous message bounds the cards.
pub(crate) async fn answer_typed(
    conn: &mut SqliteConnection,
    bot_id: Uuid,
    message: Uuid,
    joined: Option<Uuid>,
    text: &str,
) -> Result<Option<Settled>, sqlx::Error> {
    if !says_always_allow(text) {
        return Ok(None);
    }
    let rows: Vec<Row> = sqlx::query_as(sqlx::AssertSqlSafe(format!(
        "SELECT {COLUMNS} FROM owner_questions q
         WHERE q.bot_id = ?1 AND q.status = 'pending' AND q.kind <> 'choice'
           AND (?2 IS NULL OR q.turn_id = ?2)
           AND q.created_at > coalesce((
               SELECT max(t.created_at) FROM turns t
               JOIN conversations c ON c.id = t.conversation_id AND c.kind = 'owner'
               JOIN items i ON i.id = t.owner_item_id AND i.kind = 'user' AND NOT i.hidden
               WHERE c.bot_id = ?1 AND t.id <> ?3), '')"
    )))
    .bind(bot_id)
    .bind(joined)
    .bind(message)
    .fetch_all(&mut *conn)
    .await?;
    let Ok([row]) = <[Row; 1]>::try_from(rows) else {
        return Ok(None);
    };
    let question = info(row)?;
    let Some(choice) = question
        .choices
        .iter()
        .find(|c| TYPED_CHOICES.contains(&c.id.as_str()))
    else {
        return Ok(None);
    };
    let settled = match answer_in(
        conn,
        bot_id,
        question.id,
        &Answer::Single(choice.id.clone()),
        false,
    )
    .await
    {
        Ok(AnswerOutcome::Settled(settled)) => *settled,
        Ok(AnswerOutcome::RuleRefreshed | AnswerOutcome::RuleWithdrawn { .. }) => return Ok(None),
        Err(SettleError::Db(err)) => return Err(err),
        Err(_) => return Ok(None),
    };
    sqlx::query("UPDATE owner_questions SET typed_turn_id = ?2 WHERE id = ?1")
        .bind(question.id)
        .bind(message)
        .execute(&mut *conn)
        .await?;
    Ok(Some(settled))
}

/// The owner sent a new message instead of answering: skip the pending
/// questions of turn `turn_id`, which continues once nothing else holds it.
pub(crate) async fn skip_pending_of(
    conn: &mut SqliteConnection,
    turn_id: Uuid,
) -> Result<(), sqlx::Error> {
    let skipped: Vec<Uuid> = sqlx::query_scalar(
        "UPDATE owner_questions SET status = 'skipped',
             settled_at = strftime('%Y-%m-%dT%H:%M:%f+00:00', 'now')
         WHERE turn_id = ?1 AND status = 'pending' RETURNING bot_id",
    )
    .bind(turn_id)
    .fetch_all(&mut *conn)
    .await?;
    if let Some(&bot_id) = skipped.first() {
        turns::lifecycle::continue_waiting(&mut *conn, turn_id).await?;
        events::turn_changed(&mut *conn, bot_id, turn_id).await?;
    }
    Ok(())
}

/// The Always choices a typed reply may pick: every one but the bot-wide
/// destructive grant.
const TYPED_CHOICES: [&str; 4] = [APPROVE_ROUTINE, APPROVE_TOOL, APPROVE_TASK, APPROVE_RULES];

enum RuleSettlement {
    Saved(i64),
    Refreshed,
    Withdrawn { requeued: bool },
}

async fn settle_rule_update(
    tx: &mut SqliteConnection,
    bot_id: Uuid,
    question: &QuestionInfo,
    rule_update: &RuleUpdateApproval,
    refresh_stale: bool,
) -> Result<RuleSettlement, SettleError> {
    if super::delegations::origin(&mut *tx, question.turn_id).await? != Origin::OwnerRequest {
        return Err(SettleError::InvalidChoice);
    }
    let (_, markdown) = super::rules::current(&mut *tx, bot_id)
        .await?
        .unwrap_or_default();
    let current_rules = Rules::parse(&markdown);
    let current_sha = current_rules.section_sha256(&rule_update.section);
    let applied = Edit::parse(&rule_update.section, &rule_update.content)
        .and_then(|edit| current_rules.apply(&edit));
    let stale = current_sha != rule_update.base_section_sha256;
    match (stale, applied) {
        (
            false,
            Ok(Applied::Changed {
                rules,
                section,
                change,
                diff,
            }),
        ) => {
            let words = super::rules::format_attributed_words(
                &format!(
                    "Approved by owner (passed on by {}: ",
                    rule_update.from_bot_name
                ),
                &rule_update.relayed_words,
                ")",
            );
            let saved = super::rules::save_applied_in(
                &mut *tx,
                super::rules::AppliedSave {
                    bot_id,
                    turn_id: question.turn_id,
                    rules: &rules,
                    section,
                    change,
                    diff,
                    owner_words: words,
                    author: "owner",
                },
            )
            .await?;
            Ok(RuleSettlement::Saved(saved.version))
        }
        (_, next_applied) => {
            if !refresh_stale {
                return Ok(RuleSettlement::Withdrawn { requeued: false });
            }
            let attempt: Option<i32> = sqlx::query_scalar(
                "UPDATE owner_questions SET status = 'cancelled',
                     delivered_attempt = attempt,
                     settled_at = strftime('%Y-%m-%dT%H:%M:%f+00:00', 'now')
                 WHERE id = ?1 AND status = 'pending' RETURNING attempt",
            )
            .bind(question.id)
            .fetch_optional(&mut *tx)
            .await?;
            let Some(attempt) = attempt else {
                return Err(SettleError::Settled(Status::Cancelled));
            };
            if let Ok(Applied::Changed {
                section,
                change,
                diff,
                ..
            }) = next_applied
            {
                let total: i64 =
                    sqlx::query_scalar("SELECT count(*) FROM owner_questions WHERE turn_id = ?1")
                        .bind(question.turn_id)
                        .fetch_one(&mut *tx)
                        .await?;
                if total < MAX_PER_TURN {
                    let refreshed = Spec::rule_update(RuleUpdateApproval {
                        bot_id: rule_update.bot_id,
                        bot_name: rule_update.bot_name.clone(),
                        from_bot_id: rule_update.from_bot_id,
                        from_bot_name: rule_update.from_bot_name.clone(),
                        section,
                        content: rule_update.content.clone(),
                        change,
                        diff,
                        relayed_words: rule_update.relayed_words.clone(),
                        base_section_sha256: current_sha,
                        saved_version: None,
                    });
                    insert_row(&mut *tx, bot_id, question.turn_id, attempt, &refreshed).await?;
                    events::turn_changed(&mut *tx, bot_id, question.turn_id).await?;
                    return Ok(RuleSettlement::Refreshed);
                }
            }
            let requeued = turns::lifecycle::continue_waiting(&mut *tx, question.turn_id).await?;
            events::turn_changed(&mut *tx, bot_id, question.turn_id).await?;
            Ok(RuleSettlement::Withdrawn { requeued })
        }
    }
}

/// [`answer`] inside the caller's immediate transaction.
async fn answer_in(
    tx: &mut SqliteConnection,
    bot_id: Uuid,
    question_id: Uuid,
    answer: &Answer,
    refresh_stale: bool,
) -> Result<AnswerOutcome, SettleError> {
    let question = load(&mut *tx, bot_id, question_id).await?;
    let answer = match (question.multiple, answer) {
        (false, Answer::Single(id)) if question.choices.iter().any(|c| c.id == *id) => {
            Answer::Single(id.clone())
        }
        (true, Answer::Multiple(ids))
            if !ids.is_empty()
                && ids.len() <= question.choices.len()
                && ids
                    .iter()
                    .all(|id| question.choices.iter().any(|c| c.id == *id)) =>
        {
            let ordered: Vec<String> = question
                .choices
                .iter()
                .filter(|c| ids.contains(&c.id))
                .map(|c| c.id.clone())
                .collect();
            if ordered.len() != ids.len() {
                return Err(SettleError::InvalidChoice);
            }
            Answer::Multiple(ordered)
        }
        _ => return Err(SettleError::InvalidChoice),
    };
    if question.status != Status::Pending {
        if question.status == Status::Answered && question.answer.as_ref() == Some(&answer) {
            return Ok(AnswerOutcome::Settled(Box::new(Settled {
                question,
                changed: false,
                requeued: false,
            })));
        }
        return Err(SettleError::Settled(question.status));
    }
    let choice = answer.single();
    let standing = match choice {
        Some(APPROVE_TOOL) => Some(Standing::Tool),
        Some(APPROVE_TASK) => Some(Standing::Task),
        Some(APPROVE_RULES) => Some(Standing::Rules),
        _ => None,
    };
    let granted_scope = match standing {
        Some(Standing::Rules) => {
            if super::delegations::origin(&mut *tx, question.turn_id).await? != Origin::OwnerRequest
            {
                return Err(SettleError::InvalidChoice);
            }
            Some(
                question
                    .action
                    .as_ref()
                    .and_then(|a| PermissionTarget::for_action(question.kind, a))
                    .filter(|target| target.standing() == Standing::Rules)
                    .and_then(|target| target.bot_scope())
                    .ok_or(SettleError::InvalidChoice)?,
            )
        }
        Some(standing) => {
            let reach = grant_reach(&mut *tx, question.turn_id).await?;
            Some(
                question
                    .action
                    .as_ref()
                    .and_then(|a| PermissionTarget::for_action(question.kind, a))
                    .filter(|target| target.standing() == standing && reach.covers(target))
                    .and_then(|target| target.bot_scope())
                    .ok_or(SettleError::InvalidChoice)?,
            )
        }
        None => None,
    };
    match (choice, scope(&mut *tx, question.turn_id).await?) {
        (Some(APPROVE_ROUTINE), Scope::Routine { current: true }) => {}
        (Some(APPROVE_ROUTINE), _) => return Err(SettleError::RoutineChanged),
        (Some(APPROVE_FOREVER), Scope::Bot) if question.kind == Kind::Destructive => {}
        (Some(APPROVE_FOREVER), _) => return Err(SettleError::InvalidChoice),
        _ => {}
    }
    // An inbox card approves only the requested address, or, for a browser
    // sign-in, an account of its provider connected since it was asked:
    // Google may authorize a different mailbox than the bot named. A card
    // that takes a password names its mailbox exactly. An account whose
    // server rejects its saved password, or whose OAuth grant expired, does
    // not count until the owner replaces it. The asking bot then wakes on that inbox's new mail.
    if choice == Some(APPROVE)
        && let Some(Action::EmailConnection { email_connection }) = &question.action
    {
        let connected: Vec<(Uuid, bool)> = sqlx::query_as(
            "SELECT id, lower(json_extract(config, '$.address')) = ?1 FROM connector_accounts
             WHERE state <> 'removed' AND health NOT IN (?4, ?6)
                AND (lower(json_extract(config, '$.address')) = ?1
                     OR (?5 AND json_extract(config, '$.provider') = ?3
                         AND created_at >= (SELECT created_at FROM owner_questions WHERE id = ?2)))",
        )
        .bind(email_connection.address.to_lowercase())
        .bind(question.id)
        .bind(
            serde_json::to_value(email_connection.provider)
                .map_err(|err| sqlx::Error::Encode(Box::new(err)))?
                .as_str()
                .unwrap_or_default()
                .to_owned(),
        )
        .bind(crate::connectors::types::AUTHENTICATION_FAILED)
        .bind(matches!(
            email_connection.provider.card_sign_in(),
            Some(crate::connectors::types::CardSignIn::Browser(_))
        ))
        .bind(crate::connectors::types::REAUTHENTICATION_REQUIRED)
        .fetch_all(&mut *tx)
        .await?;
        if connected.is_empty() {
            return Err(SettleError::InboxNotConnected);
        }
        // Wake only on an inbox this card surely connected: the requested
        // address, or the one account of its provider connected since.
        let account = match connected.iter().find(|(_, exact)| *exact) {
            Some((id, _)) => Some(*id),
            None if connected.len() == 1 => Some(connected[0].0),
            None => None,
        };
        if let Some(account_id) = account {
            use crate::connectors::store::{StoreError, wake_if_readable_in};
            match wake_if_readable_in(&mut *tx, account_id, bot_id).await {
                Ok(_) => {}
                Err(StoreError::Db(error)) => return Err(error.into()),
                Err(error) => {
                    tracing::warn!(%account_id, %bot_id, %error, "inbox connected without wake-ups");
                }
            }
        }
    }
    let mut saved_rule_version: Option<i64> = None;
    if matches!(choice, Some(APPROVE) | Some(APPROVE_RULES))
        && let Some(Action::RuleUpdate { rule_update }) = &question.action
    {
        match settle_rule_update(&mut *tx, bot_id, &question, rule_update, refresh_stale).await? {
            RuleSettlement::Saved(version) => saved_rule_version = Some(version),
            RuleSettlement::Refreshed => return Ok(AnswerOutcome::RuleRefreshed),
            RuleSettlement::Withdrawn { requeued } => {
                return Ok(AnswerOutcome::RuleWithdrawn { requeued });
            }
        }
    }
    let answer_value = match &answer {
        Answer::Single(id) => id.clone(),
        Answer::Multiple(ids) => {
            serde_json::to_string(ids).map_err(|err| sqlx::Error::Encode(Box::new(err)))?
        }
    };
    let mut row: Row = if let Some(version) = saved_rule_version {
        sqlx::query_as(sqlx::AssertSqlSafe(format!(
            "UPDATE owner_questions SET status = 'answered', answer = ?2,
                 action = json_set(action, '$.rule_update.saved_version', ?3),
                 settled_at = strftime('%Y-%m-%dT%H:%M:%f+00:00', 'now')
             WHERE id = ?1 AND status = 'pending' RETURNING {COLUMNS}"
        )))
        .bind(question.id)
        .bind(&answer_value)
        .bind(version)
        .fetch_optional(&mut *tx)
        .await?
        .ok_or(SettleError::Settled(Status::Answered))?
    } else {
        sqlx::query_as(sqlx::AssertSqlSafe(format!(
            "UPDATE owner_questions SET status = 'answered', answer = ?2,
                 settled_at = strftime('%Y-%m-%dT%H:%M:%f+00:00', 'now')
             WHERE id = ?1 AND status = 'pending' RETURNING {COLUMNS}"
        )))
        .bind(question.id)
        .bind(&answer_value)
        .fetch_optional(&mut *tx)
        .await?
        .ok_or(SettleError::Settled(Status::Answered))?
    };
    if saved_rule_version.is_some() {
        mark_completed_in(&mut *tx, question.id).await?;
        row = sqlx::query_as(sqlx::AssertSqlSafe(format!(
            "SELECT {COLUMNS} FROM owner_questions WHERE id = ?1"
        )))
        .bind(question.id)
        .fetch_one(&mut *tx)
        .await?;
    }
    if question.kind == Kind::Destructive && choice == Some(APPROVE_FOREVER) {
        sqlx::query(
            "INSERT INTO bot_permissions (bot_id, scope, question_id) VALUES (?1, ?2, ?3)
             ON CONFLICT (bot_id, scope) DO NOTHING",
        )
        .bind(bot_id)
        .bind(DESTRUCTIVE_SCOPE)
        .bind(question.id)
        .execute(&mut *tx)
        .await?;
    }
    if let Some(scope) = granted_scope {
        sqlx::query(
            "INSERT INTO bot_permissions (bot_id, scope, question_id) VALUES (?1, ?2, ?3)
             ON CONFLICT (bot_id, scope) DO NOTHING",
        )
        .bind(bot_id)
        .bind(scope)
        .bind(question.id)
        .execute(&mut *tx)
        .await?;
    }
    if choice == Some(APPROVE_ROUTINE) {
        sqlx::query(
            "INSERT INTO routine_grants (routine_id, kind, prompt_revision, question_id)
             SELECT r.id, ?4, r.prompt_revision, ?2
             FROM routine_runs rr JOIN routines r ON r.id = rr.routine_id
             WHERE rr.turn_id = ?1 AND r.bot_id = ?3 AND r.deleted_at IS NULL
               AND rr.prompt_revision = r.prompt_revision
             ON CONFLICT (routine_id, kind) DO UPDATE SET prompt_revision = excluded.prompt_revision,
                 question_id = excluded.question_id, granted_at = excluded.granted_at",
        )
        .bind(question.turn_id)
        .bind(question.id)
        .bind(bot_id)
        .bind(question.kind.as_str())
        .execute(&mut *tx)
        .await?;
    }
    let requeued = turns::lifecycle::continue_waiting(&mut *tx, question.turn_id).await?;
    events::turn_changed(&mut *tx, bot_id, question.turn_id).await?;
    Ok(AnswerOutcome::Settled(Box::new(Settled {
        question: info(row)?,
        changed: true,
        requeued,
    })))
}

/// Answers of a turn's questions not yet given to an attempt.
pub async fn undelivered(
    conn: &mut SqliteConnection,
    turn_id: Uuid,
) -> Result<Vec<Outcome>, sqlx::Error> {
    let rows: Vec<Row> = sqlx::query_as(sqlx::AssertSqlSafe(format!(
        "SELECT {COLUMNS} FROM owner_questions
         WHERE turn_id = ?1 AND delivered_attempt IS NULL AND status <> 'pending'
         ORDER BY created_at, id"
    )))
    .bind(turn_id)
    .fetch_all(&mut *conn)
    .await?;
    rows.into_iter()
        .map(|row| {
            let q = info(row)?;
            Ok(Outcome {
                answers: q.selected(),
                id: q.id,
                kind: q.kind,
                title: q.title,
                action: q.action,
                status: q.status,
            })
        })
        .collect()
}

/// Record that `attempt` received these answers.
pub async fn mark_delivered(
    conn: &mut SqliteConnection,
    turn_id: Uuid,
    attempt: i32,
    ids: &[Uuid],
) -> Result<(), sqlx::Error> {
    sqlx::query(sqlx::AssertSqlSafe(format!(
        "UPDATE owner_questions SET delivered_attempt = ?3,
             consumed_attempt = CASE WHEN json_type(action, '$.host') = 'text'
                 AND answer IN ('approve', 'approve_forever', 'approve_routine', 'approve_task')
                 THEN ?3 ELSE consumed_attempt END
         WHERE turn_id = ?1 AND delivered_attempt IS NULL
           AND {}",
        in_ids("id", "?2")
    )))
    .bind(turn_id)
    .bind(Json(ids))
    .bind(attempt)
    .execute(&mut *conn)
    .await?;
    Ok(())
}

/// A standing grant the owner gave a bot.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Permission {
    pub scope: String,
    pub granted_at: DateTime<Utc>,
    pub question_id: Option<Uuid>,
    pub target: Option<PermissionTarget>,
}

pub async fn permissions(pool: &SqlitePool, bot_id: Uuid) -> Result<Vec<Permission>, sqlx::Error> {
    type PermissionRow = (
        String,
        DateTime<Utc>,
        Option<Uuid>,
        Option<Json<crate::app::questions::Action>>,
        Option<Kind>,
    );
    let rows: Vec<PermissionRow> = sqlx::query_as(
        "SELECT p.scope, p.granted_at, p.question_id, q.action, q.kind
         FROM bot_permissions p LEFT JOIN owner_questions q ON q.id = p.question_id
         WHERE p.bot_id = ?1 ORDER BY p.scope",
    )
    .bind(bot_id)
    .fetch_all(pool)
    .await?;
    Ok(rows
        .into_iter()
        .map(
            |(scope, granted_at, question_id, action, kind)| Permission {
                scope,
                granted_at,
                question_id,
                target: action.and_then(|action| match action.0 {
                    crate::app::questions::Action::Permission { permission } => Some(permission),
                    action => kind.and_then(|kind| PermissionTarget::for_action(kind, &action)),
                }),
            },
        )
        .collect())
}

impl From<&Permission> for wire::Permission {
    fn from(grant: &Permission) -> Self {
        Self {
            scope: grant.scope.clone(),
            granted_at: grant.granted_at,
            question_id: grant.question_id,
            target: grant.target.as_ref().map(Into::into),
        }
    }
}

/// Withdraw a standing grant. False when the bot did not hold it.
pub async fn revoke_permission(
    pool: &SqlitePool,
    bot_id: Uuid,
    scope: &str,
) -> Result<bool, sqlx::Error> {
    let removed = sqlx::query("DELETE FROM bot_permissions WHERE bot_id = ?1 AND scope = ?2")
        .bind(bot_id)
        .bind(scope)
        .execute(pool)
        .await?
        .rows_affected();
    Ok(removed == 1)
}

/// The owner's standing approval of one effect for one routine.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RoutineGrant {
    pub routine_id: Uuid,
    pub kind: Kind,
    pub granted_at: DateTime<Utc>,
    pub question_id: Uuid,
}

impl From<&RoutineGrant> for wire::RoutineGrant {
    fn from(grant: &RoutineGrant) -> Self {
        Self {
            routine_id: grant.routine_id,
            kind: grant.kind.into(),
            granted_at: grant.granted_at,
            question_id: grant.question_id,
        }
    }
}

/// The routine grants of a bot that still apply: to an existing routine,
/// for its current prompt.
pub async fn routine_grants(
    pool: &SqlitePool,
    bot_id: Uuid,
) -> Result<Vec<RoutineGrant>, sqlx::Error> {
    let rows: Vec<(Uuid, Kind, DateTime<Utc>, Uuid)> = sqlx::query_as(
        "SELECT g.routine_id, g.kind, g.granted_at, g.question_id
         FROM routine_grants g JOIN routines r ON r.id = g.routine_id
         WHERE r.bot_id = ?1 AND r.deleted_at IS NULL AND g.prompt_revision = r.prompt_revision
         ORDER BY g.granted_at, g.routine_id, g.kind",
    )
    .bind(bot_id)
    .fetch_all(pool)
    .await?;
    Ok(rows
        .into_iter()
        .map(|(routine_id, kind, granted_at, question_id)| RoutineGrant {
            routine_id,
            kind,
            granted_at,
            question_id,
        })
        .collect())
}

/// Withdraw a routine's grant for `kind`, or every grant of the routine
/// when `kind` is `None`. False when it held none.
pub async fn revoke_routine_grant(
    pool: &SqlitePool,
    bot_id: Uuid,
    routine_id: Uuid,
    kind: Option<Kind>,
) -> Result<bool, sqlx::Error> {
    let removed = sqlx::query(
        "DELETE FROM routine_grants WHERE routine_id = ?1 AND (?3 IS NULL OR kind = ?3)
             AND routine_id IN (SELECT id FROM routines WHERE bot_id = ?2)",
    )
    .bind(routine_id)
    .bind(bot_id)
    .bind(kind.map(Kind::as_str))
    .execute(pool)
    .await?
    .rows_affected();
    Ok(removed > 0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn owner_question_choices_read_existing_json() {
        let json = r#"[{"id":"approve","label":"Approve once"},{"id":"deny","label":"Deny"}]"#;
        let choices: Vec<Choice> = serde_json::from_str(json).unwrap();
        let wire: Vec<wire::QuestionChoice> = choices.iter().map(Into::into).collect();
        assert_eq!(
            wire,
            [
                wire::QuestionChoice {
                    id: "approve".into(),
                    label: "Approve once".into()
                },
                wire::QuestionChoice {
                    id: "deny".into(),
                    label: "Deny".into()
                },
            ]
        );
        assert_eq!(serde_json::to_string(&choices).unwrap(), json);
    }
}
