-- The findings about accounts that somebody accepted (ACC-51). They go with the account.
CREATE TABLE accepted (
    rule TEXT NOT NULL,
    account TEXT NOT NULL REFERENCES accounts (name) ON DELETE CASCADE,
    -- Who it was, as the system knew them, and when.
    uid INTEGER NOT NULL,
    user TEXT NOT NULL,
    at INTEGER NOT NULL,
    PRIMARY KEY (rule, account)
) STRICT, WITHOUT ROWID;

-- What they saw: the targets that share the account, or its home.
CREATE TABLE accepted_covers (
    rule TEXT NOT NULL,
    account TEXT NOT NULL,
    covers TEXT NOT NULL,
    PRIMARY KEY (rule, account, covers),
    FOREIGN KEY (rule, account) REFERENCES accepted (rule, account) ON DELETE CASCADE
) STRICT, WITHOUT ROWID;
