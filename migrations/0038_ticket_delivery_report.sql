-- Only new deliveries can identify the exact ready report they accepted.
ALTER TABLE tickets ADD COLUMN delivery_report_id INTEGER REFERENCES agent_reports(id) ON DELETE SET NULL;
