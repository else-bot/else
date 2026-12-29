-- Whether the owner lets bots use a provider. A provider without a row is
-- on, and one that is off keeps its access settings.
ALTER TABLE provider_access ADD COLUMN switch TEXT NOT NULL DEFAULT 'on'
    CHECK (switch IN ('on', 'off'));
