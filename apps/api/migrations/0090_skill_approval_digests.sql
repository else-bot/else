-- A keyed digest of the owner's approval (scope and key values), so a
-- repeated approval is accepted only when it matches the one kept.
-- Approvals settled before this column existed compare the scope and
-- whether keys were stored.
ALTER TABLE skill_installs ADD COLUMN approval_digest BLOB
    CHECK (approval_digest IS NULL OR status = 'installed');
