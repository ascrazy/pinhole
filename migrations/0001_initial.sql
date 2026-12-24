-- Schema from docs/backend-plan.md, section 4. Times are UTC Unix milliseconds.
-- This file may still change until the first real photo is imported; after that, only add new files.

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
  state                TEXT NOT NULL CHECK (state IN ('needs_location','matching',
                         'needs_selection','preparing','needs_review','approved','closed')),
  resolution           TEXT CHECK (resolution IN ('unmatched','skipped','no_changes',
                         'replacement_suspected','applied_manually')),
  generation           INTEGER NOT NULL DEFAULT 1,
  revision             INTEGER NOT NULL DEFAULT 1,
  lat                  REAL CHECK (lat BETWEEN -90 AND 90),
  lon                  REAL CHECK (lon BETWEEN -180 AND 180),
  location_source      TEXT CHECK (location_source IN ('exif','user')),
  target_type          TEXT CHECK (target_type IN ('node','way','relation')),
  target_id            INTEGER CHECK (target_id > 0),
  current_search_id    TEXT,
  current_snapshot_id  TEXT,
  created_at           INTEGER NOT NULL,
  updated_at           INTEGER NOT NULL,
  closed_at            INTEGER,
  FOREIGN KEY (id, current_search_id)   REFERENCES searches(ticket_id, id),
  FOREIGN KEY (id, current_snapshot_id) REFERENCES osm_snapshots(ticket_id, id),
  CHECK ((lat IS NULL) = (lon IS NULL)),
  CHECK ((lat IS NULL) = (location_source IS NULL)),
  CHECK ((target_type IS NULL) = (target_id IS NULL)),
  CHECK ((state = 'closed') = (resolution IS NOT NULL)),
  CHECK ((state = 'closed') = (closed_at IS NOT NULL)),
  CHECK (state <> 'needs_location' OR lat IS NULL),
  CHECK (state NOT IN ('matching','needs_selection') OR lat IS NOT NULL),
  CHECK (state NOT IN ('preparing','needs_review','approved') OR target_id IS NOT NULL)
) STRICT;
CREATE INDEX tickets_list ON tickets(state, created_at DESC, id DESC);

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

CREATE TABLE extractions (       -- one row per model attempt
  id                 TEXT PRIMARY KEY,
  ticket_id          TEXT NOT NULL REFERENCES tickets(id) ON DELETE CASCADE,
  snapshot_id        TEXT NOT NULL,
  generation         INTEGER NOT NULL,
  status             TEXT NOT NULL CHECK (status IN ('running','succeeded','failed','interrupted')),
  model              TEXT NOT NULL,
  prompt_version     INTEGER NOT NULL,
  schema_version     INTEGER NOT NULL,
  observations_json  TEXT CHECK (observations_json IS NULL OR json_valid(observations_json)),
  raw_response_json  TEXT CHECK (raw_response_json IS NULL OR json_valid(raw_response_json)),
  provider_request_id TEXT,
  input_tokens       INTEGER,
  output_tokens      INTEGER,
  error_code         TEXT,
  started_at         INTEGER NOT NULL,
  finished_at        INTEGER,
  UNIQUE (ticket_id, id),
  FOREIGN KEY (ticket_id, snapshot_id) REFERENCES osm_snapshots(ticket_id, id),
  CHECK (status <> 'succeeded' OR observations_json IS NOT NULL)
) STRICT;
CREATE INDEX extractions_started ON extractions(started_at);

CREATE TABLE extraction_photos (
  extraction_id  TEXT NOT NULL REFERENCES extractions(id) ON DELETE CASCADE,
  photo_id       TEXT NOT NULL REFERENCES photos(id),
  position       INTEGER NOT NULL,
  sent_sha256    TEXT NOT NULL,  -- hash of the resized image actually sent
  sent_width     INTEGER NOT NULL,
  sent_height    INTEGER NOT NULL,
  PRIMARY KEY (extraction_id, position)
) STRICT;

CREATE TABLE proposals (
  id             TEXT PRIMARY KEY,
  ticket_id      TEXT NOT NULL REFERENCES tickets(id) ON DELETE CASCADE,
  snapshot_id    TEXT NOT NULL,
  extraction_id  TEXT,           -- NULL for a manual proposal
  rules_version  INTEGER NOT NULL,
  status         TEXT NOT NULL CHECK (status IN ('active','approved','superseded')),
  identity       TEXT NOT NULL CHECK (identity IN ('ok','mismatch','confirmed')),
  notes_json     TEXT NOT NULL DEFAULT '[]' CHECK (json_valid(notes_json)),
  created_at     INTEGER NOT NULL,
  updated_at     INTEGER NOT NULL,
  UNIQUE (ticket_id, id),
  FOREIGN KEY (ticket_id, snapshot_id)   REFERENCES osm_snapshots(ticket_id, id),
  FOREIGN KEY (ticket_id, extraction_id) REFERENCES extractions(ticket_id, id)
) STRICT;
CREATE UNIQUE INDEX one_open_proposal ON proposals(ticket_id)
  WHERE status IN ('active','approved');

CREATE TABLE changes (
  id                TEXT PRIMARY KEY,
  proposal_id       TEXT NOT NULL REFERENCES proposals(id) ON DELETE CASCADE,
  tag_key           TEXT NOT NULL CHECK (length(tag_key) BETWEEN 1 AND 255),
  old_value         TEXT,        -- NULL means the tag is absent
  suggested_value   TEXT,        -- NULL for a key the user added
  final_value       TEXT CHECK (length(final_value) BETWEEN 1 AND 255),
  supporting_text   TEXT,
  issues_json       TEXT NOT NULL DEFAULT '[]' CHECK (json_valid(issues_json)),
  warnings_accepted INTEGER NOT NULL DEFAULT 0 CHECK (warnings_accepted IN (0,1)),
  decision          TEXT NOT NULL DEFAULT 'pending'
                      CHECK (decision IN ('pending','accepted','rejected')),
  decided_at        INTEGER,
  UNIQUE (proposal_id, tag_key),
  CHECK ((decision = 'pending') = (decided_at IS NULL)),
  CHECK (decision <> 'accepted'
         OR (final_value IS NOT NULL AND final_value IS NOT old_value))
) STRICT;

CREATE TABLE approvals (
  id            TEXT PRIMARY KEY,
  ticket_id     TEXT NOT NULL,
  proposal_id   TEXT NOT NULL,
  payload_json  TEXT NOT NULL CHECK (json_valid(payload_json)),
  approved_at   INTEGER NOT NULL,
  withdrawn_at  INTEGER,
  FOREIGN KEY (ticket_id, proposal_id) REFERENCES proposals(ticket_id, id)
) STRICT;
CREATE UNIQUE INDEX one_live_approval ON approvals(ticket_id) WHERE withdrawn_at IS NULL;
CREATE TRIGGER approvals_frozen
  BEFORE UPDATE OF id, ticket_id, proposal_id, payload_json, approved_at ON approvals
  BEGIN SELECT RAISE(ABORT, 'approvals are immutable'); END;

CREATE TABLE jobs (
  id            TEXT PRIMARY KEY,
  ticket_id     TEXT NOT NULL REFERENCES tickets(id) ON DELETE CASCADE,
  kind          TEXT NOT NULL CHECK (kind IN ('search_nearby','fetch_object','extract')),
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
