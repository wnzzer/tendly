-- A ticket may hand over a release. The server has known the deliverable
-- since risk tiers (0042), but the table still had 0026's list, so every
-- release ticket was refused, in new databases and upgraded ones alike.
--
-- Only the CHECK's text changes and no stored row can break a wider list, so
-- the definition is edited in place, as SQLite describes for changes that do
-- not touch the content (lang_altertable.html, section 7). Rebuilding the
-- table would drop its triggers and, with foreign keys on, delete what
-- refers to tickets: progress notes and worktrees.
--
-- migrations.rs runs this between writable_schema ON and OFF, and only where
-- the definition lacks it; the schema version stays as it is.
UPDATE sqlite_schema
SET sql = replace(sql,
    'deliverable IN (''code'', ''file'', ''conclusion'', ''external'')',
    'deliverable IN (''code'', ''file'', ''conclusion'', ''external'', ''release'')')
WHERE type = 'table' AND name = 'tickets';
