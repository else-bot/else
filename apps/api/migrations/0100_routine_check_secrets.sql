-- The Vault entries a routine's check gets in its environment, as watchers
-- name theirs. Only a routine with a check names any.
ALTER TABLE routines ADD COLUMN check_secrets TEXT NOT NULL DEFAULT '[]' CHECK (
    json_valid(check_secrets) AND json_type(check_secrets) = 'array'
    AND (check_command IS NOT NULL OR check_secrets = '[]'));
