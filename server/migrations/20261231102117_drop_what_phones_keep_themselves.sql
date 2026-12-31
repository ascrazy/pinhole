-- The server is only Pinhole AI. Since 2026-12-30, phones keep their photos, places and decisions, sign in with
-- OpenStreetMap and publish by themselves. This deletes what the server had before that, for good: accounts, walks,
-- photos, places, and which edits were sent. Phones have their own copy.
--
-- What stays: devices, ai_days, ai_reservations and ai_questions.
--
-- Whatever refers to another table goes before it, because foreign keys are checked. Only two tables refer to each
-- other.
UPDATE tickets SET current_search_id = NULL, current_snapshot_id = NULL;

DROP TABLE approval_ends;
DROP TABLE results;
DROP TABLE sends;
DROP TABLE changesets;
DROP TABLE approvals;
DROP TABLE changes;
DROP TABLE edits;
DROP TABLE handled_commands;
DROP TABLE ai_answers;
DROP TABLE jobs;
DROP TABLE ticket_events;
DROP TABLE candidates;
DROP TABLE searches;
DROP TABLE osm_snapshots;
DROP TABLE ticket_photos;
DROP TABLE facts;
DROP TABLE readings;
DROP TABLE photo_blobs;
DROP TABLE photos;
DROP TABLE osm_areas;
DROP TABLE tickets;
DROP TABLE walks;
DROP TABLE sessions;
DROP TABLE invites;
DROP TABLE users;
