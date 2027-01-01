# Product flow

It builds on the [product brief](product.md) and wins where the two differ. The [backend plan](backend-plan.md) came earlier; use it only for topics not covered here or in the [data model](data-model.md).

**Built so far:** everything below. Not built yet: joining photos of one business.

**Promise:** I add the photos from a walk, and each one becomes a checked OSM edit in under a minute.

**Core idea:** a photo is a source of facts about a business. The app turns facts into suggested edits. Opening hours are one kind of fact, with special handling.

## A session

1. **Add photos** from the gallery. They appear in the inbox at once. Nobody needs an account for that.
2. **Wait for nothing.** In the background, the AI that the mapper chose reads every photo and finds the business, and the app compares the facts with OSM. Without an AI, the mapper [says what is on the sign](#without-an-ai).
3. **Open the first photo** in the inbox.
4. **Check each one** against its photo. "Publish" sends it to OSM, and opens the next. The first time, it leads to [signing in](#signing-in).

Reading comes before choosing the place, because the name, type and hours on the sign help to find it.

## Screens

| Screen | Purpose |
| --- | --- |
| Inbox (home) | All photos that need the mapper, by day. The title leads to two other lists, Done and Skipped. The round button adds photos. Before the first photo, it says how the app works, in three steps |
| Photo | Checks one photo on one page, with a button for each change. "Publish" sends it and opens the next photo |
| Settings | Behind the gear on the home screen: the account that publishes, the AIs that read the photos, deleting everything, and the version of the app. A tap on the ID of the ChatGPT account, which is shortened in its middle, copies all of it. The page looks the same whether someone is signed in or not |
| My changesets | From the settings, while OpenStreetMap is connected: everything the mapper has changed on OpenStreetMap, with any app |
| Changeset | One of those: where it was, and what was there before and after. A button on the map opens it on the whole screen |
| Places to update | From the settings, while OpenStreetMap is connected: a map of the places around the mapper that nobody has changed for three months |
| Remove this place | From a pin on that map: everything that goes away if the place is taken off OpenStreetMap |
| Map | Fills the screen. To pick a place that the app did not suggest, or to put a new one there |

The phone reads the photos, so that goes on only while the app is running, also in the background. Without a connection, photos can be added all the same. They are read later, and the panel with the new photos says so. It has the button for more photos meanwhile. Photos added before are skipped.

**Everything stays on the phone:** the photos, what is on them, where they were taken, and all decisions. The AI that the mapper chose gets the picture, to read it. OpenStreetMap gets what is published, and Overpass and the map server which area is looked at. Our server gets nothing, unless the mapper uses Pinhole AI. So another phone of the same mapper starts empty. ([Details](local-first.md))

**A photo without a location is left out.** Nobody could look for its place, and asking where the mapper stood, only to suggest the business afterwards, would be the wrong way round. The phone notices it right after picking, so such a photo is neither kept nor read. The others go on as usual. The panel with the new photos says how many were left out, and a tap on "Why?" says what helps. That line goes away with the panel, which stays a little longer because of it, or once the mapper has confirmed it. If all were left out, the panel says only that.

"Add photos" uses Android's photo picker, which needs no permission, and asks it to keep the location. That works on the mapper's Pixel 10 ([test](../experiments/phone/README.md)). The picker lets the mapper decide about it, and [needs](https://developer.android.com/training/data-storage/shared/photo-picker/standard) Android 17 QPR1, or Android 13 with recent system updates. Otherwise, Android writes zeros instead of the location, in every photo. A camera without a signal can do that too, so the message only says how Android's picker works, and not that it was the reason.

## Signing in

**The app opens without it.** Only publishing needs it. The app asks at that moment, and afterwards the mapper is back where they were, with everything they did, also if Android has closed the app in between. In the settings, they can sign in at any time.

OpenStreetMap's page slides in over the app, the mapper allows it to edit in their name, and the page slides out again. The permission stays on the phone, which then sends their edits itself. Our server never gets it, and need not be there. The app is only for people who already map, so it does not offer to create an account. ([Details](publishing.md#signing-in))

- **In the mapper's own browser:** all web pages open as Android's Custom Tabs. Passwords and an earlier sign-in work there, the app cannot see what is typed, and no tab stays behind. A browser that has no Custom Tabs opens them as usual.
- **Whose photos they are:** the phone's. Everyone who uses it sees the same ones, whoever is signed in. ([Details](local-first.md#one-library-three-connections))
- **Places that wait for signing in** are said on the home screen, with a way to do it. If they are of someone else than who is signed in now, their photos say so, and offer to take them back.
- **OpenStreetMap does not accept it any more:** for example because the mapper withdrew the permission. Then it is as if nobody was signed in: the settings say who has to sign in again, and each photo that waits offers it. Everything else still works.
- **OpenStreetMap does not let someone edit:** the account is blocked, or has to look at new terms. Signing in again would not help, so the photo leads to the website, which says why.
- **Disconnecting** always asks, and says how many places are not sent yet. Photos and places stay, and what waits is sent when the same mapper signs in again. OpenStreetMap gets its permission back. It gives all phones of one mapper the same one, so they have to sign in again on their others.
- **Deleting all photos and places** always asks, and says how many are not sent yet. Nothing in the gallery or on OpenStreetMap goes, and everything stays connected.

## Pinhole AI

**A few photos for free, without an account.** A tap on *Activate* in the settings, or on a photo, first says what is sent: photos that are not read yet, also in the background. Only then does anything go to our server. It takes a second or two. ([Details](activation.md))

- **It does not work on every phone.** An unlocked phone or another Android hears so, with ChatGPT as the way on.
- **Free photos used up:** the panel with the new photos says so once, and leads to ChatGPT. So does each photo that is not read. All of them can be checked by hand, as without an AI. Deleting photos gives nothing back.
- **Turn off and clear data** always asks, and says what the server deletes and what it keeps. There is no account to delete. The photos stay.

## Without an AI

A photo can be checked right after it was added. The map asks which place it is. Then the usual page shows what the map says about it. Each detail there has a pencil and can be changed, and below them are those that a sign often has and the map lacks, with a plus. Opening hours are written as OpenStreetMap has them, and the app says below the line what they mean. For another type, there is the usual list.

A button on the photo, "Let an AI read this", leads to the two AIs. It is in nobody's way, and what was entered [stays](reading.md#without-an-ai). After a tap, it says what happens with this photo: "Next in line", "Reading…", then "Read by" with the name of the AI. If the AI cannot go on, it says that instead, such as "Not read · No free photos" or "Waits until 15:40", and a tap explains it and offers what helps. Only what can be tapped is as large as a button. The rest is a small note, and it grows and shrinks between the two.

## My changesets

The settings lead to a list of all the mapper's changesets, newest first and grouped by day. That is OpenStreetMap's word for what is published at once, so mappers know it from there. Here and in the code, they are also called edits. Those from iD, StreetComplete and other apps are in the list as well. Older ones load while scrolling. Those made with Pinhole have its logo, and all others a grey pencil and the name of their app. ([Screens](../app/docs/edits/screens.png))

Tapping one opens it at once with what the list knows: a small map, the comment, the time and the app. What it changed follows a moment later, one card per object. Changed tags use the same order, marks, colours and opening hours as [while checking](#checking-a-photo), with old values struck out above the new ones. Only the photo has filters and unchanged tags. For a whole object added or deleted, the heading says so once and the tags share one background. Moves and changes to shapes or relation members appear below the object name. Points without a name or any other tag are only counted. An edit with more than 1000 objects is not taken apart, but its page on OpenStreetMap is in the menu, like for all others.

The app is a small picture with its name, in the same line as the time, so that what changed starts higher up. The menu at the top right has "See it on OpenStreetMap" and, if the edit came from a photo in Pinhole, "See it in Pinhole". That opens the page of that photo, with the sign and what was sent, and the way back leads to the edit again.

All of this is public, and the phone reads it from OpenStreetMap each time. It needs no permission for that, only to know whose it is. The phone adds which photo an edit came from, which is there if it was published from this phone. The phone keeps the newest edits to show them at once the next time. Before its new name, Pinhole signed its edits as "OSM Companion", and those count as its own.

The button in the corner of the small map is the same as [while choosing a place](#screens). It opens the map on the whole screen, with the same marks and all of the changeset in view. There, it can be moved and zoomed, also as far out as the whole world, because a changeset can be that large.

The pages only show edits. Reverting one may come later.

## Places to update

**For planning a walk, or during one:** a map on the whole screen with the shops, cafes and other businesses that nobody has changed on OpenStreetMap for three months. A pin has the colour and the icon of its type, as on every other map. What is older has an orange halo around it: a narrow one after a year, and a wide one after three. Closer up, pins also have the name and the age. A tap on it says what it is and when it was last changed. It is the same list of businesses as [around a photo](../app/core/src/data/kinds.rs), so benches and bins are not in it.

- **It begins where the mapper is.** Android asks for that when the page opens, and nowhere else in the app. Without an answer, or with a no, everything works all the same: the map begins where the newest photo in Pinhole was taken, or else in the centre of Minsk. The position stays on the phone. The phone only listens for it while the page is on the screen.
- **Nothing jumps:** the map goes to the mapper once. From then on, only the blue point moves, and the button in the corner leads back to it. If the mapper moves the map first, it stays there.
- **Only the oldest ones:** a tap on the words at the top opens a drawer with a bar, on which the mapper chooses whether places need to be unchanged for three months, one year or three years. The map changes at once behind it, and the phone remembers the choice. There is nothing to choose for each age alone.
- **Too many places:** farther out than a few streets, the map asks to zoom in. It shows at most 250 pins, the oldest ones, and says so.
- **"Changed" is any edit**, also one that only corrected a tag from a desk. `check_date` is not looked at yet, and neither is how complete a place is.
- **What is missing on OpenStreetMap has no pin.** Places that were changed in the last three months have none either, and neither have those that the bar leaves out. The map below has most of them once it is close enough, so look there before adding one.
- **What the mapper publishes loses its pin at once.** What others change is seen after 15 minutes at most, when the map is moved or opened again: until then, the phone does not ask Overpass twice about the same streets.

### Removing a place

The card of a pin has a button for places that are gone. It leads to a page like the one for [checking a photo](#checking-a-photo), without the photo: the place, and all its tags, with those in red that go away. There is nothing to accept one by one, only "Keep it" and "Remove".

- **A single point is deleted** with everything that the map says about it, also its address. **A building stays,** and loses only what is about the business: the type, name, hours, contact details and the like. Its address, and what could be about the building itself, such as `start_date` or `wikidata`, stay. ([The rule](../app/core/src/rules/removal.rs))
- **An outline that is nothing but the business** cannot be removed here, because an outline of nothing would be left. The button leads to its page on openstreetmap.org instead.
- **It is published like a photo:** it leads to signing in if that is needed, the first time it is explained, and it can be taken back for five seconds, which leads back to the page. Until OpenStreetMap has it, the pin is pale, and its card says why it takes longer.
- **If someone else has changed the place** since the phone read it, it stays, and the app says so. Everything about it would go, so nothing of it may be new to the mapper. If someone else has removed it already, there is nothing to do.

Later, the same page is to let mappers edit any tag of a place, and the page of a photo those tags that the sign says nothing about. That is not designed yet.

## The home screen

It shows the photos of all walks as a grid, with a title for each day. The newest photo comes first, also within a day, so that what was just added is at the top. "Publish" goes through the inbox in the same order, also from one walk to the next.

The app opens with the **inbox**. Its title is a button that opens the menu with all lists, each with its number:

- **Inbox**: everything that needs the mapper. Photos in line for the AI are there as well, but they are darker and don't count. Those that could not be read have a red mark.
- **Done**: what the mapper finished. What could not be sent has an orange dot, and so have the title and the menu, whichever list is open, so that nobody misses it. The photo says why.
- **Skipped**: can be checked after all, which moves a photo back to the inbox.

**Walks** are no longer shown. Photos that are added together still become a walk in the [database](data-model.md), because they are compared with the map together.

Nothing is ever beside the round button at the bottom. The panel with new photos, the countdown after "Publish" and the bar for selected photos take its place, and it comes back after them. Messages are above it. While photos only wait for a connection, the panel itself has a small button to add more, because that can take days.

**Selecting photos.** A long tap on a photo selects it, and from then on a tap selects or unselects others instead of opening them. A bar at the bottom says how many are selected, and what can be done with all of them: "Skip" in the inbox, and "Delete" in every list, which asks once. Everything else that floats there disappears meanwhile, the round button as well, and comes back afterwards. Only "Undo" after "Publish" stays above the bar for its few seconds, because later is too late. The selection ends with the cross, the way back, another list, or the last photo that is unselected. Photos that are being read or are on their way to the map cannot be selected.

## The example

Whoever has no photos yet can try the app with one that is a part of it, below the first steps. It needs no AI, no account and no connection, and uses up nothing. Only the map's own pictures still come from the tile server.

- **The photo** is a [drawing](../app/example/make.py) of a café in Greenwich that does not exist. [door.json](../app/example/door.json) has what an AI would read on it, and the places around it, which are made up as well. It counts as taken at the moment it is added, so it is never an old photo.
- **Everything up to "Publish" is real:** the same rules compare the sign with the map, and every answer, edit and choice of a place works as with any other photo. Reading takes a few seconds, so that one sees what happens.
- **"Publish" only explains** what happens with one's own photos. "OK" puts the example into "Done", without a countdown, and leads back to the first steps.
- **It can never be published.** Its walk has a fixed ID, by which [the app knows it](../app/core/src/record.rs), and the step that makes a finished edit refuses it.
- **It is always marked,** and does not count as a place on the map. There is one at a time. Once it is deleted, and as long as there are no other photos, it is offered again.

## New photos

New photos take their place in the inbox right after they were picked, and keep it until they have a result. They are dark until it is their turn, with a clock if the mapper asked for them, and have a spinner while they are read. As soon as one has a result, it can be checked, while the others are still on their way. A small panel at the bottom says how far all of them have come, with one progress bar: grey for what is read, green for what is ready. It stays until all photos have a result, and then says for a few seconds how many are ready. A tap hides that at once. Without an AI, they are ready at once.

From Android 14 on, reading goes on when the mapper switches to another app or locks the phone. That needs no permission. Android wants a notification for it, which shows how many are ready, but only if the mapper allows notifications. So the first time that photos are on their way, the panel offers "Show progress when you leave the app". Android's own question only comes after a tap on that, and "No" beside it does without. Either way, the offer is over for good on this phone. If nobody answers, it goes with these photos and does not come back. It is not there if Android would not ask, on older Android versions, or while the panel has to say why photos wait. Everything else is the same without the notification. Swiping the app away while it is on the screen stops reading until it is opened again. Then it goes on by itself. Older Android versions stop it soon after switching, so there the panel says "Keep the app open until they are read." ([Details](reading.md#on-the-phone))

If the AI cannot go on, photos are not dark any more, because they can be checked by hand. The panel says why, and until when if that is known, with a button for what helps. "OK" brings the round button back. The panel does not come back for the same reason, unless reading went on in between or the app was closed.

## Checking a photo

A photo opens on one page: the photo, below it a block with the place, and below that everything the map says about the place, always in the same order. ([Why one page](https://github.com/ascrazy/pinhole/issues/34))

- **The place:** behind it is a pale map of the streets around it, with the place below its pin. It appears a moment after the photo. A tap on the block opens the map below the photo, to correct a wrong match or to move a new place. As long as nobody knows which place it is, the map is there from the start instead of the block and the list, because nothing can be compared yet. After another answer, everything is compared again, so all changes are open again.
- **What changes** has a colour, a mark and dark words, with the old value crossed out, and a round button with a tick at the right. A tap on the button accepts the change and fills the button, and another tap takes that back. Nothing is accepted without a tap, and there is no button to accept everything.
- **A tap on the row** opens the tag with all the room there is, and the photo zooms to it. This is for everything that takes more than a yes: writing another value, keeping what the map says, or leaving it out. Then it goes back to the list, and so do Android's way back and the one at the top left.
- **What stays** is grey, and says so if it matches the sign or if the mapper kept it. Check dates are set by themselves, so they have a colour but no button.
- **Rows stay in their place,** whatever the answers are. If the mapper keeps the map's name, the questions that came with the other name turn grey.
- **Why to look twice** is in the row itself, such as "The sign gives no days, so check them."
- **The extras on the sign** are at the end, with a plus instead of a tick. Nothing waits for them.

"Publish" is there from the start, but light and locked until every change is accepted or left out. It says how many are "left to accept". A tap on it scrolls to the first of them and puts an orange line around it, the phone buzzes once, and a toast says "Accept 3 changes before publishing" for three seconds. The app says "accept" for this everywhere, and not "answer" or "confirm". If nothing differs, the photo needs one tap.

**Tags, not names:** what is a tag is shown as on OpenStreetMap, here, in the list of edits and on the map: `addr:street` and not "Street", `shop=car_repair` and not "car repair". Mappers know the tags, and see exactly what is sent. There is no setting for it. Only opening hours are in words, such as "Mon–Fri 7:00–18:00", because they are compared with the sign. Another type can be two tags, such as `shop` removed and `amenity` added, which share a row and its button. Questions that are about more than one tag have words, such as "Type" and "Old details", and so does what a sign says without a tag for it.

**Opening hours** look the same everywhere, without columns: each line has the days and right after them the times, such as "Mon–Fri 8:00–20:00". Days that are alike share a line. Where something changes, the old line is crossed out above the new one, which is bold. What stays is there once. Where a change is open, a sentence above them says that the map has what is crossed out. A sign that says "closed" is shown that way, and days that neither the sign nor the map mentions are left out.

The main button always stays in the same place. It is blue only where it sends something to OSM. At the top right is a menu with everything else, in the same place too: ask in ChatGPT, skip the photo for now, or remove it for good. Removing asks first, unless the photo could not be read. What just appeared ignores taps for a quarter of a second, so that a double tap cannot accept something unseen, or take back what it accepted.

**Looking around on the photo:** a tap switches between the open tag, or all that was found, and the whole photo. Two fingers zoom in anywhere, and one finger moves the photo. That view stays, also while writing, until a tap brings that back or a tag opens. Tapping twice does not zoom, because every tap would then have to wait for a second one.

**Ask in ChatGPT** is for when the mapper is not sure how to map something. It opens the ChatGPT app with the photo and a text: what the sign and the map say, what was decided so far, the open tag, and what is being written. The text ends with "My question:". Without that app, Android asks where to share it. The text is also in the clipboard, in case an app takes only the photo. The photo is the copy without its metadata, but the text has the position. Nothing goes there without this tap.

## Without a connection

Everything up to "Publish" works, because it is all on the phone: adding photos, choosing a place, checking and deciding, also after a restart. What needs a connection waits, and goes on by itself:

- **Reading photos,** if an AI does it.
- **What is around a photo.** It is fetched once for the photos that were added together, and then stays. Photos that were added without a connection have no pins until there is one, but a new place can be put on the map.
- **The pictures of the map.** Those that were on the screen lately are still there. OpenStreetMap does not allow apps to fetch them ahead.
- **Publishing.** Such places are in "Done" with an orange dot.

## A newer version

There can be several new versions a day, so the app does not offer each of them. A drawer over the inbox offers one only once the installed version has been on the phone for a week. "Later" keeps it quiet for another week, and so does "Update". It comes when the app is opened, or when the mapper comes back after half an hour, and never over a photo or while they are doing something. The app looks for new versions in the background, at most every six hours, and what it finds is for the next time, so that nothing appears in front of a finger. Without a connection, nothing is said. The settings always show the version, with "Update" if there is a newer one.

"Update" leads to where the app came from: to Pinhole's page in Obtainium if that has installed it, and otherwise to the download page. The app does not install anything itself. ([Code](../app/src/update.rs))

## Publishing

"Publish" opens the next photo at once, and says the same on every photo, also if only the date of the check is sent. A bar at the bottom counts down five seconds, and a tap on it takes it back and returns to the photo. Until then, nobody else knows of it. After that, the phone makes the finished edit and sends it in the background. If the app leaves the screen earlier, that happens right away, and Android lets the app finish it. If the app is stopped before that, or has no connection, it is sent after the next start, or once there is one. What was taken back is never sent.

**The first time,** a question comes before that. It says that this goes to OpenStreetMap in the mapper's name, for everyone to see. Once confirmed, it does not come again on this phone, whoever is signed in. "Not now", going back or a tap beside it sends nothing, and the next tap asks again.

There is no list of finished places to send later, and no question about a comment: the app writes one, such as "Update the opening hours of Lira, as on its sign". Each place is a changeset of its own.

**What is done is locked.** Until the place is on the map, nothing can be done with its photo. Otherwise, a change could overtake the upload, and the app would have to publish a second version. Once it is on the map, the photo has a link to the place on openstreetmap.org, and its menu can remove the photo from the phone. It asks first, and says that what was published stays on OpenStreetMap. Reverting an edit in the app may come later.

Only what OpenStreetMap has is said to be on the map. Until then, also during the countdown, an empty inbox counts it as "not sent yet".

Beyond that, the mapper only hears of sending if it did not work:

- **Not sent yet:** no permission, no connection, or trouble at OSM. The photo says why, and the app keeps trying. If the connection was lost in the middle, it [finds out first](publishing.md#never-twice-never-lost) whether the edit has arrived.
- **The map changed:** someone else edited the same details in the meantime. The photo is back among those to check, and says so. What the mapper wrote is still there.
- **Not accepted:** OSM refuses this one place. Its photo is back among those to check as well, since it would wait forever.

## Which place

There is one question about the place: which one on the map is it, or is it not on the map yet? The app asks it unless the match is clear: the decision model gives it at least 90%, and the names agree as well. The second rule matters because the model called a renamed butcher "the same place" with 95%.

The app lists the few places that are likely. Every other one is chosen on the map, which starts close to the photo. A tap on a pin opens a card with the place's type, address, hours and contact details, and says whether the hours fit the sign. The card has two answers:

- **Use this place:** the photo shows this place. Its pin stays, and what the photo shows is changed. This is also for a business with another name.
- **Replace this place:** another business is there now. The old pin is deleted, and a new one takes its position, with nothing but what the photo shows. Both happen in one upload, so there is never a gap or a pair. Only single pins can be replaced. A building that also is a shop has no such button, because the building would disappear as well.

The map below the photo has a smaller card without buttons: a tap on a pin chooses the place, and the main button accepts it. Two icons at the bottom left of the map start a new pin, and open the map on the whole screen. A tap on the card opens it as well, with everything about the place and the button to replace it.

**The address:** while a new pin is moved, a bubble above it says which address it gets, or warns that it gets none, because it is outside a building or because the map has no address for that building. The cards of existing pins say the same. ([How it is found](data-model.md#the-address-of-a-pin))

**One map for old and new places.** "It's not on the map yet" puts a mark in the middle, and "Put it here" sets the new place. The other places stay visible and can still be tapped, which ends placing a new one. So the mapper can look around, start, and change their mind without leaving the map.

The app does not ask what happened to a place. A photo shows what is there now, and the mapper often does not know the history. Another name is a change like any other. With it, two more questions come up:

- **Type**, if the sign shows another kind of business.
- **Old details**: the phone number, website and so on that the map has and the sign does not show. They may belong to a business that has left. The mapper removes or keeps each of them. Address, floor and wheelchair access are not among them.

If the mapper keeps the map's name, neither is a question any more. The old name is not stored as `old_name`.

A new place also gets a position and a type. Its position can be changed on the same map.

A name alone often does not find the place, so the app also uses what OSM has nearby. One test photo shows a butcher missing from OSM by name, but a butcher in the same area has exactly the same hours and the same name in French.

## Facts

| Kind | Examples | Default |
| --- | --- | --- |
| Identity | Name, type, still there | Suggested |
| Opening hours | Weekly hours, trading Sundays | Suggested |
| Contact | Phone, website | Suggested |
| Extras | Wi-Fi, dogs allowed, parcel pickup, no appointment needed | Offered, left out unless added |

Rules for every fact:

- It points to its place in the photo and quotes the text.
- It says whose it is. Doors also show numbers for franchise sales, security companies and data-protection contacts. Those are never suggested as the business's own.
- A dated notice, such as holiday hours, is not a regular fact.
- If a sign gives times without days, the model assumes the usual days, and the app says that they are a guess. Days that the map already has win over the guess.
- If the app does not know how to map a fact, it stays a note.
- A fact missing from the photo is a reason to doubt what the map says only if the name has changed too.

**Still correct** is a useful result. A photo with only a name proves that the place exists. Confirming records the date in `check_date`, and in `check_date:opening_hours` if the photo shows the hours.

**Trading Sundays** are written the way most Warsaw mappers do: `Su 10:00-18:00 "tylko niedziele handlowe"`.

## What the first photos showed

15 photos from one evening, read by Claude in the planning chat and compared with OSM. Several cheaper models then read them too, with good results ([comparison](../experiments/vision/README.md)). The matches are likely but unconfirmed: the copies had no location data.

| Result | Photos |
| --- | --- |
| Still correct | 6 |
| Something to change | 5 |
| Renamed | 1 |
| New, or replaced something | 1 |
| Several possible branches | 2 |

Two of the 15 show no opening hours. At least two include holiday hours.

## What this changes in the backend plan

The [data model draft](data-model.md) works these out.

- Read the photo before choosing the place, not after.
- Store facts with their kind, owner and position in the photo, instead of a fixed list of fields.
- Allow edits that remove tags or add a place.
- Record check dates.
- Support trading Sundays in the hours format.
- Group photos into walks.
- Plan sending to OSM earlier. Without it, every edit still has to be typed in another editor.

Storage, backups, the job queue and the opening-hours checks still fit.

## Open questions

- Does the home screen need filters, or another order?
- Which extras are worth offering first? Wi-Fi, dogs, payment and appointments are offered now.
- Should "still correct" places get a new `check_date` every time, or only if the last check is some months old?
