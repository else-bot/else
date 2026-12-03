//! What each bot last read of a shared MCP: the digest of the skill
//! `mcp_list` returned and the tool names of its last whole `tools/list`
//! index. A turn compares them with the installed package, so a bot skips
//! reads whose answer it already has and learns when one changed.

use std::collections::HashMap;

use sqlx::SqlitePool;
use uuid::Uuid;

/// One bot's memory of one MCP.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Read {
    /// The skill digest the bot last read, if it read one.
    pub skill_digest: Option<String>,
    pub tools: Option<ToolsRead>,
}

/// Tool names from the bot's last whole index, sorted.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ToolsRead {
    pub names: Vec<String>,
    /// A later whole list, seen by any bot, differs from `names`.
    pub changed: bool,
}

/// Records the skill `bot_id` read. A different skill than the one it read
/// before drops the tool names it read with the old one, since a replaced
/// installation may serve other tools.
pub async fn record_skill(
    pool: &SqlitePool,
    bot_id: Uuid,
    mcp_id: &str,
    digest: &str,
) -> Result<(), sqlx::Error> {
    sqlx::query(
        "INSERT INTO mcp_reads (bot_id, mcp_id, skill_digest) VALUES (?, ?, ?)
         ON CONFLICT (bot_id, mcp_id) DO UPDATE SET
             tools = CASE WHEN skill_digest IS NULL OR skill_digest = excluded.skill_digest
                     THEN tools END,
             tools_changed = CASE WHEN skill_digest IS NULL OR skill_digest = excluded.skill_digest
                             THEN tools_changed ELSE 0 END,
             skill_digest = excluded.skill_digest",
    )
    .bind(bot_id)
    .bind(mcp_id)
    .bind(digest)
    .execute(pool)
    .await?;
    Ok(())
}

/// Records a whole tool list of `mcp_id`. `reader` read it as its index and
/// now holds these names; every other bot holding names is flagged when its
/// names differ. A list seen without a reader (an error lookup) only flags.
pub async fn record_tools(
    pool: &SqlitePool,
    reader: Option<Uuid>,
    mcp_id: &str,
    mut names: Vec<String>,
) -> Result<(), sqlx::Error> {
    names.sort();
    names.dedup();
    let tools = serde_json::to_string(&names).map_err(|e| sqlx::Error::Encode(e.into()))?;
    let mut tx = pool.begin_with("BEGIN IMMEDIATE").await?;
    sqlx::query(
        "UPDATE mcp_reads SET tools_changed = (tools <> ?1)
         WHERE mcp_id = ?2 AND tools IS NOT NULL AND bot_id IS NOT ?3",
    )
    .bind(&tools)
    .bind(mcp_id)
    .bind(reader)
    .execute(&mut *tx)
    .await?;
    if let Some(bot_id) = reader {
        sqlx::query(
            "INSERT INTO mcp_reads (bot_id, mcp_id, tools) VALUES (?, ?, ?)
             ON CONFLICT (bot_id, mcp_id) DO UPDATE SET tools = excluded.tools, tools_changed = 0",
        )
        .bind(bot_id)
        .bind(mcp_id)
        .bind(&tools)
        .execute(&mut *tx)
        .await?;
    }
    tx.commit().await
}

/// Every MCP `bot_id` has read, by MCP id.
pub async fn for_bot(
    pool: &SqlitePool,
    bot_id: Uuid,
) -> Result<HashMap<String, Read>, sqlx::Error> {
    let rows: Vec<(String, Option<String>, Option<String>, bool)> = sqlx::query_as(
        "SELECT mcp_id, skill_digest, tools, tools_changed FROM mcp_reads WHERE bot_id = ?",
    )
    .bind(bot_id)
    .fetch_all(pool)
    .await?;
    Ok(rows
        .into_iter()
        .map(|(mcp_id, skill_digest, tools, changed)| {
            let tools = tools
                .and_then(|text| serde_json::from_str(&text).ok())
                .map(|names| ToolsRead { names, changed });
            (
                mcp_id,
                Read {
                    skill_digest,
                    tools,
                },
            )
        })
        .collect())
}
