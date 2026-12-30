-- Since when nobody has known whether the runner runs a job, because part of what it printed was missed
-- (RUN-99), in milliseconds since 1970. It counts only while the runner is busy or draining and `job` is
-- NULL, which was never so before.
ALTER TABLE runners ADD COLUMN unsure_since INTEGER;
