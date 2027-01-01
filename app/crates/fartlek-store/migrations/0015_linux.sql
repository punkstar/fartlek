-- Whether the runner's jobs run in Linux machines (LNX-1), and what a person wants those to have
-- (LNX-3): sizes in bytes, and the time in seconds. NULL is what nobody said.
ALTER TABLE runners ADD COLUMN linux INTEGER NOT NULL DEFAULT 0 CHECK (linux IN (0, 1));
ALTER TABLE runners ADD COLUMN machine_cpus INTEGER;
ALTER TABLE runners ADD COLUMN machine_memory INTEGER;
ALTER TABLE runners ADD COLUMN machine_disk INTEGER;
ALTER TABLE runners ADD COLUMN machine_time_limit INTEGER;
