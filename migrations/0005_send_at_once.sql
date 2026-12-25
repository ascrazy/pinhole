-- "Done" sends a place right away. This is the code of what went wrong: why the place is not sent
-- yet, or why its ticket is back in review.
ALTER TABLE tickets ADD COLUMN send_problem TEXT;
