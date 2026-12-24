-- Schema from docs/data-model.md. Times are UTC Unix milliseconds.
-- Do not edit once the first real photo is stored; add new files instead.

CREATE TABLE walks (
  id          TEXT PRIMARY KEY,    -- made on the phone, so a walk can start offline
  title       TEXT,                -- NULL: named by day and time
  created_at  INTEGER NOT NULL
) STRICT;

CREATE TABLE photos (
  id                 TEXT PRIMARY KEY,
  sha256             TEXT NOT NULL UNIQUE CHECK (length(sha256) = 64),
  mime_type          TEXT NOT NULL CHECK (mime_type IN ('image/jpeg','image/png','image/webp')),
  byte_size          INTEGER NOT NULL CHECK (byte_size > 0),
  width              INTEGER NOT NULL CHECK (width > 0),   -- after orientation
  height             INTEGER NOT NULL CHECK (height > 0),
  original_filename  TEXT,
  exif_lat           REAL CHECK (exif_lat BETWEEN -90 AND 90),
  exif_lon           REAL CHECK (exif_lon BETWEEN -180 AND 180),
  exif_accuracy_m    REAL,
  captured_local     TEXT,      -- EXIF wall-clock time, exactly as recorded
  captured_offset    TEXT,      -- for example '+02:00'; NULL if not recorded
  captured_at        INTEGER,   -- only when an offset or GPS time makes it certain
  imported_at        INTEGER NOT NULL,
  purged_at          INTEGER,
  CHECK ((exif_lat IS NULL) = (exif_lon IS NULL))
) STRICT;

CREATE TABLE photo_blobs (
  photo_id   TEXT PRIMARY KEY REFERENCES photos(id) ON DELETE CASCADE,
  original   BLOB NOT NULL,
  thumbnail  BLOB NOT NULL      -- JPEG, 512 px long edge, no metadata
) STRICT;

CREATE TABLE tickets (
  id                   TEXT PRIMARY KEY,
  walk_id              TEXT NOT NULL REFERENCES walks(id),
  state                TEXT NOT NULL CHECK (state IN ('working','needs_choice','needs_review',
                         'ready','sent','skipped')),
  generation           INTEGER NOT NULL DEFAULT 1,
  revision             INTEGER NOT NULL DEFAULT 1,
  lat                  REAL CHECK (lat BETWEEN -90 AND 90),      -- where the photo was taken
  lon                  REAL CHECK (lon BETWEEN -180 AND 180),
  location_source      TEXT CHECK (location_source IN ('exif','user')),
  place_answer         TEXT CHECK (place_answer IN ('same','renamed','taken_over','new','gone')),
  place_answered_by    TEXT CHECK (place_answered_by IN ('app','user')),
  target_type          TEXT CHECK (target_type IN ('node','way','relation')),
  target_id            INTEGER CHECK (target_id > 0),
  new_lat              REAL CHECK (new_lat BETWEEN -90 AND 90),  -- where a new place goes
  new_lon              REAL CHECK (new_lon BETWEEN -180 AND 180),
  current_search_id    TEXT,
  current_snapshot_id  TEXT,
  created_at           INTEGER NOT NULL,
  updated_at           INTEGER NOT NULL,
  FOREIGN KEY (id, current_search_id)   REFERENCES searches(ticket_id, id),
  FOREIGN KEY (id, current_snapshot_id) REFERENCES osm_snapshots(ticket_id, id),
  CHECK ((lat IS NULL) = (lon IS NULL)),
  CHECK ((lat IS NULL) = (location_source IS NULL)),
  CHECK ((target_type IS NULL) = (target_id IS NULL)),
  CHECK ((new_lat IS NULL) = (new_lon IS NULL)),
  CHECK ((place_answer IS NULL) = (place_answered_by IS NULL)),
  -- The app may only settle the ordinary case by itself.
  CHECK (place_answered_by IS NOT 'app' OR place_answer = 'same'),
  -- A new place has a position and no object; every other answer has an object.
  CHECK (place_answer IS NULL OR (place_answer = 'new') = (target_id IS NULL)),
  CHECK ((place_answer IS 'new') = (new_lat IS NOT NULL)),
  CHECK (state NOT IN ('needs_review','ready','sent') OR place_answer IS NOT NULL)
) STRICT;
CREATE INDEX tickets_walk ON tickets(walk_id, created_at, id);

CREATE TABLE ticket_photos (
  ticket_id  TEXT NOT NULL REFERENCES tickets(id) ON DELETE CASCADE,
  photo_id   TEXT NOT NULL REFERENCES photos(id),
  position   INTEGER NOT NULL DEFAULT 0,
  PRIMARY KEY (ticket_id, photo_id),
  UNIQUE (ticket_id, position)
) STRICT;
CREATE INDEX ticket_photos_photo ON ticket_photos(photo_id);

