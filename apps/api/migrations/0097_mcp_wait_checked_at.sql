-- When an MCP wait's status was last checked, so a stalled wait shows in
-- the bot's jobs block. Waits from before this column have none until
-- their next check.
ALTER TABLE mcp_waits ADD COLUMN checked_at TEXT;
