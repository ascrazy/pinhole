# Reading photos

How a photo becomes facts and a place. The phone drives it: it decides what to ask the AI and when, and sends each question to a **provider**. The server keeps what is left to do and all results.

## Who does what

| Phone | Server |
| --- | --- |
| [Keeps the photos](data-model.md#where-the-pictures-are), and prepares the picture for the model | Keeps tickets and results, and what it was told about the photos |
| Builds both questions and understands the answers, with the code in [`ai/`](../ai/src/lib.rs) | Hands out what is left to do, so that no two phones do the same, and only to a phone that can do it |
| Decides when to try again, and when to give up | Remembers that, also when no phone is running |
| Goes on in the background | Gets the map around a walk from Overpass |
| Reports facts and chances | Checks them, compares them with the map, and [settles clear matches](#when-a-match-is-settled) |
| | Is the Pinhole provider, with its budgets |

## Providers

A provider answers two questions: what is on this photo, and which of these places is it? Each has its own models, format, limits and errors, and turns them into the same facts, chances and [kinds of trouble](../phone/src/provider.rs). There are two:

| | Pinhole | [ChatGPT](../phone/src/chatgpt.rs) |
| --- | --- | --- |
| Who has it | Everyone, and it can be switched off | Whoever signs in with ChatGPT |
| Where questions go | To our server, which passes them to Cloudflare AI Gateway. The picture in it is stored nowhere: not in the database, a log or a backup, and not in the gateway's log | From the phone straight to OpenAI |
| Who pays | The mapper's [budget](data-model.md#budgets-for-the-ai) with us | The mapper's plan, which has one allowance for this app, Codex and others |
| Reads photos | `vision_model` in the settings | `gpt-6.2-sol` |
| Finds places | `decision_model` in the settings | `gpt-6-luna` |
| Keeps an answer until its result is stored | On the server | [On the phone](../phone/src/answers.rs) |

**The mapper decides [which one is used](../phone/src/ai.rs).** The two are in an order, and the first one that is there does everything: Pinhole if it is on, ChatGPT if a plan is connected. Connecting a plan puts it first, and the mapper can change that. The choice is for one phone, and stays there. Without any, photos wait.

**The next one does not take over** if the first one cannot go on, for example at a limit. Photos wait, and the app says why. Only an answer that Pinhole was asked for before still counts, because it is paid.

The list of photos shows whose AI read each one, by the model in its reading.

## A ChatGPT plan

OpenAI calls it [ChatGPT plan usage](https://developers.openai.com/siwc/token-sharing-open-source). Its [terms](https://openai.com/policies/sign-in-with-chatgpt-terms/) are the reason for most of this:

- **Everything stays on the phone:** the tokens, whose plan it is, and why it does not work. The tokens are encrypted with a key of Android's keystore, and the app has no backup. Our server only hears that a phone has an AI of its own, and which model gave a result.
- **A plan belongs to one mapper.** It is stored by their number on OpenStreetMap, so it never serves someone else who signs in on the same phone.
- **OpenAI's words are not passed on**, because they can name the account. Our server logs what a phone tells it, so that gets only the status and OpenAI's code.
- **Access lasts an hour.** The phone renews it, one thread at a time, because each renewal ends the secret before it.

**Connecting** happens on the page about the mapper. The app first says what it will send by itself, also in the background, because the terms ask for an express consent to that. Then it opens OpenAI's page in the browser, which [comes back](../phone/src/chatgpt/sign_in.rs) to a port of 127.0.0.1. The first sign-in also registers the app for this mapper, and later ones use the same registration. While the browser is in front, a [foreground service](../phone/android/src/SignIn.kt) keeps the app awake. Without it, Android freezes the app, and the browser waits without end.

**Disconnecting,** signing out of Pinhole and deleting the account end the access here and at OpenAI. The first two keep the registration for the next time.

**A connection is only for one phone.** On another one, the same mapper uses Pinhole until they connect their plan there, too.

| What OpenAI says | What the phone does |
| --- | --- |
| The limit is reached: the plan's, or the one for this app | Everything waits. It tries one photo when OpenAI says that there is more or, if it does not say, after 15 minutes |
| The sign-in is over | Everything waits until the mapper signs in again |
| This account must not do this, or a model is missing | Everything waits until the mapper tries again |
| OpenAI is down, or the answer breaks off | Like Pinhole's AI service below |
| No connection | Keeps the task, and tries again until there is one |
| The model refuses the photo | Gives up this photo |

An answer that breaks off after the question was sent probably counted against the plan. That is the only case in which something is asked twice.

## When a match is settled

The model says which place it is. Then the [server decides](../src/places/matcher.rs) whether the mapper has to confirm that. The report has the name of the model, because not every model can be trusted in the same way.

In any case, the sign and the map have to agree on the name or, if the map has none, on the phone number or website. And the place must not have a new name. Besides that:

| Model | Settled if |
| --- | --- |
| Jev | Its chance is at least 90% |
| Any other, such as `gpt-6-luna` | No other place within 250 metres could be meant by the same name |

Jev measures its chances. A GPT model only states how sure it is, and was 99% sure of the wrong branch of a chain. In [a comparison](https://github.com/ascrazy/pinhole/pull/88) with 21 photos, the second rule was as safe as the first one, and asked about as often. What it always asks about is a chain with several branches nearby.

Neither rule notices a new branch that is not on the map yet, if exactly one other branch is nearby.

## One photo

```text
phone                                   server                          AI gateway
  │ POST /walks/{id}/photos ─────────────▶ notes where and when, queues "read"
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
| `GET /photos/{id}/for-reading` | The picture as the model gets it, if an older version of the app uploaded it |

**Slow answers.** Cloudflare's proxy gives up on a request after 100 seconds, and a model may take longer. So after 40 seconds, the server answers 202, and the phone asks for the same answer with `GET`. The work goes on in between, and also if nobody asks again.

## On the phone

[reading.rs](../phone/src/reading.rs) does up to three photos and one place at a time. It saves nothing about them, because the server knows what is left.

- **When it asks for work:** after the start, after each new photo and each result, when a pause is over, and whenever the list of walks has photos in progress while it does nothing.
- **The picture** is made from the original, which stays on the phone until the photo is read.
- **Without a connection,** it keeps its tasks and tries again until there is one.

| What went wrong | What the phone does |
| --- | --- |
| The AI service is down, or Overpass | Tries again after 30 seconds, 2, 10 and 30 minutes, 2 and 6 hours, then gives up |
| The AI service has reached its spend cap | Leaves it alone for five minutes, as often as it takes |
| The mapper's own plan cannot be used | [Everything waits](#a-chatgpt-plan) |
| An answer that is of no use | Asks once more after 30 seconds |
| The photo is damaged, or was refused | Gives up |
| The budget is used up | Photos wait. Places are listed without a suggestion |

**In the background,** a [job](../phone/android/src/Work.kt) keeps reading going, from Android 14 on. Tried on the emulator with Android 16:

| | Reading goes on |
| --- | --- |
| Another app on the screen, or the screen off | Yes |
| The app swiped away after leaving it | Yes |
| The app swiped away while it is on the screen, or stopped by Android | When it is opened again |
| Android before 14 | Only while the app is on the screen, which the app says |
| Everything waits for two minutes, such as for the AI service | Not until Android starts the job again, or the app is opened |

## States of a task

A task is a row in `jobs`. Each ticket has at most one that is not over.

| State | Meaning | Next |
| --- | --- | --- |
| `queued` | Nobody works on it. `run_after` can be in the future after a failure | A phone gets it |
| `running` | Belongs to `phone` until `leased_until` | A result, a failure, or free again |
| `succeeded` | The next task is queued, or the ticket is ready for the mapper | – |
| `failed` | The app gave up. The photo says why | "Try again" makes a new task |

**A phone with an AI of its own** says so in the header `x-own-ai`. Its photos do not wait for the budget. While that AI cannot go on, the phone gives its tasks back with the code `own_ai_waits`. The server then shows no problem with the photo, because only the phone knows why.

**Phones that are gone.** With every `POST /work`, a phone lists the tasks that it works on. They stay with it for three more minutes, and so does a task that it asks about. Whatever else it once got is free again at once, so an app that was closed goes on right after it is opened. Tasks of another phone are free after the three minutes. A result that arrives later still counts, unless the task is over by then.

**Only a phone that has the photo reads it.** With every `POST /work`, a phone lists the hashes of the photos that it could read. It only gets those, and any photo that an older version of the app uploaded. Everyone can find places, because that needs no picture. So a second phone cannot get a task that it can't do, and `left` and `again_in_ms` say nothing about such tasks. The server does not remember which phone has what, so a photo that is added to a second phone can be read there at once.

**A photo that no phone has** waits in the queue, and nothing counts against it. Every other phone says "This photo is not on this phone" and that it can be added again or removed. The app cannot know whether the phone that has it will come back.

**An app that ends each time.** If phones have started a task ten times and never reported anything, it fails, because it is probably the reason.

## Nothing is paid twice

This is about Pinhole. A phone with a ChatGPT plan saves each answer as a file, together with what exactly was asked, before it does anything else with it. The file is deleted once the server has the result.

The answer to a question belongs to its task, whoever asks:

- While it is on its way, everyone who asks waits for the same one.
- Afterwards, it is in `ai_answers` until there is a result. So a phone that lost its connection, was stopped, or was replaced by another one gets the same answer.
- If a phone reports that an answer was of no use, it is deleted, and the next one costs again.
- If the server stops, it waits up to 20 seconds for answers that are on their way. What is cut off is [charged with its estimate](data-model.md#budgets-for-the-ai).

## What the server checks

Every task, question and result belongs to whoever is signed in. For everyone else, there is no such task.

- **Questions:** only the two models that the settings name, in their usual format without anything extra. At most 8 MB with one JPEG in it and 32 KB of words, and at most 8000 tokens for the answer. Someone could still ask something else with their own budget. That is accepted, because everyone is invited and has little of it.
- **Photos:** a hash, a size, a place on Earth and a time. The server cannot check more, because it never sees the picture.
- **Results:** known kinds of facts, texts of limited length, possible opening hours, and areas inside the photo. Chances only count for places that are around the photo.

**Results are private.** Two mappers can have the same picture, but each of them has it read, and sees only that. Otherwise a changed app could show others something false. Readings from before that were made by the server, so they stay for everyone who has the photo.
