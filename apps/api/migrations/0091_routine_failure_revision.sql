-- Counts every failure recorded on a routine and never goes back, so an
-- owner's dismissal can name the failures it saw: one recorded since moves
-- the revision, and the dismissal is refused instead of clearing it.
ALTER TABLE routines ADD COLUMN failure_revision INTEGER NOT NULL DEFAULT 0
    CHECK (failure_revision >= 0);