CREATE TABLE searches (
  id             TEXT PRIMARY KEY,
  ticket_id      TEXT NOT NULL REFERENCES tickets(id) ON DELETE CASCADE,
  lat            REAL NOT NULL,
  lon            REAL NOT NULL,
  radius_m       INTEGER NOT NULL CHECK (radius_m BETWEEN 25 AND 500),
  provider       TEXT NOT NULL,
  query_version  INTEGER NOT NULL,
  data_as_of     TEXT,           -- osm_base from Overpass
  hidden_count   INTEGER NOT NULL DEFAULT 0,
  suggested_answer  TEXT CHECK (suggested_answer IN ('same','renamed','taken_over','new','gone')),
  fetched_at     INTEGER NOT NULL,
  UNIQUE (ticket_id, id)
) STRICT;

CREATE TABLE candidates (
  search_id    TEXT NOT NULL REFERENCES searches(id) ON DELETE CASCADE,
  osm_type     TEXT NOT NULL CHECK (osm_type IN ('node','way','relation')),
  osm_id       INTEGER NOT NULL CHECK (osm_id > 0),
  osm_version  INTEGER,
  lat          REAL NOT NULL,
  lon          REAL NOT NULL,
  distance_m   REAL NOT NULL CHECK (distance_m >= 0),
  rank         INTEGER NOT NULL,
  tags_json    TEXT NOT NULL CHECK (json_valid(tags_json)),
  reasons_json TEXT NOT NULL DEFAULT '[]' CHECK (json_valid(reasons_json)),  -- why it matches
  PRIMARY KEY (search_id, osm_type, osm_id)
) STRICT;

CREATE TABLE osm_snapshots (     -- one row per successful OSM API read
  id           TEXT PRIMARY KEY,
  ticket_id    TEXT NOT NULL REFERENCES tickets(id) ON DELETE CASCADE,
  osm_type     TEXT NOT NULL CHECK (osm_type IN ('node','way','relation')),
  osm_id       INTEGER NOT NULL,
  osm_version  INTEGER NOT NULL,
  tags_json    TEXT NOT NULL CHECK (json_valid(tags_json)),
  fetched_at   INTEGER NOT NULL,
  UNIQUE (ticket_id, id)
) STRICT;

CREATE TABLE readings (            -- one AI attempt at one photo
  id                   TEXT PRIMARY KEY,
  photo_id             TEXT NOT NULL REFERENCES photos(id) ON DELETE CASCADE,
  status               TEXT NOT NULL CHECK (status IN ('running','succeeded','failed','interrupted')),
  model                TEXT NOT NULL,
  prompt_version       INTEGER NOT NULL,
  schema_version       INTEGER NOT NULL,
  sent_sha256          TEXT NOT NULL,      -- the resized image that was sent
  sent_width           INTEGER NOT NULL,
  sent_height          INTEGER NOT NULL,
  raw_response_json    TEXT CHECK (raw_response_json IS NULL OR json_valid(raw_response_json)),
  provider_request_id  TEXT,
  input_tokens         INTEGER,
  output_tokens        INTEGER,
  error_code           TEXT,
  started_at           INTEGER NOT NULL,
  finished_at          INTEGER
) STRICT;
CREATE INDEX readings_photo ON readings(photo_id, started_at);
CREATE INDEX readings_started ON readings(started_at);

CREATE TABLE facts (               -- what a reading found; never edited
  id          TEXT PRIMARY KEY,
  reading_id  TEXT NOT NULL REFERENCES readings(id) ON DELETE CASCADE,
  kind        TEXT NOT NULL CHECK (length(kind) > 0),   -- name, hours, phone, wifi, ...
  value_json  TEXT NOT NULL CHECK (json_valid(value_json)),
  quote       TEXT,                -- exactly as written on the sign
  owner       TEXT NOT NULL CHECK (owner IN ('business','someone_else','unsure')),
  certainty   TEXT NOT NULL CHECK (certainty IN ('clear','unsure')),
  temporary   INTEGER NOT NULL DEFAULT 0 CHECK (temporary IN (0,1)),
  x REAL, y REAL, w REAL, h REAL,  -- place in the photo, from 0 to 1; NULL if unknown
  CHECK ((x IS NULL) = (y IS NULL) AND (x IS NULL) = (w IS NULL) AND (x IS NULL) = (h IS NULL)),
  CHECK (x IS NULL OR (x >= 0 AND y >= 0 AND w > 0 AND h > 0 AND x + w <= 1.001 AND y + h <= 1.001))
) STRICT;
CREATE INDEX facts_reading ON facts(reading_id);

