-- guest_jobs.output_tail is capped at 8,000 bytes; a routine's check keeps
-- up to 64 KB of its output here for its run's turn.
CREATE TABLE guest_job_outputs (
    job_id BLOB NOT NULL PRIMARY KEY REFERENCES guest_jobs (id),
    keep_bytes INTEGER NOT NULL CHECK (keep_bytes BETWEEN 1 AND 65536),
    output TEXT CHECK (length(CAST(output AS BLOB)) <= keep_bytes)
);
