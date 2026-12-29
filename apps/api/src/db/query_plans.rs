//! Regression tests for SQLite query plans of polled statements and the
//! `bot_list_state` version counter.

use sqlx::SqlitePool;
use uuid::Uuid;

use super::{bots, installation, turns};

async fn migrated_pool() -> SqlitePool {
    let pool = sqlx::sqlite::SqlitePoolOptions::new()
        .max_connections(1)
        .connect("sqlite::memory:")
        .await
        .unwrap();
    super::migrate(&pool).await.unwrap();
    pool
}

async fn plan(pool: &SqlitePool, sql: &str) -> Vec<String> {
    let rows: Vec<(i64, i64, i64, String)> =
        sqlx::query_as(sqlx::AssertSqlSafe(format!("EXPLAIN QUERY PLAN {sql}")))
            .fetch_all(pool)
            .await
            .unwrap_or_else(|err| panic!("EXPLAIN QUERY PLAN failed for `{sql}`: {err}"));
    rows.into_iter().map(|(_, _, _, detail)| detail).collect()
}

/// True when a plan detail line is a bare table scan (`SCAN <table>` without
/// `USING ... INDEX`) of a real table (ignoring virtual/co-routine/subquery
/// sources), or builds an automatic index on the fly.
fn is_unindexed_scan(detail: &str, allowed_scan_aliases: &[&str]) -> bool {
    if detail.contains("AUTOMATIC ") {
        return true;
    }
    let Some(rest) = detail.strip_prefix("SCAN ") else {
        return false;
    };
    if rest.contains(" USING ")
        || rest.starts_with("(subquery-")
        || rest.contains(" VIRTUAL TABLE ")
    {
        return false;
    }
    let alias = rest.split_whitespace().next().unwrap_or("");
    !allowed_scan_aliases.contains(&alias)
}

