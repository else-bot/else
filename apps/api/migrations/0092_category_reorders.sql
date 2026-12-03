-- The reorders the owner's clients sent, by request ID, so a resend after
-- a lost answer is recognized by its ID and changes nothing, even when
-- another client moved the categories in between. Every receipt is kept:
-- a forgotten one would let a late resend undo a newer order, and the
-- owner reorders by hand, so the table stays small.
CREATE TABLE category_reorders (
    request_id BLOB NOT NULL PRIMARY KEY,
    payload_hash BLOB NOT NULL CHECK (length(payload_hash) = 32)
) STRICT;
