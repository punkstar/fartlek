-- How often the storage root has gone since it was first there (STO-24), and how often it had when the
-- runner's process was last started. A process that runs with another number than the storage root's was
-- running when that went, so what it had open is gone.
ALTER TABLE storage ADD COLUMN losses INTEGER NOT NULL DEFAULT 0;
ALTER TABLE runners ADD COLUMN storage_losses INTEGER NOT NULL DEFAULT 0;
