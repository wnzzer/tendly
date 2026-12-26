-- The person decided to go on with a run that was interrupted on another
-- machine: the message is sent with `resume: true`. It is written down because
-- that machine may be away, or Tendly end, before it is sent. Nothing goes on
-- without it.
ALTER TABLE remote_dispatch_messages ADD COLUMN resume INTEGER NOT NULL DEFAULT 0;
