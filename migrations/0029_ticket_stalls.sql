-- Why a started ticket's worker stopped (quota used up, a failed turn, the
-- client exiting), and each time the ticket was moved to a new worker
-- session in the same checkout (docs/super-agent.md).
ALTER TABLE tickets ADD COLUMN stall TEXT;
ALTER TABLE tickets ADD COLUMN restarts TEXT NOT NULL DEFAULT '[]';
