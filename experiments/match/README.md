# Finding the place in OpenStreetMap

Which nearby place is the business on a photo? Each method gets the facts read from the photo, and every business within 250 metres from OpenStreetMap: 42 to 91 per photo. It must choose one or none.

```sh
mise exec -- python3 experiments/match/match.py rules jev luna::low --max-dollars 0.10
mise exec -- python3 experiments/match/match.py jev luna::low --test missing
mise exec -- python3 experiments/match/match.py --report
```

The facts, places and correct answers stay in `~/pinhole-m0/match`, or `~/osm-companion-m0/match` if that is still its name. `luna::low` means the model and its reasoning effort.

## GPT models for a ChatGPT plan, 2026-12-29

Could an ordinary GPT model replace Jev, so that people can use their own ChatGPT plan? [What a plan offers](../vision/README.md#what-a-plan-offers) rules out `openai/decisions`. The others give no chances, only a number from 0 to 100 that they state themselves.

The question is the one of `src/places/matcher.rs` today, with the 140 kinds of businesses. "Settled" is what the app would accept without asking the mapper: at least 90%, not renamed, and the names or contacts agree.

| Method | Right place | Settled: right | Settled: wrong | Kind | Seconds | $ per photo | Credits |
| --- | --- | --- | --- | --- | --- | --- | --- |
| `typesafe/jev-1.14.0`, as today | 41/42 | 29 | 0 | 42/42 | 0.5 | 0.0004 | – |
| `openai/decisions` | 39/42 | 17 | 0 | 42/42 | 0.5 | 0.0007 | – |
| **`openai/gpt-6-luna`, low** | 40/42 | 31 | 1 | 41/42 | 1.1 | 0.0009 | 0.02 |
| `openai/gpt-6-luna`, medium | 41/42 | 30 | 1 | 42/42 | 1.4 | 0.0009 | 0.02 |
| `openai/gpt-6.1-terra`, low | 20/21 | 15 | 0 | 21/21 | 2.0 | 0.0087 | 0.17 |
| `openai/gpt-6.2-sol`, low, 6 hard photos only | 6/6 | 3 | 0 | 6/6 | 1.6 | 0.0171 | 0.33 |

The acceptable kinds were written down before the test, by Claude, with one or two for each photo.

**The stated certainty is not safe.** Luna chose the wrong branch of a chain at 99%. So the question is which rule can replace it. Two harder tests help, because every place that is settled in them is a mistake:

- **Missing:** the right place is taken out of the list, for the 18 photos that have one.
- **Alone:** a chain's right branch is missing, and only one other branch is there. That fits only two photos.

Wrong places that each rule settles:

| Rule, besides that the names or contacts agree | All: right | All: wrong | Missing: wrong | Alone: wrong |
| --- | --- | --- | --- | --- |
| Jev, at 90%, as today | 29/42 | 0 | 0/36 | 4/4 |
| Luna low, at 90% | 31/42 | 1 | 2/36 | 2/4 |
| Luna low, nothing else | 31/42 | 1 | 4/36 | 4/4 |
| Luna low, both orders of the list agree | 15/21 | 0 | 1/18 | 2/2 |
| **Luna low, and no other place in reach has a name that agrees** | 28/42 | 0 | 0/36 | 4/4 |

- **The last rule is as safe as Jev here, and asks about as often.** It needs no chance from the model, and works the same for every model in the table. What it always asks about is a chain with several branches in reach, which is where every wrongly settled match came from.
- **Asking twice is not safe:** a model can choose the same wrong branch both times.
- **"Alone" fails with every method, including Jev today** at 95 to 100%: a new branch that nobody has mapped is taken for the other one nearby. For places with a `brand`, the app could also want the opening hours to agree. That was not tested.

**One model or two:** Sol could do both, but Luna finds places for a twentieth of the price, and nothing here suggests that Sol is needed for it.

**One request or two:** one request with the photo and the places was not tested, because it would cost more. The places and kinds are about 6,500 tokens, which would be paid at Sol's price instead of Luna's: about $0.017 more per photo, to save $0.0009. It would also show the photo together with the places around it. With two requests, neither has both, although both come from the same ChatGPT account, so OpenAI could connect them.

Limits: the same 21 photos of one walk, and every wrongly settled match is from one chain. Terra saw each list in one order only.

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
