use chrono::{DateTime, Utc};
use else_wire::settings::{ProfileChoice, ProviderProfile};
use sqlx::{SqliteConnection, SqlitePool};

use crate::app::providers::Profile;

#[derive(Debug, Clone, sqlx::FromRow)]
pub struct ProfileRecord {
    pub provider_id: String,
    pub model: String,
    pub reasoning_effort: String,
    pub service_tier: String,
    pub revision: i64,
    pub updated_at: DateTime<Utc>,
}

impl ProfileRecord {
    pub fn profile(&self) -> Profile {
        Profile {
            model: self.model.clone(),
            reasoning_effort: self.reasoning_effort.clone(),
            service_tier: self.service_tier.clone(),
        }
    }
}

impl From<&ProfileRecord> for ProfileChoice {
    fn from(record: &ProfileRecord) -> Self {
        Self {
            provider_id: record.provider_id.clone(),
            model: record.model.clone(),
            reasoning_effort: record.reasoning_effort.clone(),
            service_tier: record.service_tier.clone(),
        }
    }
}

impl From<&ProfileRecord> for ProviderProfile {
    fn from(record: &ProfileRecord) -> Self {
        Self {
            choice: record.into(),
            revision: record.revision,
            updated_at: record.updated_at,
        }
    }
}

#[derive(Debug, thiserror::Error)]
pub enum ProfileError {
    #[error("no saved profile")]
    NotFound,
    #[error("the profile changed since revision {0}")]
    RevisionMismatch(i64),
    #[error("{0}")]
    Invalid(String),
    #[error(transparent)]
    Db(#[from] sqlx::Error),
}

pub async fn get(
    pool: &SqlitePool,
    provider_id: &str,
) -> Result<Option<ProfileRecord>, sqlx::Error> {
    sqlx::query_as(
        "SELECT provider_id, model, reasoning_effort, service_tier, revision, updated_at
         FROM provider_profiles WHERE provider_id = ?1",
    )
    .bind(provider_id)
    .fetch_optional(pool)
    .await
}

/// Fields to change; `None` keeps the saved value.
#[derive(Debug, Default)]
pub struct ProfilePatch {
    pub model: Option<String>,
    pub reasoning_effort: Option<String>,
    pub service_tier: Option<String>,
}

/// Merge `patch` into the saved profile inside an immediate transaction, validate the
/// result, and bump the revision. Concurrent partial updates therefore never
/// overwrite each other's fields. Already accepted turns keep their
/// snapshots; only later acceptances see the new revision. An unchanged
/// profile keeps its revision.
pub async fn update(
    pool: &SqlitePool,
    provider_id: &str,
    patch: ProfilePatch,
    expected_revision: Option<i64>,
    validate: impl FnOnce(&Profile) -> Result<(), String>,
) -> Result<ProfileRecord, ProfileError> {
    let mut tx = pool.begin_with("BEGIN IMMEDIATE").await?;
    let current: Option<ProfileRecord> = sqlx::query_as(
        "SELECT provider_id, model, reasoning_effort, service_tier, revision, updated_at
         FROM provider_profiles WHERE provider_id = ?1",
    )
    .bind(provider_id)
    .fetch_optional(&mut *tx)
    .await?;
    let current = current.ok_or(ProfileError::NotFound)?;
    if let Some(expected) = expected_revision.filter(|r| *r != current.revision) {
        return Err(ProfileError::RevisionMismatch(expected));
    }
    let mut profile = current.profile();
    if let Some(model) = patch.model {
        profile.model = model;
    }
    if let Some(effort) = patch.reasoning_effort {
        profile.reasoning_effort = effort;
    }
    if let Some(tier) = patch.service_tier {
        profile.service_tier = tier;
    }
    validate(&profile).map_err(ProfileError::Invalid)?;
    if current.profile() == profile {
        return Ok(current);
    }
    let updated = sqlx::query_as(
        "UPDATE provider_profiles
         SET model = ?2, reasoning_effort = ?3, service_tier = ?4,
             revision = revision + 1, updated_at = strftime('%Y-%m-%dT%H:%M:%f+00:00', 'now')
         WHERE provider_id = ?1
         RETURNING provider_id, model, reasoning_effort, service_tier, revision, updated_at",
    )
    .bind(provider_id)
    .bind(&profile.model)
    .bind(&profile.reasoning_effort)
    .bind(&profile.service_tier)
    .fetch_one(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(updated)
}

/// Save the first profile for a provider (no default is seeded for some
/// providers, so their profile must be configured explicitly). Returns
/// `None` if one already exists.
pub async fn create(
    pool: &SqlitePool,
    provider_id: &str,
    profile: &Profile,
    validate: impl FnOnce(&Profile) -> Result<(), String>,
) -> Result<Option<ProfileRecord>, ProfileError> {
    validate(profile).map_err(ProfileError::Invalid)?;
    let record = sqlx::query_as(
        "INSERT INTO provider_profiles (provider_id, model, reasoning_effort, service_tier)
         VALUES (?1, ?2, ?3, ?4) ON CONFLICT (provider_id) DO NOTHING
         RETURNING provider_id, model, reasoning_effort, service_tier, revision, updated_at",
    )
    .bind(provider_id)
    .bind(&profile.model)
    .bind(&profile.reasoning_effort)
    .bind(&profile.service_tier)
    .fetch_optional(pool)
    .await?;
    Ok(record)
}

/// Save `provider_id`'s (validated) profile, whether or not it has one. An
/// unchanged profile keeps its revision.
pub(super) async fn put_in(
    conn: &mut SqliteConnection,
    provider_id: &str,
    profile: &Profile,
) -> Result<(), sqlx::Error> {
    sqlx::query(
        "INSERT INTO provider_profiles (provider_id, model, reasoning_effort, service_tier)
         VALUES (?1, ?2, ?3, ?4)
         ON CONFLICT (provider_id) DO UPDATE SET
             model = excluded.model, reasoning_effort = excluded.reasoning_effort,
             service_tier = excluded.service_tier, revision = provider_profiles.revision + 1,
             updated_at = strftime('%Y-%m-%dT%H:%M:%f+00:00', 'now')
         WHERE provider_profiles.model <> excluded.model
             OR provider_profiles.reasoning_effort <> excluded.reasoning_effort
             OR provider_profiles.service_tier <> excluded.service_tier",
    )
    .bind(provider_id)
    .bind(&profile.model)
    .bind(&profile.reasoning_effort)
    .bind(&profile.service_tier)
    .execute(conn)
    .await?;
    Ok(())
}
