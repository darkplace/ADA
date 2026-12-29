-- Project identity and persisted sidebar order. Existing rows keep defaults so they stay in a
-- stable order (sort_order = 0, then created_at, id).

ALTER TABLE projects ADD COLUMN sort_order INTEGER NOT NULL DEFAULT 0;
ALTER TABLE projects ADD COLUMN icon TEXT NOT NULL DEFAULT '';
ALTER TABLE projects ADD COLUMN color TEXT NOT NULL DEFAULT '';
