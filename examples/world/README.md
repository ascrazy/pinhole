# The stand-in world

`main.rs` answers instead of OpenStreetMap, Overpass, the map's tiles and the AI. `scripts/dev up` starts it with a backend, uploads the photos, and reads them as the app would (`phone.rs`). Nothing in here is real: the shops are in the North Sea.

`shops.json` says for each photo what its sign shows and what the map knows. The number in front of a photo's name is its walk. `no-location.jpg` has none, because the backend refuses it: pick it in the app to see that. After adding one, run `python3 make_photos.py`, which needs Pillow. Any other photo shows a shop that is not on the map.
