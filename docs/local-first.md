# Without an account

How Pinhole works without an account of its own, in four steps:

1. Photos stay on the phone. Done.
2. Finding the place, comparing it with the map, the to-do list and all decisions move to the phone. Done, and what this page is about.
3. Signing in with OpenStreetMap and publishing move there as well. Done: [publishing.md](publishing.md).
4. The server is only Pinhole AI. What is left is to [remove what it no longer needs](publishing.md#what-goes-later).

## Who does what afterwards

| Phone | Server |
| --- | --- |
| Photos, tickets, facts, places, decisions and progress | Which phones use Pinhole AI |
| Asks Overpass and the tile server itself | Says which servers those are |
| Asks ChatGPT itself, or Pinhole AI | Pinhole AI: passes questions on, and charges the budget |
| Signs in with OpenStreetMap, makes the finished edit and sends it, exactly once | Finishes what it got before phones did that |

## The parts

**[`core/`](../core/src/lib.rs)** has the rules: matching, comparing, opening hours and the finished edit. They are the server's own code, moved and not rewritten. A ticket is one document ([`Record`](../core/src/record.rs)), and each step is a function that changes it. A function either does all of it or returns an error and changes nothing. It knows neither a database nor a network, so the same photo gives the same result wherever it runs. Before the server's old way was removed, a test sent 600 random histories through both and compared every ticket. They were the same.

**The phone's database** is SQLite, one file for the phone: `<files>/library/pinhole.db`. Each ticket is a row with its document as JSON, and what is around the photos of a walk is a row as well. Every change is one transaction that is on the disk before the app says that it is done. The schema has a version (`user_version`), and an app that meets a newer one than it knows does not touch it.

**Decisions** are still saved as files first, because a tap must never wait. The worker then applies each to the database, in the same transaction as its ID, and deletes the file. If the app is killed in between, the ID says that it was done already. This is what the server did before, so files that an older app left are understood.

## One library, three connections

Photos, places and decisions belong to the **phone**, in one folder: `<files>/library/`. Nobody has to be signed in for them, and nobody who signs in owns them. Two people who share a phone see the same photos. The app has no lock of its own.

The phone can have three connections, which know nothing of each other:

| Connection | For | What it changes |
| --- | --- | --- |
| OpenStreetMap | Publishing in someone's name | Only what goes out. [An edit goes only in the name of whoever published it](publishing.md#who-sends-it) |
| ChatGPT | Reading photos with a plan of one's own | Which AI can read |
| Pinhole AI | Reading a few photos for free. It is [activated](activation.md) for this phone, and nobody has to say who they are | The same |

Connecting, disconnecting or changing one of them moves, hides or deletes nothing, and leaves the other two alone. If a connection ends by itself, for example because the mapper withdrew the permission, only that one asks to sign in again.

**Deleting all photos and places** leaves the connections, the choice of an AI, and what is on OpenStreetMap or in the gallery. Edits that are not sent yet are gone, too. It first writes down that everything is to be deleted, so an app that is killed in the middle goes on with it at the next start. If it fails while the app runs, it is given up, because by the next start there can be new photos. The mapper hears that, and can try it again. Pinhole AI has [its own button](activation.md#what-the-server-keeps) to clear what our server has.

### From before there was one library

Until 2026-12-31, each mapper had a folder of their own, `<files>/user-<number>/`, and what was added without an account was in `user-0`. At the first start after the update, everything moves to the library ([library.rs](../phone/src/library.rs)):

1. The app looks into every list first. If a newer app has used one, nothing is touched.
2. Then one folder after the other: the pictures move, then photos that wait, decisions and answers of an AI. All rows of its list follow in one transaction. Each edit on its way gets the number of its folder as its author, and keeps its ID and changeset.
3. The library is opened anew, and has to have everything that the old list has.
4. Only then does the old folder go, by getting another name first, so that half a folder is never taken for a whole one.

It can be stopped at any point, and each start does what is left. Tests stop it before every single change on the disk, with [folders that the app before really made](../phone/tests/data/phones/README.md). If it does not work five times, for example because the phone is full, the app says so and goes on with what is there. The rest stays in its folder until the next start.

- **The same photo in two folders:** the ticket that is further along stays. Of two on their way, it is the one that may be on the map already.
- **What does not fit** goes to `library/set-aside/`: a damaged list, or another file with the same name. Nothing is thrown away.
- **Who had signed out:** their photos are visible again, to everyone with the phone.
- **ChatGPT:** if several mappers had connected a plan, that of whoever was signed in last stays. The others are ended.
- **Pinhole AI switched off:** there is no switch any more. Whoever had it off is disconnected, so that no photo goes there without being asked.
- **An older app** does not know the library, so going back shows an empty app. The photos are still there after the next update.

## Photos without an AI

A photo is **read**, **waiting for an AI**, or **done by hand**. Without any AI, a waiting photo can be checked like any other: the map asks which place it is, and each detail has a row in which the mapper can write. There is no separate mode. What they write is a change like all others, with the source `user`.

If an AI is connected later, it reads the photos for which nothing was entered yet, by itself. For the others, there is a button on the photo. What the mapper entered stays, whatever the AI says: the place, and each detail that they wrote or decided about. Suggestions for the rest are added.

The same is true while an AI is connected but cannot go on, for example at its limit. The photos stay [in line](reading.md#the-line) for it.

## Pinhole AI

A question has an ID that the phone makes and saves before it asks. There is one answer for each ID and phone, so asking again after a lost connection, or after the app was killed, costs nothing. If an answer is of no use, the next try has a new ID, and costs again.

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

**Before the update**, the server had all tickets. The new app fetches them once, with `GET /export`: tickets with their facts, places and decisions, those on their way as well, and none of the pictures. It is one transaction together with the mark that it is done, and it is tried again until then. An account with a few hundred photos is some hundred kilobytes. For whom that was done is written down for each account, so nothing comes back that was removed. Someone who only publishes gets it as well when they sign in: with a session that is only for that, and ends right afterwards.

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
