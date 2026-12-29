# Vision model comparison

Reads the same photos with several models through Cloudflare AI Gateway, in the facts format of [docs/flow.md](../../docs/flow.md), and scores them. Photos, correct answers (`truth.json`) and results stay in `~/pinhole-m0`, or `~/osm-companion-m0` if that is still its name.

```sh
mise exec -- python3 experiments/vision/compare.py ember sol:high:low --run 4 --max-dollars 0.10
mise exec -- python3 experiments/vision/compare.py --report
```

`--max-dollars` stops new requests once the estimate reaches the limit. Requests ask the gateway not to log photos or answers. `sol:high:low` means the model, the image detail and the reasoning effort. Every request is also written to `spending.log`, next to the photos.

## GPT models for a ChatGPT plan, 2026-12-29

Could a GPT model read the photos, so that people can use their own ChatGPT plan? This is about reading only. [Finding the place](../match/README.md) has its own comparison, and the end of this section puts both together.

The same 15 photos, but as the backend sends them today: 3000 pixels, with prompt and schema version 3. GPT models were asked through the Responses API in the form that a plan needs. The two results from 2026-12-24 below used an older prompt and 2000 pixels, so compare only within a table.

| Model, detail, effort | Name | Hours | Wrong hours, but "clear" | Own phone | Own website | Wrong contact as the shop's | Seconds | $ per photo | Credits |
| --- | --- | --- | --- | --- | --- | --- | --- | --- | --- |
| `meta/muse-ember-1.1`, as today | 42/42 | 42/45 | 0 | 6/6 | 9/9 | 0 | 6 | 0.0008 | – |
| **`openai/gpt-6.2-sol`, high, low** | 42/42 | 45/45 | 0 | 6/6 | 9/9 | 0 | 7 | 0.0151 | 0.31 |
| `openai/gpt-6.1-terra`, high, low | 27/28 | 25/30 | 2 | 2/4 | 6/6 | 0 | 7 | 0.0066 | 0.13 |
| `openai/gpt-6.1-terra`, high, medium | 14/14 | 13/15 | 1 | 1/2 | 3/3 | 0 | 9 | 0.0081 | 0.17 |
| `openai/gpt-6.1-terra`, original, low | 14/14 | 13/15 | 0 | 1/2 | 3/3 | 0 | 6 | 0.0133 | 0.26 |
| `openai/gpt-6-luna`, high, medium | 42/42 | 36/45 | 2 | 1/6 | 6/9 | 7 | 8 | 0.0011 | 0.02 |
| `openai/gpt-6-luna`, original, low | 13/14 | 11/15 | 1 | 1/2 | 1/3 | 1 | 5 | 0.0014 | 0.03 |
| `openai/gpt-6-luna`, original, medium | 40/42 | 34/45 | 3 | 3/6 | 5/9 | 1 | 7 | 0.0017 | 0.04 |
| `openai/gpt-6-luna`, original, high | 13/14 | 11/15 | 1 | 1/2 | 1/3 | 1 | 10 | 0.0022 | 0.05 |
| `openai/gpt-5.6-luna`, original, low | 12/14 | 12/15 | 1 | 0/2 | 2/3 | 1 | 9 | 0.0030 | 0.06 |

45 are three runs, 30 are two, and 15 are one. Dollars are for a photo that OpenAI has not seen before, with its charge for writing to the cache and Cloudflare's 5%. Credits are explained [below](#what-a-walk-uses-of-a-plan).

- **Sol reads as well as Ember.** That it had three more hours right is no ranking: all three are the distant door of one photo, and Ember marked them as unsure.
- **Terra is safe with contacts, but leaves things out.** It never gave a wrong one, and missed a pale phone number on glass every time. With high detail, it also read only the first line of one shop's hours in all three runs, and called that clear.
- **Luna is not good enough** in any setting. It mixes up digits, and at a larger size it misread names instead and gave up on handwritten hours.
- **Image detail:** with `high`, OpenAI shrinks a photo to 2,500 squares of 32 pixels, about 1370 × 1820. `original` keeps all 3000 pixels and doubles the input. It helped Luna with phone numbers, but not overall, and Sol doesn't need it.
- **More reasoning** did not help Luna or Terra.
- **A stricter prompt** (`:digits`: read numbers one character at a time, and leave out what is unclear) did not help either: Luna still gave a wrong website, and Terra dropped a phone number that it had read before.
- `gpt-6.3-astra` costs four times as much as Sol and was not tested.

The misses were checked by eye. The expected answers looked right, except that one handwritten opening time can be read as 11 or 12.

### What a plan offers

Documented by OpenAI, read on 2026-12-29:

- Every current GPT model takes images, and the pages of Luna, Terra and Sol list [structured output and the Responses API](https://developers.openai.com/api/docs/models).
- An app asks for the [list of models](https://developers.openai.com/siwc/token-sharing-open-source/models-and-inference) after the sign-in. The examples there use `gpt-6.2-sol` and `gpt-6.1-sol`. No page says which other models an app gets.
- Codex and ChatGPT on Plus [have](https://learn.chatgpt.com/docs/pricing) Astra 6.3, Sol 6.2, Terra 6.1 and Luna 6. GPT-5.4, 5.5, 5.6 Sol and 5.6 Terra were [removed](https://learn.chatgpt.com/docs/models) for people who sign in with ChatGPT.
- A request [must](https://developers.openai.com/siwc/token-sharing-open-source/preview-limitations) have `store: false` and `stream: true`. It can't have a system message, `max_output_tokens`, `temperature` or `top_logprobs`. Images are allowed.
- `openai/decisions` is [an endpoint of its own](https://developers.openai.com/api/docs/guides/decisions), `/v1/decisions`. The documented one for plans is `/v1/responses`, and OpenAI [warns](https://developers.openai.com/siwc/token-sharing-open-source/errors-and-recovery) that support elsewhere is no permission to use another one.
- The pages disagree about who can use this: Plus and Pro in one, Go and Business as well in [another](https://learn.chatgpt.com/docs/sign-in-with-chatgpt).

Assumed, and only a real sign-in can show it: that an app gets both Sol and Luna, that strict structured output, `detail` and `reasoning.effort` work there as they do with an API key, and that the results are the same.

### What a walk uses of a plan

Requests from apps [count toward the plan's normal allowance](https://learn.chatgpt.com/docs/sign-in-with-chatgpt), and people can cap each app in ChatGPT's settings. OpenAI [publishes credits per token](https://learn.chatgpt.com/docs/pricing), at the same ratios as API prices: one credit is $0.04. It does not say how many credits Plus includes.

| For 20 photos | Credits | API price |
| --- | --- | --- |
| Sol reads, Luna finds the place | 6.5 | $0.32 |
| Sol does both | about 13 | $0.64 |
| Terra reads, Luna finds the place | 3.0 | $0.15 |
| Today: Ember and Jev | – | $0.02 |

As an estimate: OpenAI says that a typical Codex task with Sol takes 2 to 15 credits, and that Plus allows 17 to 180 messages with Sol in five hours. Together, that suggests 250 to 360 credits. A walk with Sol and Luna would then use about 2 to 3% of five hours, like one ordinary Codex task. There may also be a weekly limit, whose size is not published.

One photo takes about 8 seconds for both requests, so 20 photos take about 3 minutes one after the other.

## Result, 2026-12-24

With `prompt-v2.md`. The script has moved on since then.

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
