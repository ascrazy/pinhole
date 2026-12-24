# Product flow

Draft 1, 2026-12-24. It builds on the [product brief](product.md) and wins where the two differ. The [backend plan](backend-plan.md) came earlier and is paused until this flow and its sketches are agreed.

**Promise:** I add the photos from a walk, and each one becomes a checked OSM edit in under a minute.

**Core idea:** a photo is a source of facts about a business. The app turns facts into suggested edits. Opening hours are one kind of fact, with special handling.

## A session

1. **Add** all the photos from a walk.
2. **Wait for nothing.** In the background, the app reads every photo, finds the business, and compares the facts with OSM.
3. **Open the inbox.** Each photo has one result: *needs your choice*, *changes*, or *still correct*.
4. **Check each one** against its photo.
5. **Send** the whole walk to OSM together.

Reading comes before choosing the place, because the name, type and hours on the sign help to find it.

## Which place, and what happened to it

The app suggests an answer with its reason. The mapper confirms anything except a clear match.

| Answer | Effect |
| --- | --- |
| Same place | Update its details |
| Same business, new name | Change the name, suggest keeping the old one as `old_name`, keep the other details |
| A different business took over | Keep the OSM object, replace name and type, remove the old business's contact details and hours |
| New place | Add it at a position the mapper sets |
| Closed or gone | Mark it as closed; use no other facts from the photo |

A photo alone often cannot tell these apart, so the app also uses what OSM has nearby. One test photo shows a butcher missing from OSM by name, but a butcher in the same area has exactly the same hours and the same name in French.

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
- If the app does not know how to map a fact, it stays a note.
- A fact missing from the photo is never a reason to remove something, except after "a different business took over".

**Still correct** is a useful result. A photo with only a name proves that the place exists. Confirming records the date in `check_date`, and in `check_date:opening_hours` if the photo shows the hours.

**Trading Sundays** are written the way most Warsaw mappers do: `Su 10:00-18:00 "tylko niedziele handlowe"`.

## What the first photos showed

15 photos from one evening, read by hand and compared with OSM. The matches are likely but unconfirmed: the copies had no location data.

| Result | Photos |
| --- | --- |
| Still correct | 6 |
| Something to change | 5 |
| Renamed | 1 |
| New, or replaced something | 1 |
| Several possible branches | 2 |

Two of the 15 show no opening hours. At least two include holiday hours.

## What this changes in the backend plan

- Read the photo before choosing the place, not after.
- Store facts with their kind, owner and position in the photo, instead of a fixed list of fields.
- Allow edits that remove tags, add a place, or mark one as closed.
- Record check dates.
- Support trading Sundays in the hours format.
- Group photos into walks, and send a walk together.
- Plan sending to OSM earlier. Without it, every edit still has to be typed in another editor.

Storage, backups, the job queue and the opening-hours checks still fit.

## Open questions

- Is the inbox sorted by result, or in walking order?
- Are the five answers about a place enough?
- Do changes start as accepted, or does each need a tap?
- Which extras are worth offering first?
- Do original phone photos keep their location when they reach the app?
