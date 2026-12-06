-- Why Tendly stopped a session on its own (an idle worker or reviewer put to
-- sleep), shown beside the stopped session until it next changes status.
ALTER TABLE sessions ADD COLUMN stop_reason TEXT;
