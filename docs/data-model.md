# Data model

For the [product flow](flow.md). Since 2026-12-30, [phones keep everything themselves](local-first.md), and since the same day, they [publish themselves](publishing.md). The server only has [phones](activation.md) and their budgets.

## On the phone

One SQLite file for the phone, `<files>/library/pinhole.db` ([local.rs](../app/src/local.rs)).

| Table | Contents |
| --- | --- |
| `walks` | Photos that were added together. They share what surrounds them on the map. The app does not show walks |
| `tickets` | One business on one photo, as a document with everything about it: [`Record`](../app/core/src/record.rs) |
| `areas` | What is around the photos of a walk: businesses, houses and addresses, compressed. It is deleted once nothing of the walk is left to check |
| `changesets` | Which edits on OpenStreetMap are from here, and from which ticket |
| `notes` | Nothing any more. Until 2026-12-31, of which accounts the server's data was taken over |

- **Durable:** each change is one transaction, which is on the disk (`synchronous = FULL`) before the app goes on.
- **Its schema has a version** (`user_version`), with a step from each to the next. An app that finds a newer one leaves it alone and asks for the update. New fields in the document have defaults.
- **A damaged file** is set aside as `damaged-…`, and the app starts a new one and says so.
- **Whoever changes something** does it through one object with a lock. When a connection changes, it is closed first, so a thread that is still busy cannot write anything any more.

