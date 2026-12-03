-- A social connection created from a token remembers the request that
-- created it, so a retry returns that connection. `request_digest` covers
-- the provider, the bot the token belongs to, and the instructions, so the
-- same request ID with a different payload is refused.
ALTER TABLE social_connections ADD COLUMN request_id BLOB;
ALTER TABLE social_connections ADD COLUMN request_digest BLOB
    CHECK ((request_id IS NULL) = (request_digest IS NULL));
CREATE UNIQUE INDEX social_connections_request ON social_connections (request_id)
    WHERE request_id IS NOT NULL;
