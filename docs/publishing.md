# Publishing from the phone

How the phone signs in with OpenStreetMap and sends edits itself, without our server. This is step 3 of [local first](local-first.md). What OpenStreetMap does was read in the source code of its website, of cgimap and of the OAuth library on 2026-12-30.

## Never twice, never lost

These are public edits in people's names. The app can be ended at any moment, the connection can drop at any moment, and then nobody on the phone knows what has arrived. So there are three rules:

1. **An upload only goes into a changeset whose number is on the phone's disk**, in the ticket.
2. **As long as a ticket has such a number, no other changeset is opened for it.** First, the phone closes that one and asks OpenStreetMap what is in it.
3. **A decision is only over once the disk says so.** Until then, everything is tried again, and every step can be repeated.

### The steps

| | Step | If it is cut off here |
| --- | --- | --- |
| 1 | "Publish" freezes the edit, in the transaction that locks the ticket | The file of the decision is still there, and is carried out after the next start |
| 2 | If the ticket has a changeset number: close that changeset, and ask what is in it. Something: it is sent. Nothing: forget the number | The number is still there, so this starts over |
| 3 | A new place: look for it among the mapper's own edits with Pinhole that this phone does not know | Nothing has changed |
| 4 | Read the object, and compare it with what the mapper saw | Nothing has changed |
| 5 | Open a changeset | At worst, an empty one stays behind. It closes itself after an hour |
| 6 | Write its number to the disk | As in 5 |
| 7 | Upload everything in one request, which OpenStreetMap applies completely or not at all | **Nobody knows.** The number is there, so it goes on at 2 |
| 8 | Write to the disk that it is sent | As in 7. It turns out to be there |
| 9 | Close the changeset | It closes itself after an hour |

**Why step 2 is certain.** An upload that is still on its way could arrive after the phone has asked. So the phone closes the changeset first. OpenStreetMap locks a changeset for the whole time of an upload, so closing waits for one that has begun, and refuses one that comes later. Only an answer that says "closed" and "0 changes" counts as "nothing arrived". An empty download does not, because downloads come from a copy that can be behind.

**If the permission was withdrawn,** the phone cannot close anything. But the changeset closes itself after an hour, and everyone may read what is in it. So the phone finds out even then.

### What could break it

| | |
| --- | --- |
| An HTTP library repeats the upload by itself | It would add a new place twice in one changeset, which nothing above notices. Ours does not repeat anything, and a test makes sure that it stays that way |
| Two threads send at once, for example when someone signs out and in again quickly | The older one cannot write to the disk any more, so it never gets past step 6. If it was past that, the newer one starts at 2, and closes its changeset |
| The battery is empty | Each write is on the disk before the next step (`synchronous = FULL`) |
| The database is damaged and set aside, or the app is installed again | Its tickets are gone, so nothing sends them. If the mapper does the same place again, step 3 finds a new one, and an existing one has the values already |
| The phone's data is copied to another phone | The key for the token stays on the old one, so the mapper has to sign in there. Then the same: step 3, or the values are there already |
| Two phones have a photo of the same new place, and the mapper enters different details | **Not noticed.** Both are added, as with any other editor. Our server does not know about edits, so it cannot notice either |
| The mapper takes "Publish" back | That only works before step 1 |
| Someone else changes the place in the meantime | OpenStreetMap checks the version, and refuses. The phone reads it again, up to three times. If the same details differ, the mapper decides again |
| The clock is wrong | Nothing here depends on it |

### Removing a place

A place that is [taken off the map](flow.md#removing-a-place) goes through the same steps, as a ticket without a photo. The ticket is only there while the edit is on its way. Once OpenStreetMap has it, or refuses it, the ticket is deleted. Repeating a removal does no harm: what is gone already needs no upload.

## Who sends it

An edit belongs to whoever tapped "Publish", and says so (`author` in [`Sending`](../app/core/src/record.rs)). All photos on a phone are in one library, so another mapper can sign in while it waits. Then it stays where it is, and only goes out once its author is back. An edit without an author is never sent.

| Its author is | Nothing was uploaded yet | An upload has begun, and nobody knows how it ended |
| --- | --- | --- |
| signed in | It is sent | The phone finds out, and sends it again if nothing arrived |
| not signed in | It waits. Whoever is signed in now can take it back, check it, and publish it themselves | The phone only finds out, without a permission. It cannot be taken back until then |

### From before phones published themselves

Until 2026-12-30, phones handed their edits over to our server. A phone that was not opened since then can have one of which it does not know whether the server has sent it. The server cannot be asked any more, and it has no permission of anybody, so nothing of it can still arrive.

**The phone never sends such an edit by itself.** It goes back to the mapper with all decisions, and says that it may be on the map already ([`settle_from_before`](../app/core/src/record.rs)). If they publish it again, it is a new decision, and the rules above apply: a new place is looked for among their own edits first, and a detail that has the value already needs no edit.

## Signing in

1. The app makes a secret, and opens OpenStreetMap's page with its hash (OAuth 2 with PKCE, for a public client).
2. The browser comes back to `me.ascrazy.pinhole://openstreetmap` with a code.
3. The app exchanges the code and its secret for a token, and asks whose it is.

**The address** is one that only opens apps, not a web page of ours, so our server neither sees the code nor has to be there. Another app on the phone could claim the same address, but it has no use for the code without the secret. It could also start a sign-in of its own, but OpenStreetMap asks the mapper every time, because Pinhole is registered as an app that cannot keep a secret.

**The token** is encrypted by Android, with a key that never leaves the phone. It is in no log, no backup, and is never sent anywhere but to OpenStreetMap. Disconnecting gives it back. Without a connection, the app remembers to do that, and forgets it if the same mapper signs in again before. OpenStreetMap gives the same token to all phones of one mapper, so disconnecting one of them means that the others have to sign in again.

**When OpenStreetMap refuses:**

| | |
| --- | --- |
| 401: the token is over, for example because the mapper withdrew the permission | The app forgets it, and asks to sign in again |
| 403: the account may not edit now, because it is blocked or has to look at the terms | Signing in again would not help. The app says so, leads to the website, and tries again later |
| 429: too many changes in an hour | The app waits for as long as it was told |
