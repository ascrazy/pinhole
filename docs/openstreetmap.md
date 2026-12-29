# OpenStreetMap's rules

How Pinhole uses OpenStreetMap, and which rules apply. All policies were read at their source on 2026-12-25. They can change at any time, so read them again before a public launch.

**Must** is a requirement of a licence or a policy. **Should** is a recommendation of theirs. **Ours** is our own judgement, and no legal advice.

## Map tiles

[Tile usage policy](https://operations.osmfoundation.org/policies/tiles/). The phone asks our server, which asks tile.openstreetmap.org and keeps a copy: a caching proxy in the policy's words.

| | Rule | How |
| --- | --- | --- |
| Must | A clear user agent, and for a proxy one with a contact | `pinhole/<version> (+<page>)` or `(contact: <address>)`, from `PINHOLE_CONTACT`. **Without it, this rule is not met**, and the log has a warning |
| Must | Follow the caching headers | [tiles.rs](../src/tiles.rs). On 2026-12-25 a tile was fresh for 3.5 hours and could be shown for 7 more days while a new one is fetched, so nobody waits. Without headers: 7 days |
| Must | Ask for old tiles with a condition | `If-None-Match` and `If-Modified-Since`. An unchanged tile is an empty answer instead of about 10 to 30 KB |
| Must | No bulk download, no fetching ahead, no offline maps | Only what is on the screen, one tile at a time. A new view replaces what is left of the old one. What the phone [gets ready](data-model.md#ready-without-a-connection) for reviewing without a connection has no tiles, so the map is then plain, with all its pins. The quiet map behind the place of a photo is fetched when the photo opens, usually one or two tiles |
| Must | Attribution on the map, never covered | Bottom right, above everything else, and a link to the licence |
| Must | No `Referer` from an app, no `no-cache` | Neither is sent |
| Should | Be able to change the address without an app update | `tiles_url` on the server. The attribution is in the app |
| Should | HTTP/2 | No. With one phone asking for one tile at a time, it would save nothing |
| Should | A link to "Report a map issue" | No. Whoever uses Pinhole can fix the map |

After an error, the server is left alone for 2 seconds, or a minute if it refused, and longer each time up to an hour, or for as long as it asks. Old tiles are shown meanwhile. Two phones that want the same tile cause one request. The copies take at most 100 MB, because they share a small disk with the database.

**The map behind the place of a photo has no attribution** (ours). It is a pale strip of about 7,500 m², and a tap on it opens the map that has one. The [attribution guidelines](https://osmfoundation.org/wiki/Licence/Attribution_Guidelines) make an exception for small thumbnails, and for pictures of less than 10,000 m² (read on 2026-12-29). The tile policy itself names no exception. If the operators see it differently, the strip gets a small "© OSM".

**Why a proxy, although the policy generally does not recommend one** (ours): OpenStreetMap does not learn the addresses of our users and where they look, several people share one copy, requests come from one place with a contact, and the provider can change without a new app. Against it: one more thing to run, all requests come from one address, which could be blocked for everyone at once, and our server sees where people look. It knows that from their photos anyway. If the phone asked directly, it would have to do everything in the table above itself.

## Places nearby

[Overpass's guidelines](https://dev.overpass-api.de/overpass-doc/en/preface/commons.html) and the [instance's policy](https://wiki.openstreetmap.org/wiki/Overpass_API#Public_Overpass_API_instances).

| | Rule | How |
| --- | --- | --- |
| Must | The public server is for people who map. Not for apps that only use the data, or that are for more than mappers | Only used to prepare edits, and only by invited mappers |
| Should | At most about 10,000 requests and 1 GB a day | One request at a time, only for photos that arrive. What is around a photo is read once in 12 hours |
| Should | Declare how much time and memory a query needs | 60 seconds and 64 MB. The defaults are 180 seconds and 512 MB |
| Ours | Say whom to contact | The same user agent as for tiles |

The businesses of a busy place in Berlin were 390 KB. With all buildings and addresses, for the [address of a pin](data-model.md#the-address-of-a-pin), one place is 1.3 MB in Warsaw and 2.6 MB in Amsterdam, and a street of 600 metres there 4.6 MB (2026-12-29). Each photo that arrived late used to load the surroundings of the whole walk again. Now only what is new is loaded, and nothing for a door within about 30 metres.

## Edits

[API usage policy](https://operations.osmfoundation.org/policies/api/), [API](https://wiki.openstreetmap.org/wiki/API_v0.6), [automated edits](https://wiki.openstreetmap.org/wiki/Automated_Edits_code_of_conduct), [organised editing](https://osmfoundation.org/wiki/Organised_Editing_Guidelines).

| | Rule | How |
| --- | --- | --- |
| Must | A user agent with name and version, at most 2 downloads at once, only for editing | One place after the other. An object is read right before it is changed |
| Must | Nothing personal | Tags and a comment about the place. No photo and no position of the mapper |
| Should | `created_by`, and a comment | `Pinhole <version>`, `source=survey`, and what changed, "as on its sign" |
| Should | The mapper writes the comment, not the app | **Not met**: the app writes it. See the open questions |
| Ours | Ask for few permissions | `read_prefs` to know who it is, and `write_api` |
| Ours | Never overwrite others | The version is checked by OpenStreetMap, and the changed details by us. An unclear upload is looked up before anything is sent again, and a new place is looked for among the mapper's edits with this app before it is added. That takes two short requests for each new place |

## Your edits

The app shows what the mapper has changed, from the same API as above and under the same policy.

| | Rule | How |
| --- | --- | --- |
| Must | The API is for editing, "not for read-only purposes or projects" | **A grey area** (ours): these pages only read, but they are a small part of an editor and show mappers their own work, as other editors do. Only the account's own edits, and only while someone looks at them |
| Must | At most 2 downloads at once | One, whoever asks. The other one is left for sending places |
| Must | A user agent with name and version | The same as for tiles, with the contact |

The newest 50 edits are one request, and so are 50 older ones when the list is scrolled to its end. Opening an edit takes two to five requests, once until the app is closed. An edit with more than 1000 objects is not downloaded.

**Automated edits** (ours): the code of conduct covers changes "without review individually by the person controlling the edits". Here, a model only suggests, and the mapper sees each place with its photo and sends it with its own tap. So it does not apply. It would, if there were a button for all places at once, if places were sent without a tap, or if mappers confirmed without looking. Checking dates (`check_date`) are added by the app, and are true because the mapper has just confirmed what the photo shows.

**Organised editing** (ours): the guidelines, which are no policy, are about "sizeable, substantial, coordinated editing initiatives" of several people. A few invited people who map their own streets are not one. If someone tells people what to map, or pays them, they are.

## Licence and name

[Attribution](https://osmfoundation.org/wiki/Licence/Attribution_Guidelines), [trademarks](https://osmfoundation.org/wiki/Trademark_Policy).

| | Rule | How |
| --- | --- | --- |
| Must | Credit OpenStreetMap, with a way to the licence | On each map except the strip behind a place (see [above](#map-tiles)), on the account page and in the README, linked to the copyright page |
| Must | Share a database made from the data under the same licence, if it is made public | It is not public. The server keeps places near photos and what was edited. Do not publish the database without that licence |
| Must | A notice about the trademark, and no hint at an endorsement | On the account page and in the README. No logo is used, and the name "Pinhole" has nothing of theirs. |

What the model reads comes from the mapper's own photo of a sign, not from another map. It is sent the names and tags of places nearby, which the licence allows.

## Before a public launch

- **Tiles:** another provider or our own, with its attribution in the app. The public server gives no guarantee, and can block us without notice.
- **Overpass:** our own instance or a paid one. The public one must not be the backend of an app for everyone.
- **Contact:** a public page and address that someone reads.
- **Your edits:** ask the operators of the API whether they mind, or get the changes from a service made for reading, such as [OSMCha's](https://adiffs.osmcha.org/).
- **Edits:** tell the community first, and watch what new mappers send. Consider one changeset for several places of a walk.

## Open questions

- **Comments:** the wiki advises apps not to write them. Ours are specific and true, and a field for each place would cost the mapper a step. An optional field would follow the advice.
- **One changeset per place:** allowed, and it makes each change easy to follow and to revert. The guidelines warn bots and organised groups about many tiny changesets. Sending a walk's places together would need fewer requests, but would no longer send each place right away.
