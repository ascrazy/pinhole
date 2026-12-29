-- The phone asks the AI, and reports what it found. The server keeps what is left to do.

-- Which phone works on a job, by an ID that the app made up when it was installed, and until when that
-- counts. NULL: none, or the server itself. A phone that is gone for longer loses the job to others.
ALTER TABLE jobs ADD COLUMN phone TEXT;
ALTER TABLE jobs ADD COLUMN leased_until INTEGER;
-- How often phones have started it since one last reported something about it.
ALTER TABLE jobs ADD COLUMN starts INTEGER NOT NULL DEFAULT 0;

-- Answers of the AI that were paid for, until the phone has made something of them. If it is cut off
-- before, it gets the same answer again.
CREATE TABLE ai_answers (
  job_id         TEXT PRIMARY KEY REFERENCES jobs(id) ON DELETE CASCADE,
  answer_json    TEXT NOT NULL CHECK (json_valid(answer_json)),
  input_tokens   INTEGER,
  output_tokens  INTEGER,
  asked_at       INTEGER NOT NULL
) STRICT;

-- Whoever adds a photo has it read for themselves, because a changed app could report anything. The
-- readings from before were made by the server, so they stay for everyone who has the photo.
ALTER TABLE ticket_photos ADD COLUMN reading_id TEXT REFERENCES readings(id) ON DELETE SET NULL;
UPDATE ticket_photos SET reading_id = (
  SELECT id FROM readings WHERE photo_id = ticket_photos.photo_id AND status = 'succeeded'
  ORDER BY started_at DESC, id DESC LIMIT 1);
CREATE INDEX ticket_photos_reading ON ticket_photos(reading_id);
