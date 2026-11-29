-- The files that reached a Ring last: the Ring numbers its files in the
-- order it gets them (`remote_file_id`), so "recently added" walks this
-- index backwards and stops after a page.
CREATE INDEX entries_added ON entries(ring_id, remote_file_id);
