//! Saved versions of each bot's rules file. A bot edits its own rules only
//! from a turn answering the owner in its owner conversation, or from a task
//! delegated with the owner's answer on a card; the owner can restore any
//! earlier version. Every save appends a version.

use chrono::{DateTime, Utc};
use else_wire::rules::{RuleChange, RulesUpdate, RulesVersion};
use serde::{Deserialize, Serialize};
use sqlx::types::Json;
use sqlx::{SqliteConnection, SqlitePool};
use uuid::Uuid;

use super::events;
use super::owner_questions::{self, RequestError};
use crate::app::providers::Origin;
use crate::app::questions::{PermissionTarget, RuleUpdateApproval, Spec, Status};
use crate::app::rules::{
    Applied, ChangeKind, DiffLine, Edit, InvalidRules, MAX_OWNER_WORDS_CHARS, Rules,
};
use crate::db::bots::{self, BotStatus};

#[derive(Debug, thiserror::Error)]
pub enum RulesError {
    #[error(
        "only a turn answering the owner in this bot's own conversation, a task delegated for \
         an owner request, or a task delegated with the owner's answer, can change its rules"
    )]
    NotAllowed,
    #[error("this turn is no longer running")]
    NotRunning,
    #[error("this attempt already asked or delegated; end it and wait for the answer")]
    AttemptParked,
    #[error("this request already asked the owner too many times")]
    BudgetExhausted,
    #[error("this request already asked that question with other choices")]
    Conflict,
    #[error("bot not found")]
    NotFound,
    #[error("bot deleted")]
    BotDeleted,
    #[error("no such rules version")]
    NoSuchVersion,
    #[error("the rules changed since this view; reload them first")]
    Stale,
    #[error(transparent)]
    Invalid(#[from] InvalidRules),
    #[error(transparent)]
    Db(#[from] sqlx::Error),
}

impl From<RequestError> for RulesError {
    fn from(err: RequestError) -> Self {
        match err {
            RequestError::NotAllowed => Self::NotAllowed,
            RequestError::AttemptParked => Self::AttemptParked,
            RequestError::BudgetExhausted => Self::BudgetExhausted,
            RequestError::Conflict => Self::Conflict,
            RequestError::NotRunning => Self::NotRunning,
            RequestError::Db => Self::Db(sqlx::Error::Protocol("owner question failed".into())),
        }
    }
}

#[derive(Debug, Clone, sqlx::FromRow)]
pub struct Version {
    pub version: i64,
    pub markdown: String,
    pub section: String,
    pub change: String,
    pub owner_words: String,
    pub author: String,
    pub restored_from: Option<i64>,
    pub diff: Json<Vec<DiffLine>>,
    pub created_at: DateTime<Utc>,
    /// When the owner restored the version before this one while it was
    /// current, which undoes it.
    pub undone_at: Option<DateTime<Utc>>,
}

impl From<&Version> for RulesVersion {
    fn from(version: &Version) -> Self {
        Self {
            version: version.version,
            section: version.section.clone(),
            change: version.change.clone().into(),
            owner_words: version.owner_words.clone(),
            author: version.author.clone().into(),
            restored_from: version.restored_from,
            diff: version.diff.iter().map(Into::into).collect(),
            created_at: version.created_at,
            undone_at: version.undone_at,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(untagged)]
enum UpdateChange {
    Known(ChangeKind),
    Other(String),
}

impl From<&UpdateChange> for RuleChange {
    fn from(change: &UpdateChange) -> Self {
        match change {
            UpdateChange::Known(change) => (*change).into(),
            UpdateChange::Other(_) => Self::Unknown,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StoredRulesUpdate {
    version: i64,
    section: String,
    change: UpdateChange,
    owner_words: String,
    diff: Vec<DiffLine>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    undone_at: Option<DateTime<Utc>>,
}

impl From<&StoredRulesUpdate> for RulesUpdate {
    fn from(update: &StoredRulesUpdate) -> Self {
        Self {
            version: update.version,
            section: update.section.clone(),
            change: (&update.change).into(),
            owner_words: update.owner_words.clone(),
            diff: update.diff.iter().map(Into::into).collect(),
            undone_at: update.undone_at,
        }
    }
}

#[derive(Debug, Clone, Copy)]
pub struct Caller {
    pub bot_id: Uuid,
    pub conversation_id: Uuid,
    pub turn_id: Uuid,
}

/// The current rules file and its version, if the bot saved any.
pub async fn current(
    conn: &mut SqliteConnection,
    bot_id: Uuid,
) -> Result<Option<(i64, String)>, sqlx::Error> {
    sqlx::query_as(
        "SELECT version, markdown FROM bot_rules WHERE bot_id = ?1
         ORDER BY version DESC LIMIT 1",
    )
    .bind(bot_id)
    .fetch_optional(conn)
    .await
}

/// The current version number; 0 before the first rule.
pub async fn version(conn: &mut SqliteConnection, bot_id: Uuid) -> Result<i64, sqlx::Error> {
    sqlx::query_scalar("SELECT coalesce(max(version), 0) FROM bot_rules WHERE bot_id = ?1")
        .bind(bot_id)
        .fetch_one(conn)
        .await
}

/// Every version, newest first.
pub async fn history(
    conn: &mut SqliteConnection,
    bot_id: Uuid,
) -> Result<Vec<Version>, sqlx::Error> {
    sqlx::query_as(
        "SELECT r.version, r.markdown, r.section, r.change, r.owner_words, r.author,
             r.restored_from, r.diff, r.created_at, u.created_at AS undone_at
         FROM bot_rules r
         LEFT JOIN bot_rules u ON u.bot_id = r.bot_id AND u.version = r.version + 1
             AND u.change = 'restored' AND u.restored_from = r.version - 1
         WHERE r.bot_id = ?1 ORDER BY r.version DESC",
    )
    .bind(bot_id)
    .fetch_all(conn)
    .await
}

/// Whose decision a turn's rule change records.
enum Authority {
    /// The owner's message the turn answers; the bot quotes their words.
    OwnerRequest,
    /// The owner's pick on a card another bot asked, verified by else.bot.
    OwnerAnswer(String),
    /// A task delegated from an owner request without a verified owner answer.
    /// Needs a standing rule grant for `from_bot_id` or an approval card.
    Delegated {
        from_bot_id: Uuid,
        from_bot_name: String,
    },
}

pub(crate) fn clip_owner_words(text: &str) -> String {
    text.chars().take(MAX_OWNER_WORDS_CHARS).collect()
}

pub(crate) fn format_attributed_words(prefix: &str, relayed: &str, suffix: &str) -> String {
    let overhead = prefix.chars().count() + suffix.chars().count();
    let max_relayed = MAX_OWNER_WORDS_CHARS.saturating_sub(overhead);
    let body: String = if relayed.chars().count() <= max_relayed {
        relayed.to_owned()
    } else {
        let mut clipped: String = relayed
            .chars()
            .take(max_relayed.saturating_sub(1))
            .collect();
        clipped.push('…');
        clipped
    };
    clip_owner_words(&format!("{prefix}{body}{suffix}"))
}

async fn authorize_turn(
    conn: &mut SqliteConnection,
    caller: Caller,
) -> Result<Authority, RulesError> {
    let turn = super::turns::caller(conn, caller.turn_id)
        .await?
        .filter(|turn| turn.conversation_id == caller.conversation_id)
        .ok_or(RulesError::NotRunning)?;
    if turn.bot_id != caller.bot_id {
        return Err(RulesError::NotAllowed);
    }
    let delegation: Option<(Uuid, String, Option<Uuid>)> = if turn.owner_conversation {
        None
    } else {
        sqlx::query_as(
            "SELECT d.parent_bot_id, b.name, d.owner_question_id
             FROM delegations d JOIN bots b ON b.id = d.parent_bot_id
             WHERE d.child_turn_id = ?1",
        )
        .bind(caller.turn_id)
        .fetch_optional(&mut *conn)
        .await?
    };
    let authority = match (turn.owner_conversation, delegation) {
        (true, _)
            if super::delegations::origin(conn, caller.turn_id).await? == Origin::OwnerRequest =>
        {
            Authority::OwnerRequest
        }
        (false, Some((_, _, Some(question)))) => {
            let chosen: Vec<String> = super::owner_questions::get(conn, question)
                .await?
                .map(|question| question.selected().into_iter().map(|c| c.label).collect())
                .unwrap_or_default();
            if chosen.is_empty() {
                return Err(RulesError::NotAllowed);
            }
            Authority::OwnerAnswer(clip_owner_words(&chosen.join("; ")))
        }
        (false, Some((from_bot_id, from_bot_name, None)))
            if super::delegations::origin(conn, caller.turn_id).await? == Origin::OwnerRequest =>
        {
            Authority::Delegated {
                from_bot_id,
                from_bot_name,
            }
        }
        _ => return Err(RulesError::NotAllowed),
    };
    if !turn.running {
        return Err(RulesError::NotRunning);
    }
    Ok(authority)
}

struct NewVersion<'a> {
    bot_id: Uuid,
    markdown: &'a str,
    section: &'a str,
    change: ChangeKind,
    owner_words: &'a str,
    author: &'static str,
    restored_from: Option<i64>,
    diff: &'a [DiffLine],
    turn_id: Option<Uuid>,
}

async fn append(conn: &mut SqliteConnection, new: NewVersion<'_>) -> Result<i64, sqlx::Error> {
    sqlx::query_scalar(
        "INSERT INTO bot_rules (bot_id, version, markdown, section, change, owner_words, author,
             restored_from, diff, turn_id)
         SELECT ?1, coalesce(max(version), 0) + 1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9
         FROM bot_rules WHERE bot_id = ?1
         RETURNING version",
    )
    .bind(new.bot_id)
    .bind(new.markdown)
    .bind(new.section)
    .bind(new.change.as_str())
    .bind(new.owner_words)
    .bind(new.author)
    .bind(new.restored_from)
    .bind(Json(new.diff))
    .bind(new.turn_id)
    .fetch_one(conn)
    .await
}

/// What a bot's `rules_update` call did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UpdateOutcome {
    Unchanged { version: i64 },
    Saved { update: RulesUpdate, standing: bool },
    PendingApproval { question_id: Uuid },
    Denied { question_id: Uuid },
}

pub(crate) struct AppliedSave<'a> {
    pub bot_id: Uuid,
    pub turn_id: Uuid,
    pub rules: &'a Rules,
    pub section: String,
    pub change: ChangeKind,
    pub diff: Vec<DiffLine>,
    pub owner_words: String,
    pub author: &'static str,
}

/// Append one validated rule change, emit the owner chat's rule-updated row,
/// and publish both events inside the caller's immediate transaction.
pub(crate) async fn save_applied_in(
    tx: &mut SqliteConnection,
    save: AppliedSave<'_>,
) -> Result<RulesUpdate, sqlx::Error> {
    let AppliedSave {
        bot_id,
        turn_id,
        rules,
        section,
        change,
        diff,
        owner_words,
        author,
    } = save;
    let version = append(
        tx,
        NewVersion {
            bot_id,
            markdown: &rules.render(),
            section: &section,
            change,
            owner_words: &owner_words,
            author,
            restored_from: None,
            diff: &diff,
            turn_id: Some(turn_id),
        },
    )
    .await?;
    let update = StoredRulesUpdate {
        version,
        section,
        change: UpdateChange::Known(change),
        owner_words,
        diff,
        undone_at: None,
    };
    // A task's own conversation is hidden from the owner, so the card goes
    // to the bot's chat with the owner, as a task's routine change does.
    let (conversation, seq): (Uuid, i64) = sqlx::query_as(
        "UPDATE conversations SET last_item_seq = last_item_seq + 1
         WHERE bot_id = ?1 AND kind = 'owner' RETURNING id, last_item_seq",
    )
    .bind(bot_id)
    .fetch_one(&mut *tx)
    .await?;
    let item_id = Uuid::new_v4();
    let verb = match change {
        ChangeKind::Added => "Added",
        ChangeKind::Removed => "Removed",
        ChangeKind::Changed | ChangeKind::Restored => "Updated",
    };
    sqlx::query(
        "INSERT INTO items (id, conversation_id, seq, turn_id, kind, text, rules_update)
         VALUES (?1, ?2, ?3, ?4, 'status', ?5, ?6)",
    )
    .bind(item_id)
    .bind(conversation)
    .bind(seq)
    .bind(turn_id)
    .bind(format!("{verb} rule: {}", update.section))
    .bind(Json(&update))
    .execute(&mut *tx)
    .await?;
    events::item_upsert(tx, bot_id, item_id).await?;
    events::bot_updated(tx, bot_id).await?;
    Ok((&update).into())
}

/// Set one section of the calling bot's rules and show the owner a card in
/// the turn that asked for it, or open an approval card when called from a
/// delegated task without a verified owner answer or standing permission.
/// Repeating an edit saves nothing.
pub async fn update_for_turn(
    pool: &SqlitePool,
    caller: Caller,
    edit: &Edit,
    owner_words: &str,
) -> Result<UpdateOutcome, RulesError> {
    let mut tx = pool.begin_with("BEGIN IMMEDIATE").await?;
    let authority = authorize_turn(&mut tx, caller).await?;
    let current = current(&mut tx, caller.bot_id).await?;
    let (current_version, markdown) = current.unwrap_or_default();
    let parsed_rules = Rules::parse(&markdown);
    let Applied::Changed {
        rules,
        section,
        change,
        diff,
    } = parsed_rules.apply(edit)?
    else {
        return Ok(UpdateOutcome::Unchanged {
            version: current_version,
        });
    };
    match authority {
        Authority::OwnerRequest => {
            let update = save_applied_in(
                &mut tx,
                AppliedSave {
                    bot_id: caller.bot_id,
                    turn_id: caller.turn_id,
                    rules: &rules,
                    section,
                    change,
                    diff,
                    owner_words: owner_words.to_owned(),
                    author: "bot",
                },
            )
            .await?;
            tx.commit().await?;
            Ok(UpdateOutcome::Saved {
                update,
                standing: false,
            })
        }
        Authority::OwnerAnswer(chosen) => {
            let update = save_applied_in(
                &mut tx,
                AppliedSave {
                    bot_id: caller.bot_id,
                    turn_id: caller.turn_id,
                    rules: &rules,
                    section,
                    change,
                    diff,
                    owner_words: chosen,
                    author: "bot",
                },
            )
            .await?;
            tx.commit().await?;
            Ok(UpdateOutcome::Saved {
                update,
                standing: false,
            })
        }
        Authority::Delegated {
            from_bot_id,
            from_bot_name,
        } => {
            let scope = PermissionTarget::DelegatedRules { from_bot_id }
                .bot_scope()
                .expect("delegated rules target always has a bot scope");
            if owner_questions::has_permission(&mut tx, caller.bot_id, &scope).await? {
                let words = format_attributed_words(
                    &format!("Allowed automatically from {from_bot_name}: "),
                    owner_words,
                    "",
                );
                let update = save_applied_in(
                    &mut tx,
                    AppliedSave {
                        bot_id: caller.bot_id,
                        turn_id: caller.turn_id,
                        rules: &rules,
                        section,
                        change,
                        diff,
                        owner_words: words,
                        author: "bot",
                    },
                )
                .await?;
                tx.commit().await?;
                return Ok(UpdateOutcome::Saved {
                    update,
                    standing: true,
                });
            }
            let bot_name: String = sqlx::query_scalar("SELECT name FROM bots WHERE id = ?1")
                .bind(caller.bot_id)
                .fetch_one(&mut *tx)
                .await?;
            let base_section_sha256 = parsed_rules.section_sha256(&section);
            let spec = Spec::rule_update(RuleUpdateApproval {
                bot_id: caller.bot_id,
                bot_name,
                from_bot_id,
                from_bot_name,
                section,
                content: edit.body().to_owned(),
                change,
                diff,
                relayed_words: owner_words.to_owned(),
                base_section_sha256,
                saved_version: None,
            });
            if let Some(found) = owner_questions::find_same(&mut tx, caller.turn_id, &spec).await? {
                match found.status {
                    Status::Pending => {
                        return Ok(UpdateOutcome::PendingApproval {
                            question_id: found.id,
                        });
                    }
                    Status::Answered if !found.approved() => {
                        return Ok(UpdateOutcome::Denied {
                            question_id: found.id,
                        });
                    }
                    Status::Answered | Status::Skipped | Status::Cancelled => {}
                }
            }
            let question = owner_questions::insert_for_turn(&mut tx, caller.turn_id, &spec).await?;
            events::turn_changed(&mut tx, caller.bot_id, caller.turn_id).await?;
            tx.commit().await?;
            Ok(UpdateOutcome::PendingApproval {
                question_id: question.id,
            })
        }
    }
}

/// The owner restores an earlier version as a new one; version 0 is the
/// empty file before the first rule. Restoring the current text saves
/// nothing.
/// `expected` is the version the owner was looking at; a newer version
/// refuses the restore instead of discarding changes they have not seen.
pub async fn restore(
    pool: &SqlitePool,
    bot_id: Uuid,
    version: i64,
    expected: Option<i64>,
) -> Result<i64, RulesError> {
    let mut tx = pool.begin_with("BEGIN IMMEDIATE").await?;
    match bots::status(&mut *tx, bot_id).await? {
        None => return Err(RulesError::NotFound),
        Some(BotStatus::Active) => {}
        Some(_) => return Err(RulesError::BotDeleted),
    }
    let target: Option<String> = if version == 0 {
        Some(String::new())
    } else {
        sqlx::query_scalar("SELECT markdown FROM bot_rules WHERE bot_id = ?1 AND version = ?2")
            .bind(bot_id)
            .bind(version)
            .fetch_optional(&mut *tx)
            .await?
    };
    let Some(target) = target else {
        return Err(RulesError::NoSuchVersion);
    };
    let (current_version, markdown) = current(&mut tx, bot_id).await?.unwrap_or_default();
    if expected.is_some_and(|expected| expected != current_version) {
        return Err(RulesError::Stale);
    }
    if markdown == target {
        return Ok(current_version);
    }
    let diff = crate::app::rules::document_diff(&markdown, &target);
    let undone = (version == current_version - 1).then_some(current_version);
    let saved = append(
        &mut tx,
        NewVersion {
            bot_id,
            markdown: &target,
            section: "",
            change: ChangeKind::Restored,
            owner_words: "",
            author: "owner",
            restored_from: Some(version),
            diff: &diff,
            turn_id: None,
        },
    )
    .await?;
    if let Some(undone) = undone {
        mark_undone(&mut tx, bot_id, undone).await?;
    }
    events::bot_updated(&mut tx, bot_id).await?;
    tx.commit().await?;
    Ok(saved)
}

/// Stamp the conversation row for a version the owner just undid with the
/// time of the restore that undid it, so it reads as undone live and after
/// a reload. The row keeps its stamp if a later restore brings the text back.
async fn mark_undone(
    conn: &mut SqliteConnection,
    bot_id: Uuid,
    version: i64,
) -> Result<(), sqlx::Error> {
    let items: Vec<Uuid> = sqlx::query_scalar(
        "UPDATE items SET rules_update = json_set(rules_update, '$.undone_at',
             (SELECT created_at FROM bot_rules WHERE bot_id = ?1 AND version = ?2 + 1))
         WHERE conversation_id IN (SELECT id FROM conversations WHERE bot_id = ?1)
           AND rules_update IS NOT NULL
           AND json_extract(rules_update, '$.version') = ?2
           AND json_extract(rules_update, '$.undone_at') IS NULL
         RETURNING id",
    )
    .bind(bot_id)
    .bind(version)
    .fetch_all(&mut *conn)
    .await?;
    for item in items {
        events::item_upsert(conn, bot_id, item).await?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rules_update_reads_existing_json() {
        let json = r#"{"version":3,"section":"Replies","change":"changed","owner_words":"Keep replies short.","diff":[{"op":"add","text":"Keep replies short."}]}"#;
        let stored: StoredRulesUpdate = serde_json::from_str(json).unwrap();
        let wire: RulesUpdate = (&stored).into();
        assert_eq!(
            wire,
            RulesUpdate {
                version: 3,
                section: "Replies".into(),
                change: RuleChange::Changed,
                owner_words: "Keep replies short.".into(),
                diff: vec![else_wire::rules::DiffLine {
                    op: else_wire::rules::DiffOp::Add,
                    text: "Keep replies short.".into(),
                }],
                undone_at: None,
            }
        );
        assert_eq!(serde_json::to_string(&stored).unwrap(), json);
    }

    #[test]
    fn rules_update_reads_the_undone_stamp_sql_adds() {
        let json = r#"{"version":3,"section":"Replies","change":"changed","owner_words":"Keep replies short.","diff":[],"undone_at":"2026-11-02T09:30:00.250+00:00"}"#;
        let stored: StoredRulesUpdate = serde_json::from_str(json).unwrap();
        let wire: RulesUpdate = (&stored).into();
        assert_eq!(
            wire.undone_at,
            Some("2026-11-02T09:30:00.250Z".parse().unwrap())
        );
    }

    #[test]
    fn rules_diff_reads_existing_json() {
        let json = r###"[{"op":"same","text":"## Replies"},{"op":"remove","text":"Send updates."},{"op":"add","text":"Send one update."}]"###;
        let stored: Vec<DiffLine> = serde_json::from_str(json).unwrap();
        let wire: Vec<else_wire::rules::DiffLine> = stored.iter().map(Into::into).collect();
        assert_eq!(
            wire,
            [
                else_wire::rules::DiffLine {
                    op: else_wire::rules::DiffOp::Same,
                    text: "## Replies".into(),
                },
                else_wire::rules::DiffLine {
                    op: else_wire::rules::DiffOp::Remove,
                    text: "Send updates.".into(),
                },
                else_wire::rules::DiffLine {
                    op: else_wire::rules::DiffOp::Add,
                    text: "Send one update.".into(),
                },
            ]
        );
        assert_eq!(serde_json::to_string(&stored).unwrap(), json);
    }
}
