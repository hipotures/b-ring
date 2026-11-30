-- A tag's kind as its Ring sent it (see ring/0008_trash_and_switches.sql):
-- NULL for a common tag, 'trash' for the Ring's Trash.
ALTER TABLE entry_tags ADD COLUMN kind TEXT;
-- What the Ring shows (its `settings`, sent with every index page).
ALTER TABLE rings ADD COLUMN show_tags INTEGER NOT NULL DEFAULT 1;
ALTER TABLE rings ADD COLUMN show_trash INTEGER NOT NULL DEFAULT 1;
