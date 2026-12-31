-- Once everything on a photo is on the map, a smaller copy can take the place of the original, which
-- stays on the phone. From then on, mime_type and byte_size describe the copy. The other columns,
-- and above all the hash, still describe the original, so that it is recognised if it comes again.
ALTER TABLE photos ADD COLUMN shrunk_at INTEGER;
