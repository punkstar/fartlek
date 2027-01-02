-- What a Linux runner's jobs are built for (LNX-60). Every runner from before is for `arm64`.
ALTER TABLE runners ADD COLUMN arch TEXT NOT NULL DEFAULT 'arm64';
