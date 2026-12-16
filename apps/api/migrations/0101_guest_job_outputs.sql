-- The longer end of its output a job keeps once it ends, beyond the 4,000
-- bytes output_tail holds: only for a job reserved to keep more, such as a
-- routine's check, whose run's turn reads it.
CREATE TABLE guest_job_outputs (
    job_id BLOB NOT NULL PRIMARY KEY REFERENCES guest_jobs (id),
    keep_bytes INTEGER NOT NULL CHECK (keep_bytes BETWEEN 1 AND 65536),
    output TEXT CHECK (length(CAST(output AS BLOB)) <= keep_bytes)
);
