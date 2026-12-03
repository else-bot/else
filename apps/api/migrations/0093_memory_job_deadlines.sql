-- Summary attempts of a memory job that ran past their deadline. A job with
-- any is summarized with the provider's quickest setting from then on, so
-- the same slow request is not repeated.
ALTER TABLE memory_job ADD COLUMN deadlines INTEGER NOT NULL DEFAULT 0 CHECK (deadlines >= 0);
