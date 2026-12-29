//! The stored access setting of each provider (`provider_access`). A
//! provider without a row is on, with its direct login, at revision 0. Every
//! save names the revision it replaces, so two operators editing at once
//! cannot overwrite each other.

use else_wire::settings::ProfileChoice;
use sqlx::{SqliteConnection, SqliteExecutor, SqlitePool};

use super::{bot_profiles, profiles};
use crate::app::providers::{Availability, Profile};
use crate::providers::Registry;

/// The stored `mode` column.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    Direct,
    Proxy,
}

impl Mode {
    fn as_str(self) -> &'static str {
        match self {
            Self::Direct => "direct",
            Self::Proxy => "proxy",
        }
    }

    fn parse(stored: &str) -> Result<Self, sqlx::Error> {
        match stored {
            "direct" => Ok(Self::Direct),
            "proxy" => Ok(Self::Proxy),
            other => Err(sqlx::Error::Decode(
                format!("unknown provider access mode {other:?}").into(),
            )),
        }
    }
}

/// The stored `switch` column. [`switch`] owns its transitions.
#[derive(Debug, Clone, Copy, PartialEq, Eq, sqlx::Type)]
#[sqlx(rename_all = "snake_case")]
pub enum Switch {
    On,
    Off,
}

/// Gateway settings as stored. The base URL is kept as the operator's
/// normalized text; the provider layer parses it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Gateway {
    pub base_url: String,
    pub entry: String,
    pub variable: String,
    pub added: Vec<String>,
    pub removed: Vec<String>,
}

/// One provider's stored access. `Proxy` always carries its gateway;
/// `Direct` keeps the last one, when there was one.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Access {
    Direct { kept: Option<Gateway> },
    Proxy(Gateway),
}

impl Access {
    pub fn gateway(&self) -> Option<&Gateway> {
        match self {
            Self::Direct { kept } => kept.as_ref(),
            Self::Proxy(gateway) => Some(gateway),
        }
    }

