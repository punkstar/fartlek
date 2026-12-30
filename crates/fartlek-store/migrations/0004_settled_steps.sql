-- Whether a step, once it is done, leaves the steps up to it as they are, whatever fails after it.
ALTER TABLE operation_steps ADD COLUMN settles INTEGER NOT NULL DEFAULT 0;
