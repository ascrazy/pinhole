-- The mapper no longer says where a photo was taken, and photos without a location are not accepted any
-- more. Those that waited for an answer now look like others that could not be used: their last job has
-- failed. The mapper sees why, and removes them. The revision stays, so that a decision to remove one,
-- which a phone made before, still counts.
UPDATE jobs SET status = 'failed', error_code = 'no_location',
    error_detail = 'the photo has no location'
WHERE ticket_id IN (SELECT id FROM tickets
                    WHERE lat IS NULL AND place_answer IS NULL AND state IN ('needs_choice', 'skipped'))
  AND id = (SELECT latest.id FROM jobs latest WHERE latest.ticket_id = jobs.ticket_id
            ORDER BY latest.created_at DESC, latest.id DESC LIMIT 1);

-- After reopening it, a skipped one is where these are.
UPDATE tickets SET state = 'working'
WHERE lat IS NULL AND place_answer IS NULL AND state = 'needs_choice';
