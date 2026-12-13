-- The job queue: one row per job, and one per recurring schedule.

CREATE TABLE sokkel_jobs (
    id           uuid PRIMARY KEY,
    queue        text NOT NULL,
    kind         text NOT NULL,
    payload      jsonb NOT NULL,
    -- Higher runs first among jobs that are due.
    priority     integer NOT NULL DEFAULT 0,
    state        text NOT NULL DEFAULT 'queued'
                 CHECK (state IN ('queued', 'running', 'done', 'failed', 'cancelled')),
    -- Not before this time.
    run_at       timestamptz NOT NULL DEFAULT now(),
    -- Attempts started so far, this one included while running.
    attempts     integer NOT NULL DEFAULT 0 CHECK (attempts >= 0),
    max_attempts integer NOT NULL CHECK (max_attempts >= 1),
    last_error   text,
    -- At most one queued or running job per kind holds a key.
    unique_key   text,
    -- The lease: which worker runs the job, until when it may, and a
    -- token new with each claim, which the worker's writes must match.
    locked_by    text,
    locked_until timestamptz,
    lease_id     uuid,
    created_at   timestamptz NOT NULL DEFAULT now(),
    updated_at   timestamptz NOT NULL DEFAULT now(),
    started_at   timestamptz,
    finished_at  timestamptz
);

-- What a worker claims next.
CREATE INDEX sokkel_jobs_due ON sokkel_jobs (queue, priority DESC, run_at, id)
    WHERE state = 'queued';

-- Leases that may have expired.
CREATE INDEX sokkel_jobs_leases ON sokkel_jobs (locked_until)
    WHERE state = 'running';

-- De-duplication: one live job per kind and key.
CREATE UNIQUE INDEX sokkel_jobs_unique_key ON sokkel_jobs (kind, unique_key)
    WHERE unique_key IS NOT NULL AND state IN ('queued', 'running');

-- Finished jobs, for listing and purging.
CREATE INDEX sokkel_jobs_finished ON sokkel_jobs (state, finished_at)
    WHERE state IN ('done', 'failed', 'cancelled');

-- Wake idle workers when a job becomes queued. NOTIFY is sent when the
-- transaction commits, and not at all if it rolls back.
CREATE FUNCTION sokkel_jobs_notify() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
    PERFORM pg_notify('sokkel_jobs', NEW.queue);
    RETURN NULL;
END
$$;

CREATE TRIGGER sokkel_jobs_queued
    AFTER INSERT OR UPDATE OF state ON sokkel_jobs
    FOR EACH ROW WHEN (NEW.state = 'queued')
    EXECUTE FUNCTION sokkel_jobs_notify();

-- Recurring jobs: the next run of each, advanced by whichever worker
-- enqueues it.
CREATE TABLE sokkel_jobs_schedules (
    name         text PRIMARY KEY,
    -- `every 3600s` or `cron 0 3 * * *`.
    spec         text NOT NULL,
    kind         text NOT NULL,
    queue        text NOT NULL,
    payload      jsonb NOT NULL,
    priority     integer NOT NULL,
    max_attempts integer NOT NULL CHECK (max_attempts >= 1),
    next_run_at  timestamptz NOT NULL,
    updated_at   timestamptz NOT NULL DEFAULT now()
);
