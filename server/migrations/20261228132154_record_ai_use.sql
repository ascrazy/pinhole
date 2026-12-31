-- Every paid AI request, from when it starts. The limits count these rows, so nothing that is deleted
-- elsewhere changes them. There is no reference to users on purpose: after an account is deleted, its
-- requests still count if the same mapper signs in again. Rows go away after 24 hours.
CREATE TABLE ai_uses (
  id      INTEGER PRIMARY KEY,
  osm_id  INTEGER CHECK (osm_id > 0),                 -- whose photo; NULL: a walk without an owner
  kind    TEXT NOT NULL CHECK (length(kind) > 0),     -- 'read_photo'
  at      INTEGER NOT NULL
) STRICT;
CREATE INDEX ai_uses_kind ON ai_uses(kind, at);

-- The last day counts from the start. If several mappers have a photo, whoever added it first pays.
INSERT INTO ai_uses (osm_id, kind, at)
SELECT (SELECT u.osm_id FROM ticket_photos tp
        JOIN tickets t ON t.id = tp.ticket_id
        JOIN walks w ON w.id = t.walk_id
        JOIN users u ON u.id = w.user_id
        WHERE tp.photo_id = r.photo_id ORDER BY t.created_at, t.id LIMIT 1),
       'read_photo', r.started_at
FROM readings r WHERE r.started_at > (unixepoch() - 24 * 60 * 60) * 1000;