    fn mode(&self) -> Mode {
        match self {
            Self::Direct { .. } => Mode::Direct,
            Self::Proxy(_) => Mode::Proxy,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Stored {
    pub access: Access,
    pub switch: Switch,
    pub revision: i64,
}

impl Stored {
    pub const UNSAVED: Self = Self {
        access: Access::Direct { kept: None },
        switch: Switch::On,
        revision: 0,
    };
}

#[derive(Debug, thiserror::Error)]
pub enum SaveError {
    #[error(transparent)]
    Db(#[from] sqlx::Error),
    /// Another save replaced the expected revision first.
    #[error("the provider's access settings changed since revision {expected}")]
    Conflict { expected: i64 },
}

type Row = (
    String,
    String,
    i64,
    Option<String>,
    Option<String>,
    Option<String>,
    String,
    String,
    Switch,
);

const COLUMNS: &str = "provider, mode, revision, base_url, credential_entry, \
                       credential_variable, added_models, removed_models, switch";

fn decode(row: Row) -> Result<(String, Stored), sqlx::Error> {
    let (provider, mode, revision, base_url, entry, variable, added, removed, switch) = row;
    let list = |text: &str| -> Result<Vec<String>, sqlx::Error> {
        serde_json::from_str(text).map_err(|e| sqlx::Error::Decode(Box::new(e)))
    };
    let gateway = match (base_url, entry, variable) {
        (Some(base_url), Some(entry), Some(variable)) => Some(Gateway {
            base_url,
            entry,
            variable,
            added: list(&added)?,
            removed: list(&removed)?,
        }),
        _ => None,
    };
    let access = match (Mode::parse(&mode)?, gateway) {
        (Mode::Direct, kept) => Access::Direct { kept },
        (Mode::Proxy, Some(gateway)) => Access::Proxy(gateway),
        (Mode::Proxy, None) => {
            return Err(sqlx::Error::Decode(
                format!("provider {provider} is proxied without a gateway").into(),
            ));
        }
    };
    Ok((
        provider,
        Stored {
            access,
            switch,
            revision,
        },
    ))
}

/// Every stored provider; the others are [`Stored::UNSAVED`].
pub async fn all(pool: &SqlitePool) -> Result<Vec<(String, Stored)>, sqlx::Error> {
    let rows: Vec<Row> = sqlx::query_as(sqlx::AssertSqlSafe(format!(
        "SELECT {COLUMNS} FROM provider_access"
    )))
    .fetch_all(pool)
    .await?;
    rows.into_iter().map(decode).collect()
}

pub async fn get(pool: impl SqliteExecutor<'_>, provider: &str) -> Result<Stored, sqlx::Error> {
    let row: Option<Row> = sqlx::query_as(sqlx::AssertSqlSafe(format!(
        "SELECT {COLUMNS} FROM provider_access WHERE provider = ?1"
    )))
    .bind(provider)
    .fetch_optional(pool)
    .await?;
    Ok(match row {
        Some(row) => decode(row)?.1,
        None => Stored::UNSAVED,
    })
}

/// Replace `provider`'s access at `expected` with `access`, and return the
/// row this save wrote. A repeat of a save that already landed returns the
/// stored result while nothing has replaced it; any other stale revision
/// is a conflict.
pub async fn save(
    pool: &SqlitePool,
    provider: &str,
    expected: i64,
    access: &Access,
) -> Result<Stored, SaveError> {
    let gateway = access.gateway();
    let json = |models: Option<&Vec<String>>| {
        serde_json::to_string(models.map_or(&[][..], Vec::as_slice)).expect("strings serialize")
    };
    let added = json(gateway.map(|g| &g.added));
    let removed = json(gateway.map(|g| &g.removed));
    let statement = if expected == 0 {
        format!(
            "INSERT INTO provider_access ({COLUMNS}) VALUES (?1, ?2, 1, ?3, ?4, ?5, ?6, ?7, 'on') \
             ON CONFLICT (provider) DO NOTHING RETURNING {COLUMNS}"
        )
    } else {
        format!(
            "UPDATE provider_access SET mode = ?2, revision = revision + 1, base_url = ?3, \
             credential_entry = ?4, credential_variable = ?5, added_models = ?6, \
             removed_models = ?7 WHERE provider = ?1 AND revision = ?8 RETURNING {COLUMNS}"
        )
    };
    // Read every row, so the statement runs to its end and a failed commit
    // is an error rather than a returned row.
    let mut written: Vec<Row> = sqlx::query_as(sqlx::AssertSqlSafe(statement))
        .bind(provider)
        .bind(access.mode().as_str())
        .bind(gateway.map(|g| &g.base_url))
        .bind(gateway.map(|g| &g.entry))
        .bind(gateway.map(|g| &g.variable))
        .bind(added)
        .bind(removed)
        .bind(expected)
        .fetch_all(pool)
        .await?;
    if written.len() > 1 {
        return Err(sqlx::Error::Protocol("a save wrote more than one provider row".into()).into());
    }
    if let Some(row) = written.pop() {
        return Ok(decode(row)?.1);
    }
    let stored = get(pool, provider).await?;
    if stored.revision == expected + 1 && stored.access == *access {
        Ok(stored)
    } else {
        Err(SaveError::Conflict { expected })
    }
}

/// The providers the owner turned off.
pub async fn off(executor: impl SqliteExecutor<'_>) -> Result<Vec<String>, sqlx::Error> {
    sqlx::query_scalar("SELECT provider FROM provider_access WHERE switch = 'off'")
        .fetch_all(executor)
        .await
}

#[derive(Debug, thiserror::Error)]
pub enum SwitchError {
    #[error(transparent)]
    Db(#[from] sqlx::Error),
    /// Another save replaced the expected revision first.
    #[error("the provider's access settings changed since revision {expected}")]
    Conflict { expected: i64 },
    /// It is the server's default, and no other provider can take over.
    #[error("no other provider is available to become the default")]
    NoReplacement,
}

/// How [`switch`] left the provider.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Switched {
    Changed(Stored),
    /// It already was so, as after a retry of a switch that landed.
    Already(Stored),
}

/// Turn `provider` on or off at revision `expected`. Turning off the
/// server's default provider moves the default to the first other available
/// one in the same transaction, so the default never names a provider that
/// is off; turning it on again leaves the default alone.
pub async fn switch(
    pool: &SqlitePool,
    registry: &Registry,
    provider: &str,
    expected: i64,
    to: Switch,
) -> Result<Switched, SwitchError> {
    let mut tx = pool.begin_with("BEGIN IMMEDIATE").await?;
    let current = get(&mut *tx, provider).await?;
    if current.switch == to
        && (current.revision == expected || current.revision == expected.saturating_add(1))
    {
        return Ok(Switched::Already(current));
    }
    if current.revision != expected {
        return Err(SwitchError::Conflict { expected });
    }
    let row: Row = sqlx::query_as(sqlx::AssertSqlSafe(format!(
        "INSERT INTO provider_access (provider, mode, revision, switch) \
         VALUES (?1, 'direct', 1, ?2) \
         ON CONFLICT (provider) DO UPDATE SET switch = excluded.switch, \
             revision = provider_access.revision + 1 \
         RETURNING {COLUMNS}"
    )))
    .bind(provider)
    .bind(to)
    .fetch_one(&mut *tx)
    .await?;
    if to == Switch::Off {
        leave_default(&mut tx, registry, provider).await?;
    }
    tx.commit().await?;
    Ok(Switched::Changed(decode(row)?.1))
}

/// Make another provider the default when `leaving`, already stored as
/// off, is it. Without a chosen default one is chosen where possible,
/// since the implied one is whichever provider is available first.
async fn leave_default(
    conn: &mut SqliteConnection,
    registry: &Registry,
    leaving: &str,
) -> Result<(), SwitchError> {
    let default = bot_profiles::default_provider(conn).await?;
    if default.as_deref().is_some_and(|id| id != leaving) {
        return Ok(());
    }
    let off = off(&mut *conn).await?;
    for provider in registry.all() {
        let id = provider.id();
        if off.iter().any(|o| o == id)
            || !provider.uses_profile()
            || provider.availability() != Availability::Available
        {
            continue;
        }
        let saved: Option<ProfileChoice> = bot_profiles::installation(conn, id)
            .await?
            .map(|(_, profile)| profile.0.choice(id));
        let Some(choice) = provider.catalog().choice(id, saved.as_ref()) else {
            continue;
        };
        let profile = Profile {
            model: choice.model,
            reasoning_effort: choice.reasoning_effort,
            service_tier: choice.service_tier,
        };
        if provider.validate_profile(&profile).is_err() {
            continue;
        }
        profiles::put_in(conn, id, &profile).await?;
        bot_profiles::set_default_provider(conn, id).await?;
        return Ok(());
    }
    match default {
        Some(_) => Err(SwitchError::NoReplacement),
        None => Ok(()),
    }
}

/// Make `provider` the server's default with this (validated) profile.
/// False, changing nothing, when the provider is off.
pub async fn set_default(
    pool: &SqlitePool,
    provider: &str,
    profile: &Profile,
) -> Result<bool, sqlx::Error> {
    let mut tx = pool.begin_with("BEGIN IMMEDIATE").await?;
    if get(&mut *tx, provider).await?.switch == Switch::Off {
        return Ok(false);
    }
    profiles::put_in(&mut tx, provider, profile).await?;
    bot_profiles::set_default_provider(&mut tx, provider).await?;
    tx.commit().await?;
    Ok(true)
}
