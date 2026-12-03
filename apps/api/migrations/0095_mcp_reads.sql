-- What each bot last read of a shared MCP, so its installed-MCPs block can
-- say the skill is unchanged and list tool names instead of the bot
-- re-reading both on every turn. skill_digest is the digest of the skill and
-- documentation mcp_list returned; tools is the sorted tool names of the
-- last whole tools/list index, and tools_changed is set when a later whole
-- list, seen by any bot, differs from the names this bot read.
CREATE TABLE mcp_reads (
    bot_id BLOB NOT NULL REFERENCES bots (id),
    mcp_id TEXT NOT NULL CHECK (length(mcp_id) BETWEEN 1 AND 64),
    skill_digest TEXT CHECK (skill_digest IS NULL OR length(skill_digest) = 64),
    tools TEXT CHECK (tools IS NULL OR json_valid(tools)),
    tools_changed INTEGER NOT NULL DEFAULT 0 CHECK (tools_changed IN (0, 1)),
    PRIMARY KEY (bot_id, mcp_id)
) STRICT;

CREATE INDEX mcp_reads_mcp ON mcp_reads (mcp_id);
