-- Phones keep their tickets themselves. What is left here is about the AI and about publishing.

-- Answers of the AI that were paid for, by an ID that the phone made for the question. If it loses its
-- connection or is stopped, it asks for the same ID again. It deletes the answer once it has the result.
CREATE TABLE ai_questions (
  osm_id         INTEGER NOT NULL CHECK (osm_id > 0),   -- as in ai_budgets, without a reference
  id             TEXT NOT NULL CHECK (length(id) = 36),
  answer_json    TEXT NOT NULL CHECK (json_valid(answer_json)),
  input_tokens   INTEGER,
  output_tokens  INTEGER,
  asked_at       INTEGER NOT NULL,
  PRIMARY KEY (osm_id, id)
) STRICT, WITHOUT ROWID;
CREATE INDEX ai_questions_asked ON ai_questions(asked_at);

-- How an approval ended, for the phone that handed it over: on the map, or back to the mapper.
CREATE TABLE approval_ends (
  approval_id  TEXT PRIMARY KEY REFERENCES approvals(id) ON DELETE CASCADE,
  why          TEXT,                 -- NULL: it was sent
  -- The place as it is on the map now, if it is there.
  object_json  TEXT CHECK (object_json IS NULL OR json_valid(object_json)),
  ended_at     INTEGER NOT NULL
) STRICT;
