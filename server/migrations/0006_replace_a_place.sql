-- A new place can take the place of an old one, which is deleted. Only points can be deleted, and
-- not the outline of a building.
ALTER TABLE tickets ADD COLUMN replaces_id INTEGER
  CHECK (replaces_id IS NULL OR (replaces_id > 0 AND place_answer IS 'new'));