#[tokio::test]
async fn polled_queries_do_not_scan_growing_tables() {
    let pool = migrated_pool().await;

    let bots_list_sql = format!(
        "{} WHERE b.status = 'active' OR (1 AND b.status = 'deleting')
         ORDER BY b.created_at, b.id",
        bots::SELECT_BOT
    );
    let bots_plan = plan(&pool, &bots_list_sql).await;
    for line in &bots_plan {
        assert!(
            !is_unindexed_scan(line, &["w", "j", "g"]),
            "bots::list has an unindexed scan or automatic index: {line}\nfull plan:\n{}",
            bots_plan.join("\n")
        );
    }
    assert!(
        bots_plan
            .iter()
            .any(|l| l.contains("turns_active_or_waiting")),
        "bots::list must use turns_active_or_waiting:\n{}",
        bots_plan.join("\n")
    );
    assert!(
        bots_plan
            .iter()
            .any(|l| l.contains("bot_events_bot_updated")),
        "bots::list must use bot_events_bot_updated:\n{}",
        bots_plan.join("\n")
    );
    assert!(
        bots_plan
            .iter()
            .any(|l| l.contains("outgoing_drafts_bot_pending")),
        "bots::list must use outgoing_drafts_bot_pending:\n{}",
        bots_plan.join("\n")
    );

    let polled: &[(&str, String, &str)] = &[
        (
            "turns::cancelling",
            "SELECT id FROM turns WHERE status = 'cancelling'".into(),
            "turns_cancelling",
        ),
        (
            "turns::settle_orphans",
            format!(
                "SELECT id, bot_id FROM turns WHERE status IN {} AND NOT ({})",
                turns::ACTIVE_STATUSES,
                super::in_ids("id", "'[]'")
            ),
            "turns_one_active_per_bot",
        ),
        (
            "turns::settle_deferred",
            "SELECT t.id FROM turns t JOIN bots b ON b.id = t.bot_id
             WHERE t.deferred = 1 AND t.status = 'queued'
               AND b.status = 'active' AND NOT b.cancel_pending
             ORDER BY t.turn_no"
                .into(),
            "turns_deferred",
        ),
        (
            "routines::review_ended",
            format!(
                "SELECT rr.id, rr.review_failures FROM routine_runs rr JOIN turns t ON t.id = rr.turn_id
                 WHERE NOT rr.reviewed AND rr.turn_id IS NOT NULL
                   AND t.status IN {} ORDER BY rr.due_at, rr.id LIMIT 32",
                turns::ENDED_STATUSES
            ),
            "routine_runs_unreviewed",
        ),
        (
            "routines::settle_checks",
            "SELECT rr.id FROM routine_runs rr JOIN guest_jobs j ON j.id = rr.check_job_id
             WHERE rr.check_job_id IS NOT NULL AND rr.turn_id IS NULL AND rr.skip_reason IS NULL
               AND j.status IN ('completed', 'failed', 'cancelled', 'lost')
             ORDER BY rr.due_at, rr.id LIMIT 32"
                .into(),
            "sqlite_autoindex_routine_runs_2",
        ),
        (
            "routines::prune_outputs",
            "SELECT o.job_id FROM guest_job_outputs o
             WHERE NOT o.pruned
               AND EXISTS (SELECT 1 FROM routine_runs rr WHERE rr.check_job_id = o.job_id)
               AND NOT EXISTS (
                   SELECT 1 FROM routine_runs rr JOIN routines r ON r.id = rr.routine_id
                   WHERE rr.check_job_id = o.job_id
                     AND (NOT (rr.skip_reason IS NOT NULL OR rr.reviewed)
                          OR (r.deleted_at IS NULL
                              AND (SELECT count(*) FROM (SELECT 1 FROM routine_runs x
                                                         WHERE x.routine_id = rr.routine_id
                                                           AND x.due_at > rr.due_at LIMIT 20)) < 20)))"
                .into(),
            "guest_job_outputs_unpruned",
        ),
        (
            "routines::admit_due",
            "SELECT r.id FROM routines r JOIN bots b ON b.id = r.bot_id
             WHERE r.next_due_at IS NOT NULL AND r.next_due_at <= '2026-01-01'
               AND b.status = 'active' AND NOT b.cancel_pending
             ORDER BY r.next_due_at, r.id LIMIT 32"
                .into(),
            "routines_due",
        ),
        (
            "watchers::overdue",
            "SELECT id FROM watchers WHERE status IN ('waiting', 'checking') AND watch_until <= '2026-01-01'"
                .into(),
            "watchers_active",
        ),
        (
            "watchers::due",
            "SELECT w.id FROM watchers w JOIN bots b ON b.id = w.bot_id
             WHERE w.status = 'waiting' AND w.next_check_at <= '2026-01-01' AND w.watch_until > '2026-01-01'
               AND b.status = 'active' AND NOT b.cancel_pending
             ORDER BY w.next_check_at, w.id LIMIT 32"
                .into(),
            "watchers_due",
        ),
        (
            "watchers::settle_checks",
            "SELECT w.id FROM watchers w JOIN guest_jobs j ON j.id = w.check_job_id
             WHERE w.status = 'checking' AND j.status IN ('completed', 'failed', 'cancelled', 'lost')
             LIMIT 32"
                .into(),
            "watchers_checking",
        ),
        (
            "watchers::deliver_wakes",
            "SELECT w.id FROM watchers w JOIN bots b ON b.id = w.bot_id
             WHERE w.status = 'waking' AND (w.wake_after IS NULL OR w.wake_after <= '2026-01-01')
               AND b.status = 'active' AND NOT b.cancel_pending
             ORDER BY coalesce(w.wake_after, w.ended_at), w.id LIMIT 32"
                .into(),
            "watchers_waking",
        ),
        (
            "webhooks::admit_requested",
            "SELECT w.id FROM webhooks w JOIN bots b ON b.id = w.bot_id
             WHERE w.requested_at IS NOT NULL AND (w.not_before IS NULL OR w.not_before <= '2026-01-01')
               AND b.status = 'active' AND NOT b.cancel_pending
             ORDER BY w.requested_at, w.id LIMIT 32"
                .into(),
            "webhooks_requested",
        ),
        (
            "inbound::admit_pending::<Mail>",
            "SELECT d.bot_id, d.account_id FROM connector_deliveries d
             JOIN bots b ON b.id = d.bot_id JOIN connector_accounts a ON a.id = d.account_id
             WHERE d.status = 'pending' AND b.status = 'active' AND NOT b.cancel_pending
               AND a.state = 'active'
             GROUP BY d.bot_id, d.account_id ORDER BY min(d.created_at), d.bot_id, d.account_id LIMIT 128"
                .into(),
            "connector_deliveries_pending",
        ),
        (
            "inbound::admit_pending::<Social>",
            "SELECT d.bot_id, d.connection_id FROM social_deliveries d
             JOIN bots b ON b.id = d.bot_id JOIN social_connections a ON a.id = d.connection_id
             WHERE d.status = 'pending' AND b.status = 'active' AND NOT b.cancel_pending
               AND a.state = 'active'
             GROUP BY d.bot_id, d.connection_id ORDER BY min(d.created_at), d.bot_id, d.connection_id LIMIT 128"
                .into(),
            "social_deliveries_pending",
        ),
        (
            "mcp_waits::due",
            "SELECT id, mcp_id FROM mcp_waits
             WHERE status = 'pending' AND next_check_at <= '2026-01-01' AND deadline_at > '2026-01-01'"
                .into(),
            "mcp_waits_due",
        ),
        (
            "mcp_waits::expire",
            "SELECT turn_id, bot_id FROM mcp_waits
             WHERE status = 'pending' AND deadline_at <= '2026-01-01'"
                .into(),
            "mcp_waits_due",
        ),
    ];

    for (name, sql, expected_index) in polled {
        let lines = plan(&pool, sql).await;
        for line in &lines {
            assert!(
                !is_unindexed_scan(line, &[]),
                "{name} has an unindexed scan or automatic index: {line}\nfull plan:\n{}",
                lines.join("\n")
            );
        }
        assert!(
            lines.iter().any(|l| l.contains(expected_index)),
            "{name} should use {expected_index}:\n{}",
            lines.join("\n")
        );
    }
}

