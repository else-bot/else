-- Tool calls a turn's provider reported starting, summed over its attempts.
-- Turns from before this release were never counted, so they read NULL;
-- later turns start at 0.
ALTER TABLE turns ADD COLUMN tool_calls INTEGER DEFAULT 0 CHECK (tool_calls >= 0);
UPDATE turns SET tool_calls = NULL;
