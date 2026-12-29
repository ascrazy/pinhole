-- What people spent on paid AI requests, and what they can spend. Amounts are in millionths of a
-- dollar. There is no reference to users on purpose: after an account is deleted, its spending still
-- counts if the same mapper signs in again.
CREATE TABLE ai_budgets (
  osm_id  INTEGER PRIMARY KEY CHECK (osm_id > 0),
  extra   INTEGER NOT NULL DEFAULT 0 CHECK (extra >= 0),   -- on top of what the settings give everyone
  spent   INTEGER NOT NULL DEFAULT 0 CHECK (spent >= 0)
) STRICT;

-- One row for each request that runs right now, with what it is expected to cost.
CREATE TABLE ai_reservations (
  id      INTEGER PRIMARY KEY,
  osm_id  INTEGER NOT NULL REFERENCES ai_budgets(osm_id),
  amount  INTEGER NOT NULL CHECK (amount > 0),
  at      INTEGER NOT NULL
) STRICT;
CREATE INDEX ai_reservations_osm_id ON ai_reservations(osm_id);

-- Whoever has an account already could read up to 100 photos a day. One dollar is worth about 800, so
-- nobody is stopped by this update.
INSERT INTO ai_budgets (osm_id, extra) SELECT osm_id, 1000000 FROM users;

DROP TABLE ai_uses;
