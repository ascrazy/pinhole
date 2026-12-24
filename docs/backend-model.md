# Backend model — working draft

The [product brief](product.md) describes the user journey. This is a starting point for detailed planning, not a finalized schema.

## Deployment

One Rust executable and one persistent data directory. Proposed stack: Axum, Tokio, SQLx, Reqwest and SQLite with foreign keys, WAL and SQLite-aware backups. Prefer storing originals and thumbnails in SQLite for atomic imports and simple backups. Keep binary data out of inbox queries. Run background work in the service with durable state and restart recovery.

No accounts, authentication or live OSM writes in the first backend. No separate queue, object store or local planet import needed. Use a replaceable nearby-search provider with caching and limits appropriate to the Overpass instance. If needed later, index a regional extract of POIs in PostGIS. Use the OSM editing API for authoritative object reads.

## Proposed records

Use UUIDv7 for internal IDs, timestamps for lifecycle events, and the pair `(type, numeric ID)` for OSM identity. Keep dynamic tags and model output as JSON; store review decisions relationally.

| Table | Responsibility and main fields |
| --- | --- |
| `tickets` | Workflow status, nullable observation coordinates and time, optional selected candidate, creation and update times. |
| `photos` | Many per ticket. Content hash, MIME type, dimensions, original GPS and capture time. |
| `photo_blobs` | One per photo. Original bytes and optional generated thumbnail. |
| `candidates` | Per-ticket discovery snapshots: OSM type, ID, version when available, representative coordinates, distance, tags and fetch time. |
| `extractions` | One per model attempt: ticket, candidate, input photo references, model, prompt version, status, structured observations, optional raw response, error and timing. |
| `proposals` | Editable patch for one ticket and candidate. Optional source extraction, authoritative base version and tags, status and timestamps. |
| `changes` | One row per proposal and tag key: old, AI-suggested and user-edited values, supporting text and pending/accepted/rejected decision. |
| `commits` | Publication attempts: proposal, frozen approved payload, comment, status, optional changeset ID, before/after versions, errors and timing. |

## Workflow and invariants

- Normal path: new → matching → needs selection → extracting → needs review → publishing → completed. Also support missing location, unmatched, skipped, no changes and recoverable failures. Distinguish approval from successful publication.
- Keep candidate selection, extraction inputs and proposal target consistent within the same ticket. Changing the location or business must invalidate stale work. Preserve historical attempts and allow only one active proposal per ticket.
- The model reports observations and suggestions. Rust validates allowed keys, values and [opening hours syntax](https://wiki.openstreetmap.org/wiki/Key:opening_hours), computes the diff and constructs the payload. Keep extraction separate so mapping rules can be rerun without another model call.
- Preserve unrelated tags and geometry. Publish only explicitly accepted changes. Never send photos as part of an OSM edit.
- Future publishing: re-fetch the object, check for conflicts against the reviewed snapshot, submit a changeset with a meaningful comment and survey source, and record the result. Reconcile uncertain outcomes before retrying.

## Questions for detailed planning

How should processing resume after interruption? How should the service bind a model attempt to the exact photos and OSM version it saw? Which state belongs on a ticket versus an attempt? How should the first API expose an approved draft while real publishing is deferred? Define photo retention, backup/restore and duplicate-import behavior.
