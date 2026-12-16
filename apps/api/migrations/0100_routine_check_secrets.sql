ALTER TABLE routines ADD COLUMN check_secrets TEXT NOT NULL DEFAULT '[]' CHECK (
    json_valid(check_secrets) AND json_type(check_secrets) = 'array'
    AND (check_command IS NOT NULL OR check_secrets = '[]'));
