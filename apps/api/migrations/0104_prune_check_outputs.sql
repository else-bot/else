-- A pruned output has dropped its text; its row stays until the computer
-- has removed the job's directory.
ALTER TABLE guest_job_outputs
    ADD COLUMN pruned INTEGER NOT NULL DEFAULT false CHECK (NOT pruned OR output IS NULL);

CREATE INDEX guest_job_outputs_pruned ON guest_job_outputs (job_id) WHERE pruned;

CREATE INDEX routine_runs_check_job ON routine_runs (check_job_id)
    WHERE check_job_id IS NOT NULL;
