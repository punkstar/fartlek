-- The storage root (STO-1, STO-11). There is one, and it is there once the daemon has started for the
-- first time.
CREATE TABLE storage (
    one INTEGER PRIMARY KEY CHECK (one = 1),
    -- What its marker file says.
    id TEXT NOT NULL,
    path TEXT NOT NULL,
    -- The volume it was on when it became the storage root, by the operating system's name for it.
    volume TEXT NOT NULL
) STRICT;
