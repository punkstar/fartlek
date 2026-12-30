-- The users that runners run their jobs as.
CREATE TABLE accounts (
    name TEXT PRIMARY KEY,
    kind TEXT NOT NULL,
    -- Two accounts for one user would not keep their runners apart (ACC-3).
    user TEXT NOT NULL UNIQUE
) STRICT, WITHOUT ROWID;

-- Before this, only pretend machines had runners, and an account was a name and nothing more.
-- Their users have the same names.
INSERT INTO accounts SELECT DISTINCT account, 'existing', account FROM runners;

-- From now on a runner's account exists, and stays for as long as the runner does (ACC-3,
-- ACC-14). SQLite cannot add that to a table, so the table is made again. Everything else about
-- it is as it was.
CREATE TABLE new_runners (
    -- Two runners never share a name, whatever their targets (RUN-1).
    name TEXT PRIMARY KEY,
    host TEXT NOT NULL,
    target_kind TEXT NOT NULL CHECK (target_kind IN ('repository', 'organisation')),
    target TEXT NOT NULL,
    account TEXT NOT NULL REFERENCES accounts (name),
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
INSERT INTO new_runners SELECT * FROM runners;
DROP TABLE runners;
ALTER TABLE new_runners RENAME TO runners;
CREATE INDEX runners_account ON runners (account);

-- What never changes after a runner was created (RUN-2). The code has no way to change it;
-- this makes a mistake there harmless.
CREATE TRIGGER runners_identity
    BEFORE UPDATE OF name, host, target_kind, target, account, runner_group, pool ON runners
BEGIN
    SELECT raise(ABORT, 'what a runner is cannot change');
END;
