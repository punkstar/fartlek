-- Work in progress, and what finished in the last 7 days (DMN-42, DMN-44). Times are
-- milliseconds since 1970.
CREATE TABLE operations (
    id INTEGER PRIMARY KEY,
    kind TEXT NOT NULL,
    request TEXT NOT NULL,
    what TEXT NOT NULL,
    subject_kind TEXT NOT NULL,
    subject_name TEXT NOT NULL,
    requested_by_uid INTEGER NOT NULL,
    requested_by_name TEXT NOT NULL,
    state TEXT NOT NULL CHECK (state IN ('running', 'undoing', 'succeeded', 'failed')),
    failure_reason TEXT,
    failure_why TEXT,
    failure_next TEXT,
    failed_step TEXT,
    started_at INTEGER NOT NULL,
    finished_at INTEGER,
    CHECK ((finished_at IS NULL) = (state IN ('running', 'undoing')))
) STRICT;

-- One operation at a time may change a given thing (DMN-41). The daemon sees to that before
-- it gets here; this makes a mistake there harmless.
CREATE UNIQUE INDEX operations_in_progress ON operations (subject_kind, subject_name)
    WHERE finished_at IS NULL;

CREATE TABLE operation_steps (
    operation_id INTEGER NOT NULL REFERENCES operations (id) ON DELETE CASCADE,
    position INTEGER NOT NULL,
    name TEXT NOT NULL,
    title TEXT NOT NULL,
    -- Whether it can be run again after the daemon restarted. One that needs what only the
    -- stopped daemon knew cannot (DMN-43).
    survives_restart INTEGER NOT NULL,
    can_undo INTEGER NOT NULL,
    state TEXT NOT NULL
        CHECK (state IN ('pending', 'running', 'done', 'failed', 'undoing', 'undone')),
    started_at INTEGER,
    ended_at INTEGER,
    PRIMARY KEY (operation_id, position)
) STRICT, WITHOUT ROWID;

-- The highest number an operation has had, so that none is ever used twice, even after the
-- operation is deleted.
CREATE TABLE last_operation (
    only_row INTEGER PRIMARY KEY CHECK (only_row = 1),
    id INTEGER NOT NULL
) STRICT;
INSERT INTO last_operation VALUES (1, 0);
