-- A social connection created from a token remembers the request that
-- created it, so a retry returns that connection. `request_digest` is a
-- keyed digest of the provider, token, and instructions, so the same
-- request ID with a different payload is refused. Removing the connection
-- forgets its request, so the owner can connect the same token again.
ALTER TABLE social_connections ADD COLUMN request_id BLOB;
ALTER TABLE social_connections ADD COLUMN request_digest BLOB
    CHECK ((request_id IS NULL) = (request_digest IS NULL));
CREATE UNIQUE INDEX social_connections_request ON social_connections (request_id)
    WHERE request_id IS NOT NULL;
