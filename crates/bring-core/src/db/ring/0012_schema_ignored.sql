-- A new schema the owner set aside: not asked about, its files still wait.
ALTER TABLE meta_schemas ADD COLUMN ignored INTEGER NOT NULL DEFAULT 0;
