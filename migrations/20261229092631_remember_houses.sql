-- The houses around a walk's photos, with their addresses, for the address of a pin on the map.
-- NULL: read before the app asked for them.
ALTER TABLE osm_areas ADD COLUMN houses_json TEXT
  CHECK (houses_json IS NULL OR json_valid(houses_json));
