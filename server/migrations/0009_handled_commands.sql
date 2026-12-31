-- Decisions that were carried out, by the ID that the phone gave them. If the answer gets lost, the
-- phone sends a decision again, and it must not count twice. A ticket belongs to one mapper, so these
-- do as well, and they are deleted with it.
CREATE TABLE handled_commands (
  ticket_id   TEXT NOT NULL REFERENCES tickets(id) ON DELETE CASCADE,
  id          TEXT NOT NULL CHECK (length(id) = 36),
  revision    INTEGER NOT NULL,      -- of the ticket right afterwards
  handled_at  INTEGER NOT NULL,
  PRIMARY KEY (ticket_id, id)
) STRICT, WITHOUT ROWID;
