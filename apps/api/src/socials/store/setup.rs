//! A bot's social setup cards: requested by a turn, settled by the owner.

use super::move_state;
use crate::db::in_ids;
use crate::socials::types::*;
use serde::{Deserialize, Serialize};
use sqlx::{SqliteConnection, SqlitePool, types::Json};
use std::collections::HashMap;
use uuid::Uuid;

/// Where a bot's setup card is, as stored in `social_setups.status`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, sqlx::Type)]
#[serde(rename_all = "lowercase")]
#[sqlx(type_name = "text", rename_all = "lowercase")]
pub enum SetupStatus {
    Pending,
    Connected,
    Cancelled,
}

impl From<SetupStatus> for else_wire::socials::SetupStatus {
    fn from(state: SetupStatus) -> Self {
        match state {
            SetupStatus::Pending => Self::Pending,
            SetupStatus::Connected => Self::Connected,
            SetupStatus::Cancelled => Self::Cancelled,
        }
    }
}
impl SetupStatus {
    pub fn name(self) -> &'static str {
        match self {
            Self::Pending => "pending",
            Self::Connected => "connected",
            Self::Cancelled => "cancelled",
        }
    }
}
#[derive(Debug, Clone, sqlx::FromRow)]
pub struct Setup {
    pub id: Uuid,
    pub bot_id: Uuid,
    pub turn_id: Uuid,
    pub provider: Provider,
    pub reason: String,
    pub status: SetupStatus,
    pub connection_id: Option<Uuid>,
    /// What the owner wrote on the card for the bot, in their own words.
    pub note: Option<String>,
}
impl From<&Setup> for else_wire::socials::SocialSetup {
    fn from(setup: &Setup) -> Self {
        Self {
            id: setup.id,
            bot_id: Some(setup.bot_id),
            turn_id: Some(setup.turn_id),
            provider: setup.provider.into(),
            reason: setup.reason.clone(),
            status: setup.status.into(),
            connection_id: setup.connection_id,
            note: setup.note.clone(),
        }
    }
}

