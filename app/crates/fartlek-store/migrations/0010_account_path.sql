-- The PATH that the account's runners start with (ACC-30). NULL is the default one.
ALTER TABLE accounts ADD COLUMN path TEXT;
