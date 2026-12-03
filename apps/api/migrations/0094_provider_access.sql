-- How each provider CLI reaches its model API. A provider without a row
-- uses its direct login at revision 0. Gateway settings stay while the
-- provider is back on its direct login.
CREATE TABLE provider_access (
    provider TEXT PRIMARY KEY,
    mode TEXT NOT NULL CHECK (mode IN ('direct', 'proxy')),
    revision INTEGER NOT NULL CHECK (revision >= 1),
    base_url TEXT,
    credential_entry TEXT,
    credential_variable TEXT,
    added_models TEXT NOT NULL DEFAULT '[]',
    removed_models TEXT NOT NULL DEFAULT '[]',
    CHECK ((base_url IS NULL AND credential_entry IS NULL AND credential_variable IS NULL)
        OR (base_url IS NOT NULL AND credential_entry IS NOT NULL AND credential_variable IS NOT NULL)),
    CHECK (mode = 'direct' OR base_url IS NOT NULL)
);
