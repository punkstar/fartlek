-- Whether the runner works inside the desktop session of its account's user (GUI-1).
ALTER TABLE runners ADD COLUMN gui INTEGER NOT NULL DEFAULT 0 CHECK (gui IN (0, 1));
