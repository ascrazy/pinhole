-- The server no longer reads photos itself. If its last version that did was cut off, phones get what
-- it was working on.
UPDATE jobs SET status = 'queued' WHERE status = 'running' AND phone IS NULL;
UPDATE readings SET status = 'interrupted', finished_at = started_at WHERE status = 'running';
