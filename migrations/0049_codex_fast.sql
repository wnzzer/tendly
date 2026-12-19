-- A linked worker reads the ticket choice. Other chats own their choice.
ALTER TABLE tickets ADD COLUMN codex_fast INTEGER NOT NULL DEFAULT 0;
ALTER TABLE sessions ADD COLUMN codex_fast INTEGER NOT NULL DEFAULT 0;
