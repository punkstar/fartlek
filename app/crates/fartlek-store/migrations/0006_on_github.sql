-- Whether GitHub may have a registration that this runner made. Without one, a runner that GitHub
-- lists by its name is another machine's, and is not to be removed with this one.
ALTER TABLE runners ADD COLUMN on_github INTEGER NOT NULL DEFAULT 1;
-- Until now nothing could register a runner twice, so one that was refused has none.
UPDATE runners SET on_github = 0
    WHERE registrations = 0 OR state = 'failed' AND reason = 'registration-refused';
