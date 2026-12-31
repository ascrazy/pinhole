# Pinhole

Take photos of business signs while walking the neighborhood. Later, work through an inbox of proposed OpenStreetMap edits, with the original evidence beside each change.

## One ticket per observation

1. Import a photo. Create a persistent ticket using its GPS coordinates and capture time. A photo without GPS is left out.
2. Find nearby businesses deterministically through [Overpass](https://wiki.openstreetmap.org/wiki/Overpass_API). Start at 50 m, allow expanding the radius, and order by proximity. Include nodes, ways and relations tagged as shops, amenities, offices, crafts, healthcare, tourism or leisure. The camera position may be across the street.
3. Show the photo, candidate names, categories and distances. The mapper chooses a business or marks it unmatched. Never assume the closest object is correct. A different business replacing the mapped one needs separate review.
4. Fetch current tags for the selected object. Use a vision model for OCR and interpretation. Prioritize opening hours, phone and website. Preserve supporting text and flag ambiguity, especially temporary notices. Never infer removal from missing evidence.
5. Show a field-by-field comparison alongside the photo. The mapper can edit, accept or reject each suggestion, skip the ticket, or finish with no changes. For example, accept new Saturday hours but reject a name change based on all-caps lettering.
6. Eventually, publish only approved changes through the [OSM editing API](https://wiki.openstreetmap.org/wiki/API_v0.6), then link the changeset in history. Live publishing requires OSM OAuth and is deferred from the initial backend.

## Scope and sequence

- **First backend:** single-user Rust service without accounts or authentication. Support existing businesses through review and a recorded publishing intent. See [backend model](backend-model.md).
- **Mobile:** Rust with [Rune](https://github.com/anomalyco/rune). Three main views: inbox, ticket and history. Validate gallery access, GPS metadata, map integration and share-sheet support on real devices early.
- **Accounts, since 2026-12-25:** sign in with OpenStreetMap, by invitation. Since 2026-12-31 only to publish, and without an invitation. Pinhole AI is [activated per phone](activation.md). See [flow](flow.md#signing-in).
- **Personal editor:** add OAuth, test against the OSM development environment, then enable explicit user-initiated publishing.
- **Field workflow:** offline collection, batch imports, sharing from the gallery, combining multiple photos and resumable processing. Keep photos private and on the phone; strip unnecessary metadata before model requests.
- **Later:** new POIs with precise placement and duplicate checks, closures and replacements. Consider regional search infrastructure only if needed.

Evaluate the workflow on 30–50 real neighborhood photos. Track missed matches, incorrect suggestions and active review time per accurate edit.
