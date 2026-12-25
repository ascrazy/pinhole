-- Sending checked places to OpenStreetMap.

CREATE TABLE changesets (
  id            TEXT PRIMARY KEY,
  walk_id       TEXT NOT NULL REFERENCES walks(id),
  osm_id        INTEGER CHECK (osm_id > 0),   -- saved before anything is uploaded
  -- 'uploading' without an end means that nobody knows whether the upload arrived. That is
  -- looked up before anything else is sent.
  status        TEXT NOT NULL CHECK (status IN ('open','uploading','done','failed')),
  comment       TEXT NOT NULL,
  error_detail  TEXT,
  created_at    INTEGER NOT NULL,
  finished_at   INTEGER,
  CHECK (status NOT IN ('uploading','done') OR osm_id IS NOT NULL)
) STRICT;
CREATE INDEX changesets_walk ON changesets(walk_id, created_at);

CREATE TABLE sends (                -- what a changeset contains
  changeset_id  TEXT NOT NULL REFERENCES changesets(id),
  approval_id   TEXT NOT NULL REFERENCES approvals(id),
  PRIMARY KEY (changeset_id, approval_id)
) STRICT;

CREATE TABLE results (              -- one row per approval that is now on the map
  approval_id   TEXT PRIMARY KEY REFERENCES approvals(id),
  changeset_id  TEXT REFERENCES changesets(id),   -- NULL: the map said all of it already
  osm_type      TEXT CHECK (osm_type IN ('node','way','relation')),
  osm_id        INTEGER CHECK (osm_id > 0),
  osm_version   INTEGER,
  sent_at       INTEGER NOT NULL
) STRICT;
