-- The routine_update calls each turn made that changed the Vault entries
-- its routine's check reads, by the hash of their arguments, so a retry
-- whose first answer was lost still tells the bot to mention the entries.
-- Turns are never deleted, and such calls are rare, so every row is kept.
CREATE TABLE routine_update_requests (
    turn_id BLOB NOT NULL REFERENCES turns (id),
    routine_id BLOB NOT NULL REFERENCES routines (id),
    request_hash BLOB NOT NULL CHECK (length(request_hash) = 32),
    PRIMARY KEY (turn_id, routine_id, request_hash)
) STRICT;
