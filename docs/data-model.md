# Data model

For the [product flow](flow.md). It replaces the workflow and schema in sections 3 and 4 of the [backend plan](backend-plan.md). The [migrations](../migrations) have the whole schema.

```text
walk ─── ticket ─┬─ photos ── readings ── facts
                 ├─ search ── candidates
                 ├─ place answer: which place, and what happened to it
                 └─ edit ── changes ── approval (frozen by "Publish") ── changeset
```

A **ticket** is one business seen on one walk. Every new photo starts its own ticket. Two photos of one business can share a ticket, and one photo can belong to two tickets if it shows two businesses.

## What changes

| Now | New | Why |
| --- | --- | --- |
| No walks | `walks`, and every ticket belongs to one | Photos that were added together share what surrounds them on the map. The app does not show walks any more |
| `extractions` belong to a ticket and a chosen place | `readings` belong to a photo only | The sign is read first, and choosing another place needs no new AI request |
| One JSON result with fixed fields | `facts`, one row each | New kinds of facts need no new schema |
| A place is only chosen | Place answer: `same` or `new` | New places |
| `proposals` always change an existing object | `edits`, which can also add a place | New places |
| Changes can only set a tag | Changes can `set` or `remove` | Details of a business that has left |
| Name-mismatch check blocks approval | Another name is a change that the mapper decides about | One question instead of two |
| Five steps of waiting in the ticket state | One `working` state | The screens only show "still reading" |

Unchanged: `photos`, `osm_snapshots`, `approvals`, `ticket_events`, and the rules for `generation` and `revision`. `jobs` only gets new kinds.

## Accounts

`users` are known by OpenStreetMap's number for them, because names change. Every walk has a `user_id`, and tickets and photos belong to whoever owns the walk. The API checks that for every ID in an address, and says "not found" to everyone else.

