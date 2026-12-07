-- An endpoint the person paused: JSON {at, reason?, until?}, or NULL while it
-- is enabled. Its configuration and key stay as they were.
ALTER TABLE endpoint_profiles ADD COLUMN disabled TEXT;
