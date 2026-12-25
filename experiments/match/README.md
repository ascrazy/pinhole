# Finding the place in OpenStreetMap

Which nearby place is the business on a photo? Each method gets the facts read from the photo, and every business within 250 metres from OpenStreetMap: 42 to 91 per photo. It must choose one or none.

```sh
mise exec -- python3 experiments/match/match.py rules jev gemini
```

The facts, places and correct answers stay in `~/osm-companion-m0/match`.

## Result, 2026-12-25

21 photos from one walk, each asked twice, with the places in both orders. "At 90%" counts answers whose probability was at least 90%.

| Method | Right place | At 90%: right | At 90%: wrong | Same, renamed or missing | Seconds | $ per photo |
| --- | --- | --- | --- | --- | --- | --- |
| `typesafe/jev-1.14.0` | 41/42 | 32 | 0 | 39/42 | 0.5 | 0.0003 |
| `google/gemini-decision-2` | 41/42 | 32 | 0 | 40/42 | 0.6 | 0.0006 |
| `meta/muse-ember-1.1` | 40/42 | 34 | 2 | 40/42 | 1.8 | 0.0004 |
| `anthropic/claude-haiku-5.5` | 40/42 | 27 | 0 | 39/42 | 2.0 | 0.0008 |
| `openai/decisions` | 39/42 | 19 | 1 | 38/42 | 0.5 | 0.0005 |
| Same words in the name, then the closest | 36/42 | – | – | – | 0 | 0 |

What the rules missed and most models found:

- a butcher under its former French name, with the same hours
- a clinic without a name in OpenStreetMap, by its type and hours
- "Bubbella", which is spelled "Bubella" in OpenStreetMap. The expected answer, prepared by Claude, was wrong here until the models disagreed with it.

The hard case is a chain with several branches: one Żabka is close but has other Sunday hours, and one is farther away with the hours on the sign.

**It also knows the kind of business.** Asked in the same request to choose among 140 OpenStreetMap tags, Jev was right or close for 20 of 21 photos, and its answers about the place stayed the same. That makes a request about 9,000 tokens long and costs $0.0004.

**A high chance is not enough.** Jev called the renamed butcher "the same" with 95%. The app therefore also compares the names.

**Positions are rough.** The phone reused its last position: 21 photos have only 7 different ones, and one place was 170 metres from its photo. Searching within 50 metres would miss many places.

Limits: one walk, answers not yet confirmed on the spot, and the question was reworded once after seeing the first results.