#[tokio::test]
async fn bot_list_version_skips_unrelated_writes_and_tracks_list_changes() {
    let pool = migrated_pool().await;
    installation::setup(&pool).await.unwrap();
    let bot_id: Uuid = sqlx::query_scalar("SELECT default_bot_id FROM installation")
        .fetch_one(&pool)
        .await
        .unwrap();
    let conv_id: Uuid =
        sqlx::query_scalar("SELECT id FROM conversations WHERE bot_id = ?1 AND kind = 'owner'")
            .bind(bot_id)
            .fetch_one(&pool)
            .await
            .unwrap();
    let turn_id = Uuid::new_v4();
    let item_id = Uuid::new_v4();
    sqlx::query(
        "INSERT INTO turns (id, bot_id, conversation_id, request_id, request_hash, turn_no,
                            owner_item_id, provider_id, status)
         VALUES (?1, ?2, ?3, ?4, ?5, 100, ?6, 'synthetic', 'queued')",
    )
    .bind(turn_id)
    .bind(bot_id)
    .bind(conv_id)
    .bind(Uuid::new_v4())
    .bind(&[0u8; 32][..])
    .bind(item_id)
    .execute(&pool)
    .await
    .unwrap();

    let baseline = bots::list_version(&pool).await.unwrap();

    // Unrelated writes must not bump bot_list_state.version.
    sqlx::query("UPDATE turns SET tool_calls = tool_calls + 1 WHERE id = ?1")
        .bind(turn_id)
        .execute(&pool)
        .await
        .unwrap();
    sqlx::query("UPDATE bots SET last_event_seq = last_event_seq + 1 WHERE id = ?1")
        .bind(bot_id)
        .execute(&pool)
        .await
        .unwrap();
    let seq: i64 = sqlx::query_scalar("SELECT last_event_seq FROM bots WHERE id = ?1")
        .bind(bot_id)
        .fetch_one(&pool)
        .await
        .unwrap();
    sqlx::query(
        "INSERT INTO bot_events (bot_id, seq, kind, data) VALUES (?1, ?2, 'item.delta', '{}')",
    )
    .bind(bot_id)
    .bind(seq)
    .execute(&pool)
    .await
    .unwrap();
    assert_eq!(
        bots::list_version(&pool).await.unwrap(),
        baseline,
        "tool_calls, last_event_seq, and item.delta must not invalidate the bot list"
    );

    // Relevant writes must bump bot_list_state.version.
    sqlx::query("UPDATE turns SET status = 'running' WHERE id = ?1")
        .bind(turn_id)
        .execute(&pool)
        .await
        .unwrap();
    let after_status = bots::list_version(&pool).await.unwrap();
    assert!(after_status > baseline, "turn status change bumps version");

    sqlx::query("UPDATE conversations SET marked_unread = 1 WHERE id = ?1")
        .bind(conv_id)
        .execute(&pool)
        .await
        .unwrap();
    let after_read = bots::list_version(&pool).await.unwrap();
    assert!(after_read > after_status, "read state change bumps version");

    sqlx::query(
        "INSERT INTO bot_events (bot_id, seq, kind, data) VALUES (?1, ?2, 'bot.updated', '{}')",
    )
    .bind(bot_id)
    .bind(seq + 1)
    .execute(&pool)
    .await
    .unwrap();
    let after_event = bots::list_version(&pool).await.unwrap();
    assert!(after_event > after_read, "bot.updated event bumps version");
}
