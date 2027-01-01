# OpenStreetMap's rules

How Pinhole uses OpenStreetMap, and which rules apply. All policies were read at their source on 2026-12-25, and those about tiles and Overpass again on 2026-12-30. They can change at any time, so read them again before a public launch.

**Must** is a requirement of a licence or a policy. **Should** is a recommendation of theirs. **Ours** is our own judgement, and no legal advice.

## Map tiles

[Tile usage policy](https://operations.osmfoundation.org/policies/tiles/). Since 2026-12-30, the phone asks tile.openstreetmap.org itself ([atlas.rs](../app/src/atlas.rs)). Before, our server did it for all phones, which the policy generally does not recommend.

| | Rule | How |
| --- | --- | --- |
| Must | A user agent that names the app, and not that of a library | `Pinhole/<version> (Android; +<address of our server>)`. That page leads to the app and to its source |
| Must | Follow the caching headers | Each tile is kept with [what they say](../app/core/src/tiles.rs), in the app's cache. On 2026-12-25 a tile was fresh for 3.5 hours and could be shown for 7 more days while a new one is fetched, so nobody waits. Without headers: 7 days |
| Must | Ask for old tiles with a condition | `If-None-Match` and `If-Modified-Since`. An unchanged tile is an empty answer instead of about 10 to 30 KB |
| Must | No bulk download, no fetching ahead, no offline maps | Only what is on the screen, one tile at a time. A new view replaces what is left of the old one. The quiet map behind the place of a photo is fetched when the photo opens, usually one or two tiles. Without a connection, there is only what was on the screen before |
| Must | Attribution on the map, never covered | Bottom right, above everything else, and a link to the licence |
| Must | No `Referer` from an app, no `no-cache` | Neither is sent |
| Should | Be able to change the address without an app update | `GET /servers` on our server has it, from `tiles_url` in the settings. The phone asks at most once a day. The attribution is in the app |
| Should | HTTP/2 | No. With one tile at a time, it would save nothing |
| Should | A link to "Report a map issue" | No. Whoever uses Pinhole can fix the map |
| Should | A contact on the website | **Open:** the landing page only leads to the repository |

After an error, the server is left alone for 2 seconds, or a minute if it refused, and longer each time up to an hour, or for as long as it asks. Old tiles are shown meanwhile. The copies take at most 100 MB, and Android can delete them.

**What changes for privacy:** OpenStreetMap now sees the address of a phone and which part of the map it shows. Our server does not see that any more.

**The map behind the place of a photo only says "© OSM"** (ours). It is a pale strip of about 7,500 m² without room for more, and a tap on it opens the map that has the whole name and the link. The [attribution guidelines](https://osmfoundation.org/wiki/Licence/Attribution_Guidelines) make an exception for small thumbnails, and for pictures of less than 10,000 m² (read on 2026-12-29). The tile policy itself names no exception, so the strip has the short form.

**The map behind the first steps** is no tile. It is a piece of Cambridge that comes with the app, as outlines of water, streets and railways ([cambridge.txt](../app/map/cambridge.txt), under the Open Database License like all of this data). [make.py](../app/map/make.py) asked Overpass for it once, so no phone ever does. The pin of the last step points to the [registered office](https://osmfoundation.org/wiki/Contact) of the OpenStreetMap Foundation. The map has the whole attribution, with a link to the licence.

## Places nearby

[Overpass's guidelines](https://dev.overpass-api.de/overpass-doc/en/preface/commons.html) and the [instance's policy](https://wiki.openstreetmap.org/wiki/Overpass_API#Public_Overpass_API_instances). The phone asks this server itself, too.

| | Rule | How |
| --- | --- | --- |
| Must | The public server is for people who map. Apps that only use the data are strongly discouraged, "as opposed to editing/maintaining OSM data" | Only used to prepare edits |
| Should | No app "for more than just OSM mappers" that relies on the public server | **A grey area** (ours) since anyone can use Pinhole without an account. It is only of use to someone who maps, but nobody checks that. See [below](#before-a-public-launch) |
| Should | At most about 10,000 requests and 1 GB a day | It counts by address, so each phone has its own. A phone makes one request at a time, only for photos that were added and not checked yet. What is around a photo is read once, and again after 12 hours only if an AI looks for a place |
| Should | Declare how much time and memory a query needs | 60 seconds and 64 MB. The defaults are 180 seconds and 512 MB |
| Ours | Say who asks | The same user agent as for tiles |

**[Places to update](flow.md#places-to-update)** asks for the businesses on the screen, without houses. It does so only when the map is still, never for more than about 24 squares of 360 metres, and not again for 15 minutes for what it knows. It waits for its turn behind the photos. Whoever moves the map a lot causes more requests than with photos, so this counts for the [public launch](#before-a-public-launch), too. In the centre of Minsk, two square kilometres were 1,930 objects and 1 MB before compression (2027-01-01).

After an error, a phone waits for half a minute, and longer each time up to six hours, or for as long as the server asks. Phones on a mobile network can share one address, and then they share its limit.

The businesses of a busy place in Berlin were 390 KB. With all buildings and addresses, for the [address of a pin](data-model.md#the-address-of-a-pin), one place is 1.3 MB in Warsaw and 2.6 MB in Amsterdam, and a street of 600 metres there 4.6 MB (2026-12-29). They come compressed, to about a fifth. For a photo that comes later, only what is new is loaded, and nothing for a door within about 30 metres.

## Edits

Since 2026-12-30, the phone sends them itself, and anyone with an OpenStreetMap account can publish.

[API usage policy](https://operations.osmfoundation.org/policies/api/), [API](https://wiki.openstreetmap.org/wiki/API_v0.6), [automated edits](https://wiki.openstreetmap.org/wiki/Automated_Edits_code_of_conduct), [organised editing](https://osmfoundation.org/wiki/Organised_Editing_Guidelines).

| | Rule | How |
| --- | --- | --- |
| Must | A user agent with name and version, at most 2 downloads at once, only for editing | One place after the other. An object is read right before it is changed |
| Must | Nothing personal | Tags and a comment about the place. No photo and no position of the mapper |
| Should | `created_by`, and a comment | `Pinhole <version>`, `source=survey`, and what changed, "as on its sign". For a place that is removed without a photo, `source=local knowledge` and "which is not there any more" |
| Should | The mapper writes the comment, not the app | **Not met**: the app writes it. See the open questions |
| Must | Show why someone may not edit, and lead to the website (403) | A blocked account gets a button to openstreetmap.org. The wiki asks for that |
| Must | Wait if there were too many changes (429). New accounts have 1,000 an hour | As long as OpenStreetMap says, also if the mapper taps |
| Ours | Ask for few permissions | `read_prefs` to know who it is, and `write_api` |
| Ours | Never overwrite others | The version is checked by OpenStreetMap, and the changed details by us. An unclear upload is looked up before anything is sent again, and a new place is looked for among the mapper's edits with this app before it is added. That takes two short requests for each new place |

## My changesets

The app shows what the mapper has changed, from the same API as above and under the same policy.

| | Rule | How |
| --- | --- | --- |
| Must | The API is for editing, "not for read-only purposes or projects" | **A grey area** (ours): these pages only read, but they are a small part of an editor and show mappers their own work, as other editors do. Only the account's own edits, and only while someone looks at them |
| Must | At most 2 downloads at once | One, whoever asks. The other one is left for sending places |
| Must | A user agent with name and version | The same as for tiles, with the contact |

Each phone asks for itself, with its own address. The newest 50 edits are one request, and so are 50 older ones when the list is scrolled to its end. Opening an edit takes two to five requests, once until the app is closed. An edit with more than 1000 objects is not downloaded.

**Automated edits** (ours): the code of conduct covers changes "without review individually by the person controlling the edits". Here, a model only suggests, and the mapper sees each place with its photo and sends it with its own tap. So it does not apply. It would, if there were a button for all places at once, if places were sent without a tap, or if mappers confirmed without looking. Checking dates (`check_date`) are added by the app, and are true because the mapper has just confirmed what the photo shows.

**Organised editing** (ours): the guidelines, which are no policy, are about "sizeable, substantial, coordinated editing initiatives" of several people. People who map their own streets are not one, however many use the app. If someone tells people what to map, or pays them, they are.

## Licence and name

[Attribution](https://osmfoundation.org/wiki/Licence/Attribution_Guidelines), [trademarks](https://osmfoundation.org/wiki/Trademark_Policy).

| | Rule | How |
| --- | --- | --- |
| Must | Credit OpenStreetMap, with a way to the licence | On each map (a [short form](#map-tiles) behind a place), in the settings and in the README, linked to the copyright page |
| Must | Share a database made from the data under the same licence, if it is made public | It is not public. Each phone keeps places near its photos. Do not publish the database without that licence |
| Must | A notice about the trademark, and no hint at an endorsement | In the settings and in the README. The settings show their logo next to the way to connect OpenStreetMap, as it is (3.3 of the policy), and with the notice on the same page. The name "Pinhole" has nothing of theirs. |

What the model reads comes from the mapper's own photo of a sign, not from another map. It is sent the names and tags of places nearby, which the licence allows.

## Before a public launch

- **Tiles:** another provider or our own, with its attribution in the app. The public server gives no guarantee, and can block us without notice.
- **Overpass:** our own instance, a paid one, or [OpenStreetMap France's](https://overpass.openstreetmap.fr/k/) with a key, which is meant for preparing edits. The public one must not be the backend of an app for everyone. `overpass_url` in the settings changes it for all phones within a day.
- **Contact:** a public page and address that someone reads.
- **My changesets:** ask the operators of the API whether they mind, or get the changes from a service made for reading, such as [OSMCha's](https://adiffs.osmcha.org/).
- **Edits:** anyone can publish since 2026-12-30. OpenStreetMap has no approval for editors, but expects that whoever makes one stays reachable and reacts when edits go wrong. So before many people use it: tell the community, add Pinhole to the wiki's list of editors, and look now and then at what is sent with it, for example by its `created_by` in [OSMCha](https://osmcha.org/). Consider a hint for people without experience, one changeset for several places of a walk, and a way to end publishing in versions that turn out to be wrong: today, only `GENERATION` does that, and only for those who use Pinhole AI.

## Open questions

- **Comments:** the wiki advises apps not to write them. Ours are specific and true, and a field for each place would cost the mapper a step. An optional field would follow the advice.
- **One changeset per place:** allowed, and it makes each change easy to follow and to revert. The guidelines warn bots and organised groups about many tiny changesets. Sending a walk's places together would need fewer requests, but would no longer send each place right away.
