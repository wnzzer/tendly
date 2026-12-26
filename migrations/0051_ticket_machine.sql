-- The paired machine a ticket's worker runs on, by its pairing id. NULL, as
-- every ticket from before this column has, is this machine.
ALTER TABLE tickets ADD COLUMN machine TEXT;
