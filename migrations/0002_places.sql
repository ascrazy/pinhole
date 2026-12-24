-- Finding a photo's place, and what the mapper answers.

-- Every business around a walk's photos, from one Overpass query for the whole walk.
CREATE TABLE osm_areas (
  id           TEXT PRIMARY KEY,
  walk_id      TEXT NOT NULL REFERENCES walks(id) ON DELETE CASCADE,
  points_json  TEXT NOT NULL CHECK (json_valid(points_json)),   -- [[lat, lon], ...]
  radius_m     INTEGER NOT NULL CHECK (radius_m > 0),           -- around each point
  data_as_of   TEXT,                                            -- osm_base from Overpass
  places_json  TEXT NOT NULL CHECK (json_valid(places_json)),
  fetched_at   INTEGER NOT NULL
) STRICT;
CREATE INDEX osm_areas_walk ON osm_areas(walk_id, fetched_at);

ALTER TABLE searches ADD COLUMN model TEXT;           -- NULL: nothing on the sign to compare
ALTER TABLE searches ADD COLUMN none_chance REAL CHECK (none_chance BETWEEN 0 AND 1);
ALTER TABLE searches ADD COLUMN suggested_kind TEXT;  -- such as 'shop=massage'
ALTER TABLE candidates ADD COLUMN chance REAL CHECK (chance BETWEEN 0 AND 1);

-- Where the object is, for the map. Ways and relations: their centre.
ALTER TABLE osm_snapshots ADD COLUMN lat REAL CHECK (lat BETWEEN -90 AND 90);
ALTER TABLE osm_snapshots ADD COLUMN lon REAL CHECK (lon BETWEEN -180 AND 180);

-- What a new business is, such as 'shop=massage'.
ALTER TABLE tickets ADD COLUMN new_kind TEXT;