What else is in the folder: `photos/` and `outbox/` ([below](#where-the-pictures-are)), `decisions/`, `answers/` of the mapper's own AI, and `ai.json` with their choice. `mappers.json` has the names of those who have published here, for edits that still wait for one of them, and `set-aside/` what did not fit when [the folders of several mappers became one](local-first.md#from-before-there-was-one-library). Beside the folder are `owner.json`, which says who publishes, and `servers.json`.

A **ticket** is one business on one photo. Every new photo starts its own.

## On the server

Only what [Pinhole AI](activation.md) needs: `devices`, `ai_days`, `ai_reservations` and `ai_questions`. The next section says what is in them, and the [migrations](../server/migrations) have the whole schema.

Until 2026-12-30, the server had everything that is now on phones, and more tables for that. They were deleted once nobody needed them any more, by [the migration that says so](../server/migrations/20261231102117_drop_what_phones_keep_themselves.sql). The names in it, such as *snapshot* and *approval*, are explained in older versions of this page.

## Budgets for the AI

Amounts are in millionths of a dollar. The prices are in [budget.rs](../server/src/budget.rs), with Cloudflare's fee of 5% on credits.

| Table | Contents |
| --- | --- |
| `devices` | Each phone that has activated Pinhole AI: what it has spent, and what it got on top of `ai_budget_per_device` |
| `ai_days` | What all phones together have spent on each day, for `ai_budget_per_day` |
| `ai_reservations` | One row for each request that runs right now, with its estimate |
| `ai_questions` | Answers that were paid for, by the ID that the phone made, until it has a result |

**Reserve, then charge.** One write transaction checks the budget and sets the estimate aside, right before the request. So requests at the same time cannot use the same money. Afterwards, the real cost replaces the estimate. It can be a little higher, so a budget can be overspent by a fraction of a cent. Reading a photo needs enough for finding its place as well, and leaves enough for the photos that were read before and still wait for theirs.

| What happened | Charged |
| --- | --- |
| An answer, also an unusable one | Its tokens, or the estimate if it does not say how many |
| Refused, an error of the service, or no connection | Nothing, because only tokens cost money |
| No complete answer, or a timeout in between | The estimate, because the model may have done its work |
| The service stopped in the middle | The estimate, at the stop or at the next start |
| The end could not be written down | The estimate, after an hour |

**Used up.** Photos wait on the phone, and can be checked by hand. Places are searched without the AI, and the mapper chooses from the closest ones.

**Someone's own AI** costs nothing here, because the question does not pass through the server.

**The gateway has no money**, because of its spend cap or missing credits: it answers 429, 402 or 403. Phones then ask again every five minutes, as often as it takes, and no attempt is counted.

A phone's row stays when Pinhole AI is turned off, so activating it again gives nothing new. Only `pinhole forget-phone`, which the owner of the service runs, deletes it.

**The day's limit** counts what was spent since midnight in UTC, with the estimates of what runs right now. Once it is reached, phones hear the same as from a gateway without money.

## Ticket states

| State | Shown as | Next |
| --- | --- | --- |
| `working` | Still reading or, without an AI, Choose the place | An AI reads the photo and finds its place, and the app takes the object if the match is clear |
| `needs_choice` | Choose the place | The mapper answers the place question |
| `needs_review` | Check the changes, or Just confirm | The mapper presses Publish |
| `ready` | Sending, or Not sent yet | The phone sends it. If OSM refuses it or the map has changed, it goes back to review |
| `sent` | Sent | – |
| `skipped` | Skipped | Can be reopened |

*Just confirm* is not a state. It means that the edit contains nothing but check dates and optional extras. Every ticket has the location of its photo, because a photo without one is refused. Tickets from before that rule can lack it. They stay in `working`, and can only be removed.

What is left to do is the ticket's `task`: `read` or `find`. [How they are done](reading.md).

## Rules

- **Decisions:** every change starts as `pending`, except check dates, which are `accepted` by the app, and extras, which are `rejected`. "Publish" is refused while anything is pending. It freezes the edit, which is then sent.
- **Facts become changes only if** the owner is `business`, the fact is not temporary, and Rust has a rule for its kind. Everything else is shown as "not used".
- **Several photos in one ticket:** their facts are combined. If two disagree, the change starts as `pending` and shows both.
- **Check dates** use the day the photo was taken, not the day it was reviewed, and never replace a newer date. Without a known day, there is no check date.
- **Another name:** contact details, hours, brand and the like that the photo does not show become `remove` changes with the source `place_answer`, and so does the old type if the sign shows another one. If the name is rejected, they are rejected too, and wait again once it is accepted. Address and position stay.
- **Closed places** are not supported for now: a photo of a door sign rarely shows that. The app does not ask about it.
- **New rules:** when the app starts, open edits of older rules are made again. Decisions of the mapper stay where the suggestion is still the same.
- **What the mapper writes** where nothing was suggested is a change with the source `user`. It wins over every suggestion for the same tag, also over one that comes later, and stays when everything is compared again. The type of a place is chosen from a list instead.
- **Changing the place answer** builds a new edit from the same facts.

## Files on the phone

### Where the pictures are

**Only on the phone that added them.** An AI gets a smaller copy of a photo, inside a question. Pinhole's own [passes through our server](reading.md#providers).

The app copies picked photos into its own storage first, because Android only lends them until the app is closed. Then it makes a ticket for each. Both steps can be repeated.

| Where | What | How long |
| --- | --- | --- |
| `outbox/` | The file as it was picked | Until it has a ticket |
| `photos/original-<hash>` | The same file, moved | Until it is read or published, and there is a large copy. If reading failed, it stays for another try |
| `photos/large-<hash>.jpg` | At most 2000 pixels, enough for small letters | Until the photo or the account is removed |
| `photos/small-<hash>.jpg` | At most 512 pixels, for the lists | The same |

- **In the app's files, not in its cache** ([photos.rs](../app/src/photos.rs)). Android deletes them only with the app, or when somebody clears its storage. The app has no backup, so a new phone does not get them.
- **Space:** about 0.6 MB for each photo that is read, and about 3 MB more until then. Whoever has no AI keeps the original until the place is published or the photo is removed. A thousand photos take about 0.6 GB. What is around a walk takes some hundred kilobytes, until it is checked.
- **A full disk:** photos that do not fit are not added, and the app says so. If only the large copy does not fit, the original stays.
- **Signing out** keeps everything, because it is nowhere else. **Deleting the account** deletes it.

**Photos from older versions of the app** were uploaded, and are deleted there. A phone still shows the copies that it happens to have in its cache, until Android empties that. Adding the same file again brings the picture back, and makes no second ticket.

While photos wait to be [read](reading.md), a [job](../app/android/src/Work.kt) tells Android to let the app go on without being on the screen. It only keeps the app alive: Rust works as always, and says how far it is ([background.rs](../app/src/background.rs)). After two minutes without success, the job ends, and Android starts it again later. If Android has closed the app by then, the photos wait until it is opened.

### Decisions

Each is a file first, in `decisions/` ([decisions.rs](../app/src/decisions.rs)), and a moment later in the database.

- A decision counts as saved once its file is on the disk. A thread that waits for nothing else writes it, so tapping stays instant, and a kill within the few milliseconds after a tap can still lose it.
- "Publish" is saved at once as well, but carried out only after the countdown. If the app is killed before that, it is carried out after the next start. "Undo" deletes the file first, and only then shows the photo again.
- Each has an ID. The ticket keeps the IDs of the last hundred that were carried out, in the same transaction as the change. So one whose file is still there is not carried out twice.
- A decision says which revision of the ticket the mapper saw, and which decision it builds on. If the map has changed in between, it is refused, and so are the later ones that build on it, because "Publish" could send something else without it. What an AI finds out in the same moment does not count as a change.

## Finding the place

1. One request to Overpass gets every business around all photos of the walk so far. `areas` keeps it. An AI looks for a place only in what is less than 12 hours old, and the map shows it whatever its age, up to 300 metres from a photo. Photos that arrive later only cause a request for what is around them, and none if they were taken within about 30 metres of a known one.
2. A decision model gets the text on the sign and the places within 250 metres. It returns a chance for each place, whether the name changed, and what kind of business it is. It gets neither the photo nor its position.
3. The app [settles the ticket](reading.md#when-a-match-is-settled) if the match is clear.
4. Otherwise it waits in `needs_choice` with the likeliest places.

### The address of a pin

A business on the map often has no address of its own. Whoever uses the map then takes that of the building around it. [address.rs](../app/core/src/data/address.rs) does the same, in this order:

1. The pin's own address.
2. That of the building around it.
3. That of a point inside the building or on its wall, such as an entrance. If there are several addresses, the closest one, and the app says that it is one of several.
4. None: the pin is outside a building, or the map has no address for the building.

The request in step 1 above also gets all buildings and addresses. So the address changes while the pin moves, also without a connection. More than 300 metres from the photo, the app says nothing. The address is only shown, never sent to OpenStreetMap.

## Sending

The phone makes the finished edit, with an ID, and sends it, one place after the other, each in a changeset of its own. That makes recovery simple, and allows a comment that says what changed. The code is [send.rs](../app/core/src/send.rs). [Why nothing is sent twice](publishing.md) is a page of its own.

`sending` in the ticket's document is the frozen edit, with the number of the changeset it was uploaded into, as long as nobody knows how that ended. The ticket is the queue, so nothing gets lost when the app stops.

- A new place can replace an old one, which is then deleted in the same upload. The edit keeps the old one's tags as the mapper saw them. If they are different by now, or if the old one is gone, the mapper chooses again. The same happens if OpenStreetMap refuses, because the point is a corner of a building (`in_use`).
- What was sent goes into what the phone knows around all its walks, so the next photo sees the map as it is.
- Every object is read again right before. A tag that has the value the mapper saw gets the new one. A tag that already has the new value stays. Anything else is a conflict: the ticket goes back to `needs_review` with the new values, and decisions about unchanged tags are kept. What the mapper wrote themselves is kept as well.
- Check dates never conflict. The later one stays.
- If another ticket has already changed the object in the same way, there is nothing left to send. A new place with the same name nearby is refused by the phone if the walk has added it before.
- OpenStreetMap applies an upload completely or not at all. If its answer gets lost, the phone [finds out](publishing.md#the-steps) before it sends anything again.
- The phone can know less than it should, for example after the app was installed again. A second change of an existing place does no harm, because its version is checked. A new place would be on the map twice. So before adding one, the app asks for the mapper's changesets that it made itself but does not know. It closes those that are still open, and looks for the same tags at the same position in those from there. If it finds them, the place counts as sent.
- If someone changes an object between reading and uploading, it is read again, up to three times.
- If the service does not work, the app waits, for longer each time up to 10 minutes, and tries again. If OpenStreetMap does not accept the permission any more, the places wait until the mapper signs in again. If it refuses one place, its ticket goes back to `needs_review`, and the others still go out.
- A ticket that is `ready` or `sent` can be neither reopened nor deleted, so nothing changes while it is on its way.

## Open questions

- ~~Can a model say where on the photo a fact is?~~ Yes. In the [comparison](../experiments/vision/README.md), the opening hours box was right in 140 of 142 readings.
- ~~Is the photo's capture day available?~~ Yes. Photos from the mapper's phone keep their time and time zone ([test](../experiments/phone/README.md)).
