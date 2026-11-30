-- The Trash, and switches for what a Ring shows. See docs/ARCHITECTURE.md
-- §2.1 (Tags).

-- A tag's kind: 'common' (a name people give files), or 'trash', the one
-- tag that puts a file in the Ring's Trash. A file in the Trash stays where
-- it is; the Moons leave it out of folders and list it in the Trash. Lists
-- of tags, rules and the tag filter take only common tags.
ALTER TABLE tags ADD COLUMN kind TEXT NOT NULL DEFAULT 'common'
  CHECK (kind IN ('common', 'trash'));

-- Colors go round the common tags only (the Trash takes none from them).
DROP TRIGGER tags_color;
CREATE TRIGGER tags_color AFTER INSERT ON tags WHEN NEW.kind = 'common' BEGIN
  UPDATE tags SET color = (
    SELECT v FROM (SELECT 0 AS v UNION ALL SELECT 1 UNION ALL SELECT 2 UNION ALL SELECT 3
                   UNION ALL SELECT 4 UNION ALL SELECT 5 UNION ALL SELECT 6 UNION ALL SELECT 7)
    ORDER BY (SELECT count(*) FROM tags t WHERE t.color = v AND t.id <> NEW.id AND t.kind = 'common'), v
    LIMIT 1)
  WHERE id = NEW.id;
END;

-- A tag already named "Trash" becomes the Trash, files and all: devices
-- of an older Ring put files there by giving them that tag. Its files get
-- new seqs below, so the Moons see the change.
CREATE TEMP TABLE trash_was AS SELECT id FROM tags WHERE name = 'Trash' COLLATE NOCASE LIMIT 1;
UPDATE tags SET kind = 'trash', name = 'Trash' WHERE id IN (SELECT id FROM temp.trash_was);
DELETE FROM tag_rules WHERE tag_id IN (SELECT id FROM temp.trash_was);
INSERT INTO tags (name, created_at, kind)
  SELECT 'Trash', CAST(strftime('%s', 'now') AS INTEGER), 'trash'
  WHERE NOT EXISTS (SELECT 1 FROM temp.trash_was);
UPDATE files SET seq = (SELECT value FROM meta WHERE key = 'next_seq') + id
  WHERE id IN (SELECT file_id FROM file_tags WHERE tag_id IN (SELECT id FROM temp.trash_was));
UPDATE meta SET value = value + (SELECT COALESCE(MAX(id) + 1, 0) FROM files)
  WHERE key = 'next_seq' AND EXISTS (SELECT 1 FROM temp.trash_was);
DROP TABLE temp.trash_was;

-- What the Ring's devices show (1 on, 0 off); only what they show: off
-- tags are still given by folders, rules and sources, files in the Trash
-- keep it. Set by `PUT /settings`, sent with every index page.
INSERT OR IGNORE INTO meta (key, value) VALUES ('show_tags', 1), ('show_trash', 1);