What the server knows about a photo is stored once, even if two users add it. Each of them has a ticket with it and [a reading of their own](reading.md#what-the-server-checks), and it is deleted with the last one.

| Table | Contents |
| --- | --- |
| `invites` | Who may come in: by name at first, and by number from the first sign-in on |
| `sessions` | One per phone, as a hash. Over after 180 days without use, or at once when the invitation is taken back |
| `logins`, `login_codes` | People who are signing in right now |

The way in is described in [accounts.rs](../src/accounts.rs). `users.osm_token` is encrypted. If OpenStreetMap refuses it, it is deleted, and that user's places wait until they sign in again.

## Budgets for the AI

Amounts are in millionths of a dollar. The prices are in [budget.rs](../src/budget.rs), with Cloudflare's fee of 5% on credits.

| Table | Contents |
| --- | --- |
| `ai_budgets` | What someone has spent, and what they got on top of `ai_budget_per_user`. Without a row, that is nothing |
| `ai_reservations` | One row for each request that runs right now, with its estimate |
| `ai_answers` | Answers that were paid for, until there is a result. One for each task |

**Reserve, then charge.** One write transaction checks the budget and sets the estimate aside, right before the request. So requests at the same time cannot use the same money. Afterwards, the real cost replaces the estimate. It can be a little higher, so a budget can be overspent by a fraction of a cent. Reading a photo needs enough for finding its place as well, and leaves enough for the photos that were read before and still wait for theirs.

| What happened | Charged |
| --- | --- |
| An answer, also an unusable one | Its tokens, or the estimate if it does not say how many |
| Refused, an error of the service, or no connection | Nothing, because only tokens cost money |
| No complete answer, or a timeout in between | The estimate, because the model may have done its work |
| The service stopped in the middle | The estimate, at the stop or at the next start |
| The end could not be written down | The estimate, after an hour |

**Used up.** Photos stay in the queue, and phones do not get them. Places are searched without the AI, and the mapper chooses from the closest ones.

**Someone's own AI.** A phone that uses the mapper's own ChatGPT plan says so with every `POST /work`. It then gets photos whatever is left of the budget, and nothing is reserved or charged, because the question does not pass through the server.

**The gateway has no money**, because of its spend cap or missing credits: it answers 429, 402 or 403. Phones then ask again every five minutes, as often as it takes, and no attempt is counted.

Both tables use OpenStreetMap's number of the mapper and refer to nothing else. So deleting a photo, a ticket or an account changes nothing, and the same mapper is recognised after signing in again. A photo that two users have is read for each of them, and each pays for theirs.

## Ticket states

| State | Shown as | Next |
| --- | --- | --- |
| `working` | Still reading | The phone reads the photo and finds its place, and the server takes the object if the match is clear |
| `needs_choice` | Choose the place | The mapper answers the place question |
| `needs_review` | Check the changes, or Just confirm | The mapper presses Publish |
| `ready` | Sending, or Not sent yet | The app sends it. If OSM refuses it or the map has changed, it goes back to review |
| `sent` | Sent | – |
| `skipped` | Skipped | Can be reopened |

*Just confirm* is not a state. It means that the edit contains nothing but check dates and optional extras. Every ticket has the location of its photo, because a photo without one is refused. Tickets from before that rule can lack it. They stay in `working` with a failed job (`no_location`), and can only be removed. `location_source` is `user` where the mapper set it when that was possible.

Job kinds are `read_photos`, `find_place` and `fetch_object`, one at a time per ticket. [How they are done](reading.md).

## Schema

The new and changed tables, as designed. The migration is what counts.

```sql
CREATE TABLE walks (
  id          TEXT PRIMARY KEY,    -- made on the phone, so a walk can start offline
  title       TEXT,                -- NULL: named by day and time
  created_at  INTEGER NOT NULL
) STRICT;

CREATE TABLE tickets (
  id                   TEXT PRIMARY KEY,
  walk_id              TEXT NOT NULL REFERENCES walks(id),
  state                TEXT NOT NULL CHECK (state IN ('working','needs_choice','needs_review',
                         'ready','sent','skipped')),
  generation           INTEGER NOT NULL DEFAULT 1,
  revision             INTEGER NOT NULL DEFAULT 1,
  lat                  REAL CHECK (lat BETWEEN -90 AND 90),      -- where the photo was taken
  lon                  REAL CHECK (lon BETWEEN -180 AND 180),
  location_source      TEXT CHECK (location_source IN ('exif','user')),
  place_answer         TEXT CHECK (place_answer IN ('same','renamed','taken_over','new','gone')),
  place_answered_by    TEXT CHECK (place_answered_by IN ('app','user')),
  target_type          TEXT CHECK (target_type IN ('node','way','relation')),
  target_id            INTEGER CHECK (target_id > 0),
  new_lat              REAL CHECK (new_lat BETWEEN -90 AND 90),  -- where a new place goes
  new_lon              REAL CHECK (new_lon BETWEEN -180 AND 180),
  current_search_id    TEXT,
  current_snapshot_id  TEXT,
  created_at           INTEGER NOT NULL,
  updated_at           INTEGER NOT NULL,
  FOREIGN KEY (id, current_search_id)   REFERENCES searches(ticket_id, id),
  FOREIGN KEY (id, current_snapshot_id) REFERENCES osm_snapshots(ticket_id, id),
  CHECK ((lat IS NULL) = (lon IS NULL)),
  CHECK ((lat IS NULL) = (location_source IS NULL)),
  CHECK ((target_type IS NULL) = (target_id IS NULL)),
  CHECK ((new_lat IS NULL) = (new_lon IS NULL)),
  CHECK ((place_answer IS NULL) = (place_answered_by IS NULL)),
  -- The app may only settle the ordinary case by itself.
  CHECK (place_answered_by IS NOT 'app' OR place_answer = 'same'),
  -- A new place has a position and no object; every other answer has an object.
  CHECK (place_answer IS NULL OR (place_answer = 'new') = (target_id IS NULL)),
  CHECK ((place_answer IS 'new') = (new_lat IS NOT NULL)),
  CHECK (state NOT IN ('needs_review','ready','sent') OR place_answer IS NOT NULL)
) STRICT;
CREATE INDEX tickets_walk ON tickets(walk_id, created_at, id);

CREATE TABLE readings (            -- one AI attempt at one photo
  id                   TEXT PRIMARY KEY,
  photo_id             TEXT NOT NULL REFERENCES photos(id) ON DELETE CASCADE,
  status               TEXT NOT NULL CHECK (status IN ('running','succeeded','failed','interrupted')),
  model                TEXT NOT NULL,
  prompt_version       INTEGER NOT NULL,
  schema_version       INTEGER NOT NULL,
  sent_sha256          TEXT NOT NULL,      -- the resized image that was sent
  sent_width           INTEGER NOT NULL,
  sent_height          INTEGER NOT NULL,
  raw_response_json    TEXT CHECK (raw_response_json IS NULL OR json_valid(raw_response_json)),
  provider_request_id  TEXT,
  input_tokens         INTEGER,
  output_tokens        INTEGER,
  error_code           TEXT,
  started_at           INTEGER NOT NULL,
  finished_at          INTEGER
) STRICT;
CREATE INDEX readings_photo ON readings(photo_id, started_at);
CREATE INDEX readings_started ON readings(started_at);

CREATE TABLE facts (               -- what a reading found; never edited
  id          TEXT PRIMARY KEY,
  reading_id  TEXT NOT NULL REFERENCES readings(id) ON DELETE CASCADE,
  kind        TEXT NOT NULL CHECK (length(kind) > 0),   -- name, hours, phone, wifi, ...
  value_json  TEXT NOT NULL CHECK (json_valid(value_json)),
  quote       TEXT,                -- exactly as written on the sign
  owner       TEXT NOT NULL CHECK (owner IN ('business','someone_else','unsure')),
  certainty   TEXT NOT NULL CHECK (certainty IN ('clear','unsure')),
  temporary   INTEGER NOT NULL DEFAULT 0 CHECK (temporary IN (0,1)),
  x REAL, y REAL, w REAL, h REAL,  -- place in the photo, from 0 to 1; NULL if unknown
  CHECK ((x IS NULL) = (y IS NULL) AND (x IS NULL) = (w IS NULL) AND (x IS NULL) = (h IS NULL)),
  CHECK (x IS NULL OR (x >= 0 AND y >= 0 AND w > 0 AND h > 0 AND x + w <= 1.001 AND y + h <= 1.001))
) STRICT;
CREATE INDEX facts_reading ON facts(reading_id);

CREATE TABLE edits (               -- what would be sent for one ticket
  id             TEXT PRIMARY KEY,
  ticket_id      TEXT NOT NULL REFERENCES tickets(id) ON DELETE CASCADE,
  snapshot_id    TEXT,             -- NULL: adds a new place
  rules_version  INTEGER NOT NULL,
  status         TEXT NOT NULL CHECK (status IN ('open','approved','superseded')),
  created_at     INTEGER NOT NULL,
  updated_at     INTEGER NOT NULL,
  UNIQUE (ticket_id, id),
  FOREIGN KEY (ticket_id, snapshot_id) REFERENCES osm_snapshots(ticket_id, id)
) STRICT;
CREATE UNIQUE INDEX one_current_edit ON edits(ticket_id) WHERE status IN ('open','approved');

CREATE TABLE changes (
  id               TEXT PRIMARY KEY,
  edit_id          TEXT NOT NULL REFERENCES edits(id) ON DELETE CASCADE,
  tag_key          TEXT NOT NULL CHECK (length(tag_key) BETWEEN 1 AND 255),
  action           TEXT NOT NULL CHECK (action IN ('set','remove')),
  source           TEXT NOT NULL CHECK (source IN ('fact','place_answer','check_date','user')),
  fact_id          TEXT REFERENCES facts(id) ON DELETE SET NULL,
  optional         INTEGER NOT NULL DEFAULT 0 CHECK (optional IN (0,1)),   -- an extra
  old_value        TEXT,           -- NULL: the tag is absent
  suggested_value  TEXT,
  final_value      TEXT CHECK (length(final_value) BETWEEN 1 AND 255),
  issues_json      TEXT NOT NULL DEFAULT '[]' CHECK (json_valid(issues_json)),
  decision         TEXT NOT NULL CHECK (decision IN ('pending','accepted','rejected')),
  decided_by       TEXT CHECK (decided_by IN ('app','user')),
  UNIQUE (edit_id, tag_key),
  CHECK ((decision = 'pending') = (decided_by IS NULL)),
  CHECK (action = 'set' OR (old_value IS NOT NULL AND final_value IS NULL)),
  CHECK (action = 'remove' OR decision <> 'accepted'
         OR (final_value IS NOT NULL AND final_value IS NOT old_value)),
  -- An extra is only added by the mapper.
  CHECK (optional = 0 OR decision <> 'accepted' OR decided_by = 'user')
) STRICT;
```

`candidates` also gets `reasons_json`, which is not used yet. Whether a place has the hours on the sign is worked out when it is shown. `searches` gets `suggested_answer`.

## Rules

- **Decisions:** every change starts as `pending`, except check dates, which are `accepted` by the app, and extras, which are `rejected`. "Publish" is refused while anything is pending. It freezes the edit as an approval, which is sent.
- **Facts become changes only if** the owner is `business`, the fact is not temporary, and Rust has a rule for its kind. Everything else is shown as "not used".
- **Several photos in one ticket:** their facts are combined. If two disagree, the change starts as `pending` and shows both.
- **Check dates** use the day the photo was taken, not the day it was reviewed, and never replace a newer date. Without a known day, there is no check date.
- **Another name:** contact details, hours, brand and the like that the photo does not show become `remove` changes with the source `place_answer`, and so does the old type if the sign shows another one. If the name is rejected, they are rejected too, and wait again once it is accepted. Address and position stay.
- **Closed places** are not supported for now: a photo of a door sign rarely shows that. The columns for the place answer still accept `renamed`, `taken_over` and `gone` from earlier versions, but nothing writes them.
- **New rules:** when the service starts, open edits of older rules are made again. Decisions of the mapper stay where the suggestion is still the same.
- **Changing the place answer** builds a new edit from the same facts.

## Phone and offline use

### Where the pictures are

**Only on the phone that added them.** The server gets a photo's hash, its size, and where and when it was taken. It never gets the picture, except inside a question for the Pinhole provider, which [passes through](reading.md#providers).

The app copies picked photos into its own storage first, because Android only lends them until the app is closed. It tells the server about them when it can. It creates a walk under its own ID, and the backend recognises a photo it already has, so both requests are safe to repeat.

| Where | What | How long |
| --- | --- | --- |
| `outbox/` | The file as it was picked | Until the server knows the photo |
| `photos/original-<hash>` | The same file, moved | Until it is read, and there is a large copy. If reading failed, it stays for another try |
| `photos/large-<hash>.jpg` | At most 2000 pixels, enough for small letters | Until the photo or the account is removed |
| `photos/small-<hash>.jpg` | At most 512 pixels, for the lists | The same |

- **In the app's files, not in its cache,** in a folder of the mapper who added them ([photos.rs](../phone/src/photos.rs)). Android deletes them only with the app, or when somebody clears its storage. The app has no backup, so a new phone does not get them.
- **Space:** about 0.6 MB for each photo that is read, and about 3 MB more until then. A thousand photos take about 0.6 GB.
- **A full disk:** photos that do not fit are not added, and the app says so. If only the large copy does not fit, the original stays.
- **Removing a photo** deletes its files, too. If that happened on another phone, they go once the app has seen the new list of photos. It compares only with a list that is complete and newer than its last new photo.
- **Signing out** keeps them, because they are nowhere else. They are shown again when the same mapper signs in. Nobody else who uses the phone sees them. **Deleting the account** deletes them.
- **Names and folders need no server.** A photo is known by its hash, and a folder belongs to somebody by its name alone. So photos could also be there before anybody signs in, and be taken over later by moving the folder.

**On another phone,** the same mapper sees all places, facts and results, with a sign in the place of the picture. Adding the same file there brings the picture back, and makes no second ticket.

**Photos from older versions of the app** were uploaded. The server [deletes their pictures](../src/forget.rs), and `photos.purged_at` says when. From then on, they are like photos of another phone. A phone still shows the copies that it happens to have in its cache, until Android empties that.

While photos wait to be [read](reading.md), a [job](../phone/android/src/Work.kt) tells Android to let the app go on without being on the screen. It only keeps the app alive: Rust works as always, and says how far it is ([background.rs](../phone/src/background.rs)). After two minutes without success, the job ends, and Android starts it again later. If Android has closed the app by then, the photos wait until it is opened.

**Decisions** wait on the phone until the server has them, one file each ([decisions.rs](../phone/src/decisions.rs)), in a folder of the mapper who made them.

- A decision counts as saved once its file is on the disk. A thread that never waits for the network writes it, so tapping stays instant, and a kill within the few milliseconds after a tap can still lose it.
- "Publish" is saved at once as well, but sent only after the countdown. If the app is killed before that, it is sent after the next start. "Undo" deletes the file first, and only then shows the photo again.
- After a restart, what is unsent is shown on top of what the phone remembers or the server says.
- Each has an ID that stays the same when it is sent again, in the header `x-command-id`. `handled_commands` keeps the IDs of those that were carried out, by ticket, written in the same transaction as the change. A repeated one succeeds without doing anything. IDs are deleted with their ticket, and so with the account. Removing a ticket needs none: if it is gone, that is a success.
- The answer says in `x-command-revision` to which revision the decision led. The next one in the queue expects that revision, so a change by someone else in between is still a conflict, also after a lost answer.
- If the server refuses one, the later ones about the same ticket are given up as well, because they were made in the belief that it counts. "Publish" could send something else without it.
- Signing out and a session that ends leave the files where they are, until the same mapper signs in again. Deleting the account deletes them.

Both headers are optional, so older apps and older servers keep working, without the protection against lost answers.

### Ready without a connection

The pictures are there anyway. [ahead.rs](../phone/src/ahead.rs) fetches the rest of what is left to review, on a thread and a connection of its own. All of it is in the cache folder of whoever is signed in.

- **What:** all walks with their tickets, because the home screen lists them by day, and those with something to check first. Then for each photo to check, in the order in which they are reviewed: the places around it and, if the server has the picture, its small and its large copy. At most 60 photos, which is about three walks. Small copies of other photos are fetched when they are close to the screen, and at most 120 are in memory.
- **When:** only while the app is on the screen and nothing else is going on: no new photo, no decision to send, nothing to fetch for the screen. If the mapper opens another photo meanwhile, a download that is less than half done is given up.
- **Once:** a walk is fetched again only if its numbers in the list of walks have changed, and everything else only if it is not there. After a failure, it waits for 5 to 60 seconds, and leaves something out after three. When all is there, it asks for nothing, so the service on Fly.io can stop.
- **Cost, measured with 40 real photos:** a large copy has 0.55 MB on average and at most 0.72. If all of them have to be downloaded, a walk of 21 photos takes about 12 MB, and another 2 MB at most for the places. Since 2026-12-29, the houses around each photo add 16 to 73 KB, depending on the city. Its originals have 57 MB, which were uploaded before. Now the phone sends less than a kilobyte about each photo and, for reading it, one copy to the AI.
- **Cleaning up:** large copies that came from the server go once their photos are done, except for the 20 newest, and so do places and walks that nobody needs. That leaves at most about 50 MB. Android can empty the folder at any time.

Reviewing offline for longer will need more. These come with it, as new tables:

- `sync_feed`: one row per walk and ticket, with an ever-increasing number and a "deleted" mark. The phone asks for everything after the last number it saw.
- `sync_source`: a database ID that changes when a backup is restored, which tells the phone to reload everything.

## Finding the place

1. One request to Overpass gets every business around all photos of the walk so far. `osm_areas` keeps it for 12 hours, and the list and map on the phone use it too, up to 300 metres from a photo. Photos that arrive later only cause a request for what is around them, and none if they were taken within about 30 metres of a known one.
2. A decision model gets the text on the sign and the places within 250 metres. It returns a chance for each place, whether the name changed, and what kind of business it is. It gets neither the photo nor its position.
3. The app settles the ticket if the best chance is at least 90% and the names agree. Without a name on the map, the phone number or website must agree instead.
4. Otherwise the ticket waits in `needs_choice` with the likeliest places in `candidates`.

`searches` keeps the model, its suggestion and the chance that no place fits, so that later walks show whether 90% is the right limit.

### The address of a pin

A business on the map often has no address of its own. Whoever uses the map then takes that of the building around it. [address.rs](../api/src/address.rs) does the same, in this order:

1. The pin's own address.
2. That of the building around it.
3. That of a point inside the building or on its wall, such as an entrance. If there are several addresses, the closest one, and the app says that it is one of several.
4. None: the pin is outside a building, or the map has no address for the building.

The request in step 1 above also gets all buildings and addresses, and `osm_areas.houses_json` keeps them. The phone gets those within 300 metres together with the places, and looks for the address itself, so it changes while the pin moves, also without a connection. Beyond that distance, and for walks whose surroundings were read before 2026-12-29, the app says nothing. The address is only shown, never sent to OpenStreetMap.

## Sending

The backend sends every `ready` ticket by itself, one after the other, each in a changeset of its own. That makes recovery simple, and allows a comment that says what changed. The approvals are the queue, so nothing gets lost when the service stops.

`changesets` has one row per attempt, `sends` says which approval it was for, and `results` says what is on the map now. `tickets.send_problem` is the code of what went wrong: why a ticket is still `ready`, or why it is back in review.

- A new place can replace an old one, which is then deleted in the same upload. The approval keeps the old one's tags as the mapper saw them. If they are different by now, or if the old one is gone, the mapper chooses again. The same happens if OpenStreetMap refuses, because the point is a corner of a building (`in_use`).
- What was sent goes into the stored surroundings of all walks at once, so the next photo sees the map as it is.
- Every object is read again right before. A tag that has the value the mapper saw gets the new one. A tag that already has the new value stays. Anything else is a conflict: the ticket goes back to `needs_review` with the new values, and decisions about unchanged tags are kept.
- Check dates never conflict. The later one stays.
- If another ticket has already changed the object in the same way, there is nothing left to send. A new place with the same name nearby is refused if the walk has added it before.
- OpenStreetMap applies an upload completely or not at all. If its answer gets lost, the changeset is closed first, so that nothing can arrive late, and then OpenStreetMap says how many changes it has. The ticket is not sent again until that is known. An empty download alone proves nothing: downloads come from a copy of OpenStreetMap's database, which can be a little behind.
- The database can know less than it should, after a crash or after going back to an older copy. A second change of an existing place does no harm, because its version is checked. A new place would be on the map twice. So before adding one, the app asks for the mapper's changesets that it made itself but does not know. It closes those that are still open, and looks for the same tags at the same position in those from there. If it finds them, the place counts as sent.
- If someone changes an object between reading and uploading, it is read again, up to three times.
- If the service does not work, the app waits, for longer each time up to 10 minutes, and tries again. If OpenStreetMap refuses the account, that user's places wait until they sign in again. If it refuses one place, its ticket goes back to `needs_review`, and the others still go out.
- A ticket that is `ready` or `sent` can be neither reopened nor deleted, so nothing changes while it is on its way.

## Open questions

- ~~Can a model say where on the photo a fact is?~~ Yes. In the [comparison](../experiments/vision/README.md), the opening hours box was right in 140 of 142 readings.
- ~~Is the photo's capture day available?~~ Yes. Photos from the mapper's phone keep their time and time zone ([test](../experiments/phone/README.md)).
