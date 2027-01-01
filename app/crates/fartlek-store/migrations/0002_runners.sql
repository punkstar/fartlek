-- The runners that should exist, and what was last found out about each. Times are
-- milliseconds since 1970.
CREATE TABLE runners (
    -- Two runners never share a name, whatever their targets (RUN-1).
    name TEXT PRIMARY KEY,
    host TEXT NOT NULL,
    target_kind TEXT NOT NULL CHECK (target_kind IN ('repository', 'organisation')),
    target TEXT NOT NULL,
    account TEXT NOT NULL,
    runner_group TEXT,
    pool TEXT,
    run TEXT NOT NULL CHECK (run IN ('running', 'stopped')),
    state TEXT NOT NULL,
    -- Why it is blocked or failed, for programs and for people.
    reason TEXT,
    why TEXT,
    job TEXT,
    since INTEGER NOT NULL,
    registrations INTEGER NOT NULL
) STRICT, WITHOUT ROWID;

-- What never changes after a runner was created (RUN-2). The code has no way to change it;
-- this makes a mistake there harmless.
CREATE TRIGGER runners_identity
    BEFORE UPDATE OF name, host, target_kind, target, account, runner_group, pool ON runners
BEGIN
    SELECT raise(ABORT, 'what a runner is cannot change');
END;

CREATE TABLE runner_labels (
    runner TEXT NOT NULL REFERENCES runners (name) ON DELETE CASCADE,
    label TEXT NOT NULL,
    PRIMARY KEY (runner, label)
) STRICT, WITHOUT ROWID;

CREATE TABLE runner_env (
    runner TEXT NOT NULL REFERENCES runners (name) ON DELETE CASCADE,
    name TEXT NOT NULL,
    value TEXT NOT NULL,
    PRIMARY KEY (runner, name)
) STRICT, WITHOUT ROWID;
