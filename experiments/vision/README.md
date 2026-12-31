# Vision model comparison

Reads the same photos with several models through Cloudflare AI Gateway, in the facts format of [docs/flow.md](../../docs/flow.md), and scores them. Photos, correct answers (`truth.json`) and results stay in `~/pinhole-m0`.

```sh
mise exec -- python3 experiments/vision/compare.py ember haiku --run 4 --max-dollars 0.10
mise exec -- python3 experiments/vision/compare.py --report
```

`--max-dollars` stops new requests once the estimate reaches the limit. Requests ask the gateway not to log photos or answers.

## Result, 2026-12-24

15 photos taken in Warsaw at night, 1500 × 2000 pixels. The three cheapest models read each photo three times, the others once. The correct answers were written by Claude from the same photos before the test, and not yet checked by a person.

| Model | Name | Hours | Wrong hours, but "clear" | Own phone | Wrong contact as the shop's | Hours box right | Seconds | $ per photo |
| --- | --- | --- | --- | --- | --- | --- | --- | --- |
| `meta/muse-ember-1.1` | 42/42 | 43/45 | 0 | 6/6 | 0 | 39/39 | 5 | 0.0009 |
| `anthropic/claude-haiku-5.5` | 42/42 | 40/45 | 1 | 4/6 | 2 | 38/39 | 7 | 0.0014 |
| `openai/gpt-6-luna` | 42/42 | 36/45 | 1 | 1/6 | 4 | 37/38 | 8 | 0.0010 |
| `google/gemini-3.5-flash-lite` | 13/14 | 15/15 | 0 | 2/2 | 1 | 13/13 | 7 | 0.0065 |
| `google/gemini-3.8-flash` | 13/14 | 14/15 | 0 | 2/2 | 1 | 13/13 | 14 | 0.0094 |

- Every request returned valid output in the strict format.
- No model mixed holiday notices into the regular hours, or reported trading Sundays as every Sunday. Haiku twice left out part of the Empik sign, marked as unsure.
- One photo, a distant Żabka door, caused 9 of the 17 misses: its small Sunday line is hardly readable at this size.
- Boxes are good enough to show where a fact is on the photo.
- Prices are Cloudflare's list prices on this date plus its 5% credit fee. All rounds together cost about $0.40.

15 photos are too few to rank models that are this close.

## Image size, 2026-12-24

The same signs from the original 12-megapixel photos, read twice by Muse Ember at each size. The app sends 3000 pixels.

| Long edge | Hours | Own phone | Wrong contacts | Input tokens |
| --- | --- | --- | --- | --- |
| 2000 | 28/30 | 3/4 | 1 | 4938 |
| 3000 | 28/30 | 4/4 | 0 | 5065 |
| 4000 | 29/30 | 4/4 | 0 | 5065 |

Beyond 3000 pixels the token count stays the same, so the model shrinks the image itself. All misses are the distant Żabka door, always marked as unsure.

## Reasoning effort, 2026-12-31

The same 15 photos at 3000 pixels, with prompt and schema version 3, each read three times by Muse Ember. The app used `medium` before, and uses `minimal` since.

| Effort | Name | Hours | Wrong hours, but "clear" | Own phone | Own website | Wrong contacts | Hours box right | Output tokens | Seconds | $ per photo |
| --- | --- | --- | --- | --- | --- | --- | --- | --- | --- | --- |
| `medium` | 42/42 | 42/45 | 0 | 6/6 | 9/9 | 0 | 38/39 | 1275 | 5.8 | 0.00085 |
| `low` | 42/42 | 43/45 | 0 | 6/6 | 9/9 | 0 | 39/39 | 911 | 5.1 | 0.00071 |
| `minimal` | 42/42 | 43/45 | 0 | 6/6 | 9/9 | 0 | 39/39 | 485 | 3.5 | 0.00056 |

With `low` and `minimal`, one of three readings got the hours of a sign wrong that `medium` read correctly each time. It was marked as unsure. The other misses are the distant Żabka door.

`google/gemini-2.5-flash-lite` without reasoning costs $0.0008 and read only 9 of 14 names, with wrong contacts on 3 of 15 photos. `@cf/google/gemma-4-26b-a4b-it` took over a minute for one photo and cost more than Ember.
