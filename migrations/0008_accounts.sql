-- Accounts: who signed in with OpenStreetMap, and whose walk is whose.

CREATE TABLE users (
  id            TEXT PRIMARY KEY,
  osm_id        INTEGER NOT NULL UNIQUE CHECK (osm_id > 0),   -- never changes, unlike the name
  name          TEXT NOT NULL,
  -- Encrypted. NULL: OpenStreetMap refused it, so the mapper has to sign in again.
  osm_token     BLOB,
  created_at    INTEGER NOT NULL,
  signed_in_at  INTEGER NOT NULL
) STRICT;

-- Who may use the service. Taking an invitation back ends the access at once.
CREATE TABLE invites (
  id          INTEGER PRIMARY KEY,
  name        TEXT NOT NULL COLLATE NOCASE UNIQUE,
  osm_id      INTEGER UNIQUE CHECK (osm_id > 0),   -- from the first sign-in on, only this counts
  invited_at  INTEGER NOT NULL
) STRICT;

CREATE TABLE sessions (
  token_sha256  TEXT PRIMARY KEY,
  user_id       TEXT NOT NULL REFERENCES users(id) ON DELETE CASCADE,
  created_at    INTEGER NOT NULL,
  used_at       INTEGER NOT NULL      -- to the day
) STRICT;
CREATE INDEX sessions_user ON sessions(user_id);

-- Someone who is on OpenStreetMap's page right now.
CREATE TABLE logins (
  state_sha256  TEXT PRIMARY KEY,
  challenge     TEXT NOT NULL,        -- of the secret that only the app knows
  verifier      TEXT NOT NULL,        -- our own, for OpenStreetMap
  expires_at    INTEGER NOT NULL
) STRICT;

-- Someone on the way back to the app.
CREATE TABLE login_codes (
  code_sha256  TEXT PRIMARY KEY,
  challenge    TEXT NOT NULL,
  user_id      TEXT NOT NULL REFERENCES users(id) ON DELETE CASCADE,
  expires_at   INTEGER NOT NULL
) STRICT;

-- NULL only for walks from before there were accounts, until their owner is known.
ALTER TABLE walks ADD COLUMN user_id TEXT REFERENCES users(id);
CREATE INDEX walks_user ON walks(user_id);
