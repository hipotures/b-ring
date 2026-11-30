-- Hidden: the tag that hides files (and, by folder, whole folders) on the
-- devices until they show hidden files for a while. See docs/ARCHITECTURE.md
-- §2.1 (Tags).
--
-- It is a tag of kind 'common' (the kind CHECK cannot grow without
-- rebuilding `tags`, which its foreign keys would empty) marked by
-- meta 'hidden_tag'; the index sends it with kind 'hidden'. Lists of tags
-- and the tag filter leave it out; like the Trash it goes on files by hand
-- and on whole folders, never by rule.
--
-- A tag already named "Hidden" becomes it, files and all; its files get new
-- seqs so the Moons see the change.
CREATE TEMP TABLE hidden_was AS SELECT id FROM tags WHERE name = 'Hidden' COLLATE NOCASE LIMIT 1;
UPDATE tags SET name = 'Hidden' WHERE id IN (SELECT id FROM temp.hidden_was);
DELETE FROM tag_rules WHERE via = 'rule' AND tag_id IN (SELECT id FROM temp.hidden_was);
INSERT INTO tags (name, created_at)
  SELECT 'Hidden', CAST(strftime('%s', 'now') AS INTEGER)
  WHERE NOT EXISTS (SELECT 1 FROM temp.hidden_was);
INSERT OR REPLACE INTO meta (key, value)
  SELECT 'hidden_tag', id FROM tags WHERE name = 'Hidden' COLLATE NOCASE;
UPDATE files SET seq = (SELECT value FROM meta WHERE key = 'next_seq') + id
  WHERE id IN (SELECT file_id FROM file_tags WHERE tag_id IN (SELECT id FROM temp.hidden_was));
UPDATE meta SET value = value + (SELECT COALESCE(MAX(id) + 1, 0) FROM files)
  WHERE key = 'next_seq' AND EXISTS (SELECT 1 FROM temp.hidden_was);
DROP TABLE temp.hidden_was;
