-- The label that a runner's registrations on GitHub are known by (RUN-26). A runner from before
-- there were marks gets one now. Its registration does not carry it, and so is not taken for its
-- own any more.
ALTER TABLE runners ADD COLUMN mark TEXT NOT NULL DEFAULT '';
UPDATE runners SET mark = 'fartlek-' || lower(hex(randomblob(8)));

-- A person's label never starts as a mark does.
DELETE FROM runner_labels WHERE label LIKE 'fartlek-%';

-- A mark never changes either.
DROP TRIGGER runners_identity;
CREATE TRIGGER runners_identity
    BEFORE UPDATE OF name, host, target_kind, target, account, runner_group, pool, mark ON runners
BEGIN
    SELECT raise(ABORT, 'what a runner is cannot change');
END;
