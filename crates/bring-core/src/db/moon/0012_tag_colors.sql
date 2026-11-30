-- Each tag's color as its Ring gave it (0..7, see ring/0007_tag_colors.sql);
-- NULL until the Ring sends it (a tag given here, or an older Ring).
ALTER TABLE entry_tags ADD COLUMN color INTEGER;
-- The Ring re-sends its tagged files, with the colors.
