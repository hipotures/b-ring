-- A color per tag (0..7, one of the page's eight chart colors), so tags
-- look different, and each the same everywhere. A new tag gets the color
-- the fewest tags have (the lowest of those); the first eight differ.
ALTER TABLE tags ADD COLUMN color INTEGER NOT NULL DEFAULT 0;

-- Tags made so far: by age, round the eight.
UPDATE tags SET color = (SELECT count(*) FROM tags t2 WHERE t2.id < tags.id) % 8;

CREATE TRIGGER tags_color AFTER INSERT ON tags BEGIN
  UPDATE tags SET color = (
    SELECT v FROM (SELECT 0 AS v UNION ALL SELECT 1 UNION ALL SELECT 2 UNION ALL SELECT 3
                   UNION ALL SELECT 4 UNION ALL SELECT 5 UNION ALL SELECT 6 UNION ALL SELECT 7)
    ORDER BY (SELECT count(*) FROM tags t WHERE t.color = v AND t.id <> NEW.id), v
    LIMIT 1)
  WHERE id = NEW.id;
END;

-- Tagged files get new seqs (above all handed out so far): the Moons fetch
-- them again, with the colors.
UPDATE files SET seq = (SELECT value FROM meta WHERE key = 'next_seq') + id
  WHERE id IN (SELECT file_id FROM file_tags WHERE via <> 'off');
UPDATE meta SET value = value + (SELECT COALESCE(MAX(file_id) + 1, 0) FROM file_tags)
  WHERE key = 'next_seq';