CREATE TABLE edits (               -- what would be sent for one ticket
  id             TEXT PRIMARY KEY,
  ticket_id      TEXT NOT NULL REFERENCES tickets(id) ON DELETE CASCADE,
  snapshot_id    TEXT,             -- NULL: adds a new place
  rules_version  INTEGER NOT NULL,
  status         TEXT NOT NULL CHECK (status IN ('open','approved','superseded')),
  created_at     INTEGER NOT NULL,
  updated_at     INTEGER NOT NULL,
  UNIQUE (ticket_id, id),
  FOREIGN KEY (ticket_id, snapshot_id) REFERENCES osm_snapshots(ticket_id, id)
) STRICT;
CREATE UNIQUE INDEX one_current_edit ON edits(ticket_id) WHERE status IN ('open','approved');

CREATE TABLE changes (
  id               TEXT PRIMARY KEY,
  edit_id          TEXT NOT NULL REFERENCES edits(id) ON DELETE CASCADE,
  tag_key          TEXT NOT NULL CHECK (length(tag_key) BETWEEN 1 AND 255),
  action           TEXT NOT NULL CHECK (action IN ('set','remove')),
  source           TEXT NOT NULL CHECK (source IN ('fact','place_answer','check_date','user')),
  fact_id          TEXT REFERENCES facts(id) ON DELETE SET NULL,
  optional         INTEGER NOT NULL DEFAULT 0 CHECK (optional IN (0,1)),   -- an extra
  old_value        TEXT,           -- NULL: the tag is absent
  suggested_value  TEXT,
  final_value      TEXT CHECK (length(final_value) BETWEEN 1 AND 255),
  issues_json      TEXT NOT NULL DEFAULT '[]' CHECK (json_valid(issues_json)),
  decision         TEXT NOT NULL CHECK (decision IN ('pending','accepted','rejected')),
  decided_by       TEXT CHECK (decided_by IN ('app','user')),
  UNIQUE (edit_id, tag_key),
  CHECK ((decision = 'pending') = (decided_by IS NULL)),
  CHECK (action = 'set' OR (old_value IS NOT NULL AND final_value IS NULL)),
  CHECK (action = 'remove' OR decision <> 'accepted'
         OR (final_value IS NOT NULL AND final_value IS NOT old_value)),
  -- An extra is only added by the mapper.
  CHECK (optional = 0 OR decision <> 'accepted' OR decided_by = 'user')
) STRICT;

CREATE TABLE approvals (
  id            TEXT PRIMARY KEY,
  ticket_id     TEXT NOT NULL,
  edit_id       TEXT NOT NULL,
  payload_json  TEXT NOT NULL CHECK (json_valid(payload_json)),
  approved_at   INTEGER NOT NULL,
  withdrawn_at  INTEGER,
  FOREIGN KEY (ticket_id, edit_id) REFERENCES edits(ticket_id, id)
) STRICT;
CREATE UNIQUE INDEX one_live_approval ON approvals(ticket_id) WHERE withdrawn_at IS NULL;
CREATE TRIGGER approvals_frozen
  BEFORE UPDATE OF id, ticket_id, edit_id, payload_json, approved_at ON approvals
  BEGIN SELECT RAISE(ABORT, 'approvals are immutable'); END;

CREATE TABLE jobs (
  id            TEXT PRIMARY KEY,
  ticket_id     TEXT NOT NULL REFERENCES tickets(id) ON DELETE CASCADE,
  kind          TEXT NOT NULL CHECK (kind IN ('read_photos','find_place','fetch_object')),
  generation    INTEGER NOT NULL,
  input_json    TEXT NOT NULL CHECK (json_valid(input_json)),
  status        TEXT NOT NULL CHECK (status IN ('queued','running','succeeded','failed','cancelled')),
  attempts      INTEGER NOT NULL DEFAULT 0,
  run_after     INTEGER NOT NULL,
  error_code    TEXT,
  error_detail  TEXT,
  created_at    INTEGER NOT NULL,
  started_at    INTEGER,
  finished_at   INTEGER
) STRICT;
CREATE UNIQUE INDEX one_live_job ON jobs(ticket_id) WHERE status IN ('queued','running');
CREATE INDEX jobs_due ON jobs(kind, run_after) WHERE status = 'queued';
CREATE INDEX jobs_ticket ON jobs(ticket_id, created_at);

CREATE TABLE ticket_events (     -- append-only history, also used for metrics
  id           INTEGER PRIMARY KEY,
  ticket_id    TEXT NOT NULL REFERENCES tickets(id) ON DELETE CASCADE,
  at           INTEGER NOT NULL,
  actor        TEXT NOT NULL CHECK (actor IN ('user','worker')),
  kind         TEXT NOT NULL,
  detail_json  TEXT NOT NULL DEFAULT '{}' CHECK (json_valid(detail_json))
) STRICT;
CREATE INDEX ticket_events_ticket ON ticket_events(ticket_id, id);
