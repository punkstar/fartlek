-- The id of the user that the runner's directory was given to, under which the directory is deleted,
-- also when that user does not exist any more (RUN-98). NULL if it was given to nobody. Nobody wrote
-- it down for runners from before this, so if one of those has a directory, a person has to delete it.
ALTER TABLE runners ADD COLUMN uid INTEGER;
