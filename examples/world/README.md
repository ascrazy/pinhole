# The stand-in world

`main.rs` answers instead of OpenStreetMap, Overpass, the map's tiles and the AI. `scripts/dev up` starts it with a backend, adds the photos and reads them as the app would, and makes the copies that a phone would have of them (`phone.rs`). Nothing in here is real: the shops are in the North Sea.

`openai.rs` answers instead of OpenAI, for connecting a ChatGPT plan. It refuses what OpenAI's documentation says is refused, and the phone's tests use it as well. `scripts/dev chatgpt limit` and the like change how the plan is doing.

`shops.json` says for each photo what its sign shows and what the map knows. The number in front of a photo's name is its walk. `no-location.jpg` has none, because the app leaves such photos out: pick it there to see that. After adding one, run `python3 make_photos.py`, which needs Pillow. Any other photo shows a shop that is not on the map.
