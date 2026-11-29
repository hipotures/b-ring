-- Where a file came from (see ring/0002_source.sql): read on this device
-- before uploading, or taken from the Ring's index.
ALTER TABLE entries ADD COLUMN source TEXT;
