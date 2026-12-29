# Reading photos

How a photo becomes facts and a place. The phone drives it: it decides what to ask the AI and when, and sends each question to a **provider**. The server keeps what is left to do and all results.

> The endpoints exist, but the app does not use them yet. Until it does, the server still reads the photos itself.

## Who does what

| Phone | Server |
| --- | --- |
| Prepares the picture for the model | Stores photos, tickets and results |
| Builds both questions and understands the answers, with the code in [`ai/`](../ai/src/lib.rs) | Hands out what is left to do, so that no two phones do the same |
| Decides when to try again, and when to give up | Remembers that, also when no phone is running |
| Goes on in the background | Gets the map around a walk from Overpass |
| Reports facts and chances | Checks them, compares them with the map, and [settles clear matches](../src/places/matcher.rs) |
| | Is the Pinhole provider, with its budgets |

## Providers

A provider answers two questions: what is on this photo, and which of these places is it? Each has its own models, format, limits and errors, and turns them into the same facts, chances and [kinds of trouble](../phone/src/provider.rs). There is only one, **Pinhole**: our server, which passes the question to Cloudflare AI Gateway and charges the mapper's [budget](data-model.md#budgets-for-the-ai). Everyone has it, so the app offers no choice.

What another provider, such as someone's own ChatGPT plan, will need, and is left open on purpose:

- **Its own answers after a cut-off.** Pinhole keeps a paid answer on the server. Another provider's answer only exists on the phone, which then has to save it before it reports the result.
- **Its own rule for settling a match.** Ours trusts the chance that Jev gives. A GPT model was [99% sure of a wrong place](https://github.com/ascrazy/pinhole/pull/88). The report has the name of the model, so the server can tell them apart.

## One photo

```text
phone                                   server                          AI gateway
  │ POST /walks/{id}/photos ─────────────▶ stores it, queues "read"
  │ POST /work ──────────────────────────▶ hands it out for 3 minutes
  │ prepares the picture                 │
  │ POST /work/{id}/answer ──────────────▶ checks, reserves ───────────▶
  │ ◀──────────────── the answer ───────── settles, keeps the answer ◀──
  │ POST /work/{id}/reading ─────────────▶ stores the facts, queues "find"
  │ POST /work ──────────────────────────▶ hands it out
  │ GET /work/{id}/places ───────────────▶ the map, from Overpass if needed
  │ POST /work/{id}/answer ──────────────▶ as above ───────────────────▶
  │ POST /work/{id}/place ───────────────▶ settles the match, or asks the mapper
```

| Request | Answer |
| --- | --- |
| `POST /work` | New tasks for this phone, how many are left, and when to ask again |
| `POST /work/{id}/answer` | Asks the AI. The body is the question in the format of the model, which the server only checks |
| `GET /work/{id}/answer` | The answer to what was asked before, or `no_answer` |
| `GET /work/{id}/places` | The facts and the places nearby |
| `POST /work/{id}/reading`, `/place` | Stores a result |
| `POST /work/{id}/failed` | Why it did not work, and when to try again, if at all |
| `GET /photos/{id}/for-reading` | The picture as the model gets it, for a phone that does not have the photo any more |

**Slow answers.** Cloudflare's proxy gives up on a request after 100 seconds, and a model may take longer. So after 40 seconds, the server answers 202, and the phone asks for the same answer with `GET`. The work goes on in between, and also if nobody asks again.

## States of a task

A task is a row in `jobs`. Each ticket has at most one that is not over.

| State | Meaning | Next |
| --- | --- | --- |
| `queued` | Nobody works on it. `run_after` can be in the future after a failure | A phone gets it |
| `running` | Belongs to `phone` until `leased_until` | A result, a failure, or free again |
| `succeeded` | The next task is queued, or the ticket is ready for the mapper | – |
| `failed` | The app gave up. The photo says why | "Try again" makes a new task |

**Phones that are gone.** With every `POST /work`, a phone lists the tasks that it works on. They stay with it for three more minutes, and so does a task that it asks about. Whatever else it once got is free again at once, so an app that was closed goes on right after it is opened. Tasks of another phone are free after the three minutes. A result that arrives later still counts, unless the task is over by then.

**An app that ends each time.** If phones have started a task ten times and never reported anything, it fails, because it is probably the reason.

## Nothing is paid twice

The answer to a question belongs to its task, whoever asks:

- While it is on its way, everyone who asks waits for the same one.
- Afterwards, it is in `ai_answers` until there is a result. So a phone that lost its connection, was stopped, or was replaced by another one gets the same answer.
- If a phone reports that an answer was of no use, it is deleted, and the next one costs again.
- If the server stops, it waits up to 20 seconds for answers that are on their way. What is cut off is [charged with its estimate](data-model.md#budgets-for-the-ai).

## What the server checks

Every task, question and result belongs to whoever is signed in. For everyone else, there is no such task.

- **Questions:** only the two models that the settings name, in their usual format without anything extra. At most 8 MB with one JPEG in it and 32 KB of words, and at most 8000 tokens for the answer. Someone could still ask something else with their own budget. That is accepted, because everyone is invited and has little of it.
- **Results:** known kinds of facts, texts of limited length, possible opening hours, and areas inside the photo. Chances only count for places that are around the photo.

**Results are private.** A picture that two mappers have is stored once, but each of them has it read, and sees only that. Otherwise a changed app could show others something false. Readings from before that were made by the server, so they stay for everyone who has the photo.
