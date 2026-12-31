-- Pinhole AI is activated per phone, and no longer for an account. Amounts are in millionths of a dollar.

CREATE TABLE devices (
  id            INTEGER PRIMARY KEY,
  -- SHA-256 of the number that Android has for this phone and our app. It stays after Pinhole AI was turned
  -- off, so that the free photos do not start again.
  android_hash  TEXT NOT NULL UNIQUE CHECK (length(android_hash) = 64),
  -- NULL: turned off.
  token_sha256  TEXT UNIQUE,
  extra         INTEGER NOT NULL DEFAULT 0 CHECK (extra >= 0),   -- on top of what the settings give every phone
  spent         INTEGER NOT NULL DEFAULT 0 CHECK (spent >= 0),
  activated_at  INTEGER NOT NULL
) STRICT;

-- What all phones together have spent on a day, which has a limit. Days are counted from 1970, in UTC.
CREATE TABLE ai_days (
  day    INTEGER PRIMARY KEY,
  spent  INTEGER NOT NULL DEFAULT 0 CHECK (spent >= 0)
) STRICT;

-- The budgets of accounts are over, and so are answers that nobody can fetch any more.
DROP TABLE ai_reservations;
DROP TABLE ai_questions;
DROP TABLE ai_budgets;

-- One row for each request that runs right now, with what it is expected to cost.
CREATE TABLE ai_reservations (
  id         INTEGER PRIMARY KEY,
  device_id  INTEGER NOT NULL REFERENCES devices(id) ON DELETE CASCADE,
  amount     INTEGER NOT NULL CHECK (amount > 0),
  at         INTEGER NOT NULL
) STRICT;
CREATE INDEX ai_reservations_device ON ai_reservations(device_id);

-- Answers of the AI that were paid for, by an ID that the phone made for the question. If it loses its
-- connection or is stopped, it asks for the same ID again. It deletes the answer once it has the result.
CREATE TABLE ai_questions (
  device_id      INTEGER NOT NULL REFERENCES devices(id) ON DELETE CASCADE,
  id             TEXT NOT NULL CHECK (length(id) = 36),
  answer_json    TEXT NOT NULL CHECK (json_valid(answer_json)),
  input_tokens   INTEGER,
  output_tokens  INTEGER,
  asked_at       INTEGER NOT NULL,
  PRIMARY KEY (device_id, id)
) STRICT, WITHOUT ROWID;
CREATE INDEX ai_questions_asked ON ai_questions(asked_at);
