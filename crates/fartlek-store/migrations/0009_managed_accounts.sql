-- What there is to know about an account that Fartlek manages (ACC-1). All three are NULL for one that
-- somebody else's user stands behind.
--
-- How far it has come: creating, ready or deleting.
ALTER TABLE accounts ADD COLUMN state TEXT;
-- What its user carries, by which it is known to be Fartlek's own (ACC-21).
ALTER TABLE accounts ADD COLUMN mark TEXT;
-- The id of its user, under which its home is deleted. NULL also until there is a user.
ALTER TABLE accounts ADD COLUMN uid INTEGER;