const SETUP_COLUMNS: &str = "id,bot_id,turn_id,provider,reason,status,connection_id,note";
pub async fn setups(
    conn: &mut SqliteConnection,
    ids: &[Uuid],
) -> Result<HashMap<Uuid, Vec<Setup>>, sqlx::Error> {
    let rows: Vec<Setup> = sqlx::query_as(sqlx::AssertSqlSafe(format!(
        "SELECT {SETUP_COLUMNS} FROM social_setups WHERE {} ORDER BY rowid",
        in_ids("turn_id", "?1")
    )))
    .bind(Json(ids))
    .fetch_all(conn)
    .await?;
    Ok(crate::db::holds::by_turn(rows, |row| row.turn_id))
}
pub async fn setup(pool: &SqlitePool, id: Uuid) -> Result<Setup, Error> {
    sqlx::query_as(sqlx::AssertSqlSafe(format!(
        "SELECT {SETUP_COLUMNS} FROM social_setups WHERE id=?1"
    )))
    .bind(id)
    .fetch_optional(pool)
    .await?
    .ok_or(Error::NotFound)
}
pub async fn request_setup(
    pool: &SqlitePool,
    turn: Uuid,
    provider: Provider,
    reason: &str,
) -> Result<Setup, Error> {
    if reason.trim().is_empty() || reason.len() > 500 {
        return Err(Error::Invalid(
            "Explain why this connection is needed in 1 to 500 bytes.",
        ));
    }
    let mut tx = pool.begin_with("BEGIN IMMEDIATE").await?;
    let caller = crate::db::turns::asking_caller(&mut tx, turn)
        .await?
        .ok_or(Error::Forbidden)?;
    if !crate::db::turns::may_ask_owner(&mut tx, turn, &caller).await? {
        return Err(Error::Forbidden);
    }
    let external:bool=sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM items i JOIN turns t ON t.owner_item_id=i.id WHERE t.id=?1 AND i.kind='connector')").bind(turn).fetch_one(&mut *tx).await?;
    if external {
        return Err(Error::Forbidden);
    }
    let existing: Option<Setup> = sqlx::query_as(sqlx::AssertSqlSafe(format!(
        "SELECT {SETUP_COLUMNS} FROM social_setups WHERE turn_id=?1 AND provider=?2"
    )))
    .bind(turn)
    .bind(provider)
    .fetch_optional(&mut *tx)
    .await?;
    if let Some(old) = existing {
        return if old.reason == reason {
            Ok(old)
        } else {
            Err(Error::Conflict)
        };
    }
    if crate::db::turns::attempt_parked(&mut tx, turn, caller.attempt).await? {
        return Err(Error::Busy);
    }
    let setup:Setup=sqlx::query_as(sqlx::AssertSqlSafe(format!("INSERT INTO social_setups(id,bot_id,turn_id,attempt,provider,reason,created_at) VALUES(?1,?2,?3,?4,?5,?6,strftime('%Y-%m-%dT%H:%M:%f+00:00','now')) RETURNING {SETUP_COLUMNS}"))).bind(Uuid::new_v4()).bind(caller.bot_id).bind(turn).bind(caller.attempt).bind(provider).bind(reason).fetch_one(&mut *tx).await?;
    crate::db::events::turn_changed(&mut tx, caller.bot_id, turn).await?;
    tx.commit().await?;
    Ok(setup)
}
pub struct Settled {
    pub setup: Setup,
    /// The owner chose a paused connection, which this resumed.
    pub resumed: bool,
}
pub async fn settle_setup(
    pool: &SqlitePool,
    id: Uuid,
    connection: Option<Uuid>,
    note: Option<&str>,
) -> Result<Settled, Error> {
    let note = note.map(str::trim).filter(|n| !n.is_empty());
    if note.is_some_and(|n| n.len() > 4000 || n.contains('\0')) {
        return Err(Error::Invalid(
            "Keep the note for the bot under 4000 bytes.",
        ));
    }
    let note = note.filter(|_| connection.is_some());
    let mut tx = pool.begin_with("BEGIN IMMEDIATE").await?;
    let setup: Setup = sqlx::query_as(sqlx::AssertSqlSafe(format!(
        "SELECT {SETUP_COLUMNS} FROM social_setups WHERE id=?1"
    )))
    .bind(id)
    .fetch_optional(&mut *tx)
    .await?
    .ok_or(Error::NotFound)?;
    let wanted = if connection.is_some() {
        SetupStatus::Connected
    } else {
        SetupStatus::Cancelled
    };
    if setup.status != SetupStatus::Pending {
        return if setup.status == wanted
            && setup.connection_id == connection
            && setup.note.as_deref() == note
        {
            Ok(Settled {
                setup,
                resumed: false,
            })
        } else {
            Err(Error::Conflict)
        };
    }
    let mut resumed = false;
    if let Some(cid) = connection {
        let state: ConnectionState = sqlx::query_scalar(
            "SELECT state FROM social_connections WHERE id=?1 AND provider=?2",
        )
        .bind(cid)
        .bind(setup.provider)
        .fetch_optional(&mut *tx)
        .await?
        .ok_or_else(|| {
            tracing::debug!(setup = %id, connection = %cid, "social setup refused: the connection is for another provider");
            Error::Forbidden
        })?;
        if let Some(to) = state.transition(ConnectionState::Active)? {
            move_state(&mut tx, cid, state, to).await?;
            resumed = true;
        }
    }
    let next: Setup = sqlx::query_as(sqlx::AssertSqlSafe(format!(
        "UPDATE social_setups SET status=?2,connection_id=?3,note=?4 WHERE id=?1 AND status='pending' RETURNING {SETUP_COLUMNS}"
    )))
    .bind(id)
    .bind(wanted)
    .bind(connection)
    .bind(note)
    .fetch_one(&mut *tx)
    .await?;
    crate::db::turns::lifecycle::continue_waiting(&mut tx, setup.turn_id).await?;
    crate::db::events::turn_changed(&mut tx, setup.bot_id, setup.turn_id).await?;
    tx.commit().await?;
    Ok(Settled {
        setup: next,
        resumed,
    })
}

pub async fn setup_outcomes(
    conn: &mut SqliteConnection,
    turn: Uuid,
) -> Result<Vec<Setup>, sqlx::Error> {
    sqlx::query_as(sqlx::AssertSqlSafe(format!("SELECT {SETUP_COLUMNS} FROM social_setups WHERE turn_id=?1 AND status<>'pending' AND delivered_attempt IS NULL"))).bind(turn).fetch_all(conn).await
}
