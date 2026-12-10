-- A long command a bot started on the owner's machine (`host_job_start`).
-- A detached supervisor runs it outside the API's process tree and records
-- its end in files under <data dir>/host-jobs/<id>; `host_jobs.rs` copies
-- that here. A job is `starting` until a supervisor holds it, and
-- `cancelling` from a cancel request until the supervisor reports the end.
-- `lost` means the supervisor is gone without a record: the command may
-- have finished or may still run. The last four are terminal.
CREATE TABLE host_jobs (
    id BLOB NOT NULL PRIMARY KEY,
    bot_id BLOB NOT NULL REFERENCES bots (id),
    turn_id BLOB NOT NULL REFERENCES turns (id),
    attempt INTEGER NOT NULL,
    command TEXT NOT NULL CHECK (command <> '' AND length(CAST(command AS BLOB)) <= 8000),
    purpose TEXT NOT NULL CHECK (purpose <> '' AND length(CAST(purpose AS BLOB)) <= 800),
    status TEXT NOT NULL DEFAULT 'starting' CHECK (status IN (
        'starting', 'running', 'cancelling', 'completed', 'failed', 'cancelled', 'lost')),
    exit_code INTEGER,
    deadline TEXT NOT NULL,
    output_tail TEXT CHECK (length(CAST(output_tail AS BLOB)) <= 8000),
    -- When a running job's output_tail last changed; the card refreshes at
    -- most every 15 seconds.
    tail_at TEXT,
    error TEXT CHECK (length(CAST(error AS BLOB)) <= 2000),
    started_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%f+00:00', 'now')),
    finished_at TEXT,
    CHECK ((finished_at IS NOT NULL) = (status IN ('completed', 'failed', 'cancelled', 'lost')))
) STRICT;

-- One active job per bot and command: a repeated start returns the job
-- that already runs. Also how the supervisor loop finds active jobs.
CREATE UNIQUE INDEX host_jobs_active_command ON host_jobs (bot_id, command)
    WHERE status IN ('starting', 'running', 'cancelling');

-- A wait's job is now a row of `waitable_jobs`, in the bot's computer or
-- on the host, so `job_id` references no single table. Only
-- `computer_job_waits::create` inserts, after reading the job in the same
-- immediate transaction, and job rows are never deleted. Triggers and
-- views name the table in their bodies; the legacy rename keeps them
-- pointing at the rebuilt table.
PRAGMA legacy_alter_table = ON;

CREATE TABLE computer_job_waits_new (
    id BLOB PRIMARY KEY NOT NULL,
    bot_id BLOB NOT NULL REFERENCES bots (id),
    turn_id BLOB NOT NULL REFERENCES turns (id),
    attempt INTEGER NOT NULL,
    job_id BLOB NOT NULL,
    status TEXT NOT NULL DEFAULT 'pending'
        CHECK (status IN ('pending', 'settled', 'cancelled', 'stopped')),
    delivered_attempt INTEGER,
    created_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%f+00:00', 'now')),
    settled_at TEXT
) STRICT;

INSERT INTO computer_job_waits_new SELECT * FROM computer_job_waits;
DROP TABLE computer_job_waits;
ALTER TABLE computer_job_waits_new RENAME TO computer_job_waits;

PRAGMA legacy_alter_table = OFF;

CREATE UNIQUE INDEX computer_job_waits_attempt ON computer_job_waits (turn_id, attempt)
    WHERE attempt > 0;
CREATE INDEX computer_job_waits_job ON computer_job_waits (job_id) WHERE status = 'pending';

-- Every job a turn can wait on, and where it runs. A watcher's check is
-- its watcher's own. A column a wait shows or delivers is added here once.
CREATE VIEW waitable_jobs AS
    SELECT id, bot_id, 'computer' AS place, command, purpose, status, exit_code,
           output_tail, error, out_of_memory, started_at
    FROM guest_jobs WHERE id NOT IN (SELECT job_id FROM watcher_checks)
    UNION ALL
    SELECT id, bot_id, 'host', command, purpose, status, exit_code,
           output_tail, error, 0, started_at
    FROM host_jobs;

-- Each wait with its job. Joining `waitable_jobs` scans every job, since
-- SQLite cannot push a join key into a UNION ALL view; these keyed joins
-- read one row each. A job's id is in one table only.
CREATE VIEW job_waits AS
    SELECT w.id, w.bot_id, w.turn_id, w.job_id, w.status, w.delivered_attempt,
           w.created_at,
           CASE WHEN h.id IS NULL THEN 'computer' ELSE 'host' END AS place,
           coalesce(h.command, g.command) AS command,
           coalesce(h.purpose, g.purpose) AS purpose,
           coalesce(h.status, g.status) AS job_status,
           coalesce(h.exit_code, g.exit_code) AS exit_code,
           coalesce(h.output_tail, g.output_tail) AS output_tail,
           coalesce(h.error, g.error) AS error,
           coalesce(g.out_of_memory, 0) AS out_of_memory,
           coalesce(h.started_at, g.started_at) AS job_started_at,
           coalesce(h.bot_id, g.bot_id) AS job_bot_id
    FROM computer_job_waits w
    LEFT JOIN guest_jobs g ON g.id = w.job_id
    LEFT JOIN host_jobs h ON h.id = w.job_id;

-- The host twin of `guest_jobs_settle_waits` (0055); a change to how a
-- job's end settles its waits changes both. Whatever ends the job settles
-- its waits and requeues each waiting turn nothing else holds.
CREATE TRIGGER host_jobs_settle_waits AFTER UPDATE OF status ON host_jobs
WHEN OLD.status <> NEW.status AND NEW.status IN ('completed', 'failed', 'cancelled', 'lost') BEGIN
    UPDATE computer_job_waits SET status = 'settled',
        settled_at = strftime('%Y-%m-%dT%H:%M:%f+00:00', 'now')
    WHERE job_id = NEW.id AND status = 'pending';
    UPDATE turns SET status = 'queued', updated_at = strftime('%Y-%m-%dT%H:%M:%f+00:00', 'now')
    WHERE id IN (SELECT turn_id FROM computer_job_waits
                 WHERE job_id = NEW.id AND status = 'settled' AND delivered_attempt IS NULL)
      AND EXISTS (SELECT 1 FROM turns_continuable c WHERE c.id = turns.id);
END;
