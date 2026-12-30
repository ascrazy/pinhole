# Without an account

How Pinhole works without an account of its own, in four steps:

1. Photos stay on the phone. Done.
2. Finding the place, comparing it with the map, the to-do list and all decisions move to the phone. Done, and what this page is about.
3. Signing in with OpenStreetMap and publishing move there as well. Done: [publishing.md](publishing.md).
4. The server is only Pinhole AI. What is left is to [remove what it no longer needs](publishing.md#what-goes-later).

## Who does what afterwards

| Phone | Server |
| --- | --- |
| Photos, tickets, facts, places, decisions and progress | Accounts and invitations |
| Asks Overpass and the tile server itself | Says which servers those are |
| Asks ChatGPT itself, or Pinhole AI | Pinhole AI: passes questions on, and charges the budget |
| Signs in with OpenStreetMap, makes the finished edit and sends it, exactly once | Finishes what it got before phones did that |

## The parts

**[`core/`](../core/src/lib.rs)** has the rules: matching, comparing, opening hours and the finished edit. They are the server's own code, moved and not rewritten. A ticket is one document ([`Record`](../core/src/record.rs)), and each step is a function that changes it. A function either does all of it or returns an error and changes nothing. It knows neither a database nor a network, so the same photo gives the same result wherever it runs. Before the server's old way was removed, a test sent 600 random histories through both and compared every ticket. They were the same.

**The phone's database** is SQLite, one file for each owner: `<files>/user-<number>/pinhole.db`. Each ticket is a row with its document as JSON, and what is around the photos of a walk is a row as well. Every change is one transaction that is on the disk before the app says that it is done. The schema has a version (`user_version`), and an app that meets a newer one than it knows does not touch it.

**Decisions** are still saved as files first, because a tap must never wait. The worker then applies each to the database, in the same transaction as its ID, and deletes the file. If the app is killed in between, the ID says that it was done already. This is what the server did before, so files that an older app left are understood.

## Owners

Everything on the phone belongs to an **owner**: a mapper, by their number on OpenStreetMap, or nobody yet (number 0, a "guest"). Two other things are separate from that: the permission to edit in their name, which only Publish needs, and the session with our server, which only Pinhole AI needs.

| What happens | Whose data is shown | What moves |
| --- | --- | --- |
| First start | The guest's | |
| Signing in | The mapper's | Everything of the guest goes to them, with their ChatGPT plan |
| Signing out | The guest's, which is empty | Nothing. It is there again when the same mapper signs in |
| OpenStreetMap does not accept the permission any more | Still the mapper's. Publish asks to sign in | Nothing |
| The session with our server ends, or the invitation is taken back | Still the mapper's. Only Pinhole AI asks to sign in | Nothing |
| Someone else signs in after that | Theirs | Nothing. Only what a guest added moves |
| Deleting everything | The guest's | The mapper's folder is deleted, and what our server has if it knows them |

**Moving in** can be cut off at any moment. If the mapper has no folder on this phone, the guest's folder gets the new name, in one step. Otherwise, pictures go first, then all rows in one transaction, then the empty folder is deleted, and each start finishes what is left. If both have the same photo, the ticket that is further along stays, and the newer one if both are equally far.

Whoever uses the phone as a guest shares that with everyone who holds it. The app has no lock of its own.

## Photos without an AI

A photo is **read**, **waiting for an AI**, or **done by hand**. Without any AI, a waiting photo can be checked like any other: the map asks which place it is, and each detail has a row in which the mapper can write. There is no separate mode. What they write is a change like all others, with the source `user`.

If an AI is connected later, it reads the photos for which nothing was entered yet, by itself. For the others, there is a button on the photo. What the mapper entered stays, whatever the AI says: the place, and each detail that they wrote or decided about. Suggestions for the rest are added.

An AI that is connected but cannot go on, for example at its limit, is not "no AI": photos wait, as before.

## Pinhole AI

A question has an ID that the phone makes and saves before it asks. There is one answer for each ID and mapper, so asking again after a lost connection, or after the app was killed, costs nothing. If an answer is of no use, the next try has a new ID, and costs again.

| Request | |
| --- | --- |
| `GET /ai` | The models, and for about how many photos the budget is enough |
| `POST /ai/{id}?kind=read&waiting=2` | Asks. `waiting` is the number of photos that were read and still need their place, for which the budget is kept |
| `GET /ai/{id}` | The answer, if it took longer |
| `DELETE /ai/{id}` | The phone has saved the result. An answer that nobody deletes goes after 14 days |

Checking the question, reserving, charging and the limits stay as they are. The server no longer hears which photo it is about, or where that was taken.

## Publishing

"Publish" makes the finished edit, with an ID, in the same transaction that locks the ticket. Then the phone sends it. [How, and why never twice](publishing.md).

## What exists already

**Before the update**, the server had all tickets. The new app fetches them once, with `GET /export`: tickets with their facts, places and decisions, those on their way as well, and none of the pictures. It is one transaction together with the mark that it is done, and it is tried again until then. An account with a few hundred photos is some hundred kilobytes.

- Photos that wait in the outbox are added as before, now without a connection.
- Decisions that wait for a connection are applied after the import. The export says which of them the server has carried out already, so a lost answer does no harm.
- What is on its way keeps its ID, so the phone [asks how it ended](publishing.md#who-sends-it).
- A second phone gets the same once. From then on, each phone goes its own way.

The server's rows stay. Deleting them would be a pull request of its own.

## OpenStreetMap's servers

Checked on 2026-12-30. The details are in [openstreetmap.md](openstreetmap.md).

**Map tiles:** an app may ask the tile server itself, and the policy prefers that to a proxy. It must name itself, keep tiles for as long as their headers say, ask for old ones with a condition, never fetch ahead, and show the attribution. The phone does all of that.

**Overpass:** the public server is for people who map, and Pinhole is an app for editing. Its guidelines name one thing as a problem: an app "for more than just OSM mappers" that relies on it. The load does not grow by this step, since each walk still causes one request, now spread over many addresses. But anyone can now install the app and cause one, not only people who were invited. That is fine for a small number of mappers, and not for a public launch.

So **both addresses can be changed without an update of the app**: `GET /servers` has them, it needs no account, and the phone asks at most once a day. Without an answer, the addresses in the app count. If the owner decides for another Overpass server, it is one setting.

| Overpass | For | Against |
| --- | --- | --- |
| The public one (now) | Free, nothing to run | Not for a public launch, no guarantee |
| OpenStreetMap France, with a key | Meant for exactly this: preparing edits | The key would be in the app, for everyone to see |
| Through our server again | One place to limit and to cache | Our server sees positions again, and has to serve people without an account |
| Our own, or a paid one | No limits of others | Costs money or work |

## What could go wrong

| | |
| --- | --- |
| The app is killed between two steps | Every step is one transaction, or can be repeated. Tests stop after each |
| The disk is full | The change is refused, and the app says so. The file of a decision stays |
| The database is damaged | It is set aside, not deleted, and the app says so. Photos stay |
| The connection ends while something is published | [Nothing is sent twice](publishing.md#never-twice-never-lost) |
| An app from before the update | It is told to update. What it saved is taken over |
| Many phones behind one address of a mobile network | Overpass counts them as one and may refuse. The phone waits, longer each time |
| Someone changes the clock | Only how long the map around a walk counts as new depends on it |
