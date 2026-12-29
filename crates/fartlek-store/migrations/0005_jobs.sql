-- The jobs that runners said they ran (RUN-80). A job stays when its runner is removed. Times are
-- milliseconds since 1970.
CREATE TABLE jobs (
    id INTEGER PRIMARY KEY,
    runner TEXT NOT NULL,
    name TEXT NOT NULL,
    started_at INTEGER NOT NULL,
    -- Neither while it runs.
    ended_at INTEGER,
    result TEXT,
    CHECK ((ended_at IS NULL) = (result IS NULL))
) STRICT;
CREATE INDEX jobs_started ON jobs (started_at, id);
CREATE INDEX jobs_ended ON jobs (ended_at);
CREATE INDEX jobs_runner ON jobs (runner, id);
-- A runner runs one job at a time.
CREATE UNIQUE INDEX jobs_running ON jobs (runner) WHERE ended_at IS NULL;

-- How far each runner's output was read, and what was made of it. It changes together with the
-- jobs, so that each of them is there once, wherever the daemon stops.
CREATE TABLE runner_output (
    runner TEXT PRIMARY KEY REFERENCES runners (name) ON DELETE CASCADE,
    seen TEXT NOT NULL,
    -- The number of the log's file, and the place in it.
    file INTEGER NOT NULL,
    place INTEGER NOT NULL
) STRICT, WITHOUT ROWID;
