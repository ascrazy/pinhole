-- Whether someone may let the app use their own ChatGPT plan instead of the AI budget. Whoever runs the
-- server decides. The phone keeps everything else about that plan.
ALTER TABLE invites ADD COLUMN chatgpt INTEGER NOT NULL DEFAULT 0 CHECK (chatgpt IN (0, 1));
