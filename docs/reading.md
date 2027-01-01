# Reading photos

How a photo becomes facts and a place. The phone does it: it keeps what is left to do, decides what to ask an AI and when, and sends each question to a **provider**. Why it works without an account is in [local-first.md](local-first.md).

## Who does what

| Phone | Server |
| --- | --- |
| [Keeps the photos](data-model.md#where-the-pictures-are) and [everything about them](data-model.md#on-the-phone) | |
| Builds the questions and understands the answers, with the code in [`app/ai/`](../app/ai/src/lib.rs) | Is the Pinhole provider, with its budgets |
| Gets the map around a photo from Overpass, and compares it with the sign, with the code in [`app/core/`](../app/core/src/lib.rs) | Says which Overpass server that is |
| Decides when to try again, and when to give up | Keeps an answer until the phone has its result |
| Goes on in the background | |

What both have to agree on is in [`protocol/`](../protocol/src/lib.rs), and nothing else is in both. The server [checks the form](../worker/src/question.ts) of each question, and its tests do so with the questions that the app builds.

## Providers

A provider answers two questions: what is on this photo, and which of these places is it? Each has its own models, format, limits and errors, and turns them into the same facts, chances and [kinds of trouble](../app/src/provider.rs). There are two:

| | Pinhole | [ChatGPT](../app/src/chatgpt.rs) |
| --- | --- | --- |
| Who has it | Every phone on which it is [activated](activation.md), without an account | Whoever signs in with ChatGPT, also without an account |
| Where questions go | To our server, which passes them to Cloudflare AI Gateway. The picture in it is stored nowhere: not in the database, a log or a backup, and not in the gateway's log | From the phone straight to OpenAI |
| Who pays | We do, up to the phone's [budget](data-model.md#budgets-for-the-ai) | The mapper's plan, which has one allowance for this app, Codex and others |
| Reads photos | `vision_model` in the settings | `gpt-6.2-sol` |
| Finds places | `decision_model` in the settings | `gpt-6-luna` |
| Keeps an answer until its result is stored | On the server | [On the phone](../app/src/answers.rs) |

**The mapper decides [which one is used](../app/src/ai.rs).** The two are in an order, and the first one that is there does everything: Pinhole if it is activated, ChatGPT if a plan is connected. Connecting a plan puts it first, and the mapper can change that. The choice is for one phone, and stays there. Signing in to publish activates nothing.

**The next one does not take over** if the first one cannot go on, for example at a limit. Photos wait, and the app says why. Only an answer that Pinhole was asked for before still counts, because it is paid.

The list of photos shows whose AI read each one, by the model in its reading.

**The [example photo](flow.md#the-example) has no provider.** Its answers are a part of the app, and it goes past everything on this page: the choice of an AI, the budget, pauses and the connection.

## Without an AI

Then nothing waits. A photo can be checked right after it was added, on the same page as any other: the map asks which place it is, every detail of the place can be changed, and below them are those that a sign often has and the map lacks. What the mapper writes is a change like all others, and the [same rules](data-model.md#rules) apply. With another name, the app also asks about old details.

**If an AI is there later,** it reads the photos for which nothing was entered yet, by itself. On the others, a button on the photo asks for it. What the mapper entered stays: the place, and each detail that they wrote or decided about. The AI's suggestions for the rest are added. Without any AI, the same button leads to the two providers.

**If the AI cannot go on,** because the free photos are used up, a plan has stopped or the service does not work, photos keep their place in the line, and until then the mapper can check them like any others. So an AI never makes less possible than none. Only what is really about to be read is out of reach. Without a connection, photos stay in line.

## The line

1. Places of photos that are read already.
2. Photos that the mapper asked for, in the order in which they did.
3. All others in the order of the inbox, newest first.

Of the last free photos, no more are read at once than are left, so what comes first gets them. Each ticket says [whose turn it is](../app/core/src/data/mod.rs) (`Turn`), and every screen shows that.

## A ChatGPT plan

OpenAI calls it [ChatGPT plan usage](https://developers.openai.com/siwc/token-sharing-open-source). Its [terms](https://openai.com/policies/sign-in-with-chatgpt-terms/) are the reason for most of this:

- **Everything stays on the phone:** the tokens, whose plan it is, and why it does not work. The tokens are encrypted with a key of Android's keystore, and the app has no backup. Our server does not hear of it.
- **A phone has one plan.** Like the photos, it belongs to the phone, whoever is connected to OpenStreetMap.
- **Access lasts an hour.** The phone renews it, one thread at a time, because each renewal ends the secret before it.

**Connecting** happens on the page behind the circle, or from a photo. The app first says what it will send by itself, also in the background, because the terms ask for an express consent to that. Then it opens OpenAI's page in the browser, which [comes back](../app/src/chatgpt/sign_in.rs) to a port of 127.0.0.1. The first sign-in also registers the app for this mapper, and later ones use the same registration. While the browser is in front, a [foreground service](../app/android/src/SignIn.kt) keeps the app awake. Without it, Android freezes the app, and the browser waits without end.

**Disconnecting** ends the access here and at OpenAI. It keeps the registration for the next time. Nothing else ends it.

**A connection is only for one phone.**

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

The model says which place it is. Then [a rule decides](../app/core/src/places/matcher.rs) whether the mapper has to confirm that. It depends on the model, because not every one can be trusted in the same way.

In any case, the sign and the map have to agree on the name or, if the map has none, on the phone number or website. And the place must not have a new name. Besides that:

| Model | Settled if |
| --- | --- |
| Jev | Its chance is at least 90% |
| Any other, such as `gpt-6-luna` | No other place within 250 metres could be meant by the same name |

Jev measures its chances. A GPT model only states how sure it is, and was 99% sure of the wrong branch of a chain. In [a comparison](https://github.com/ascrazy/pinhole/pull/88) with 21 photos, the second rule was as safe as the first one, and asked about as often. What it always asks about is a chain with several branches nearby.

Neither rule notices a new branch that is not on the map yet, if exactly one other branch is nearby.

## One photo

```text
database of the phone            phone                           Overpass, Pinhole AI or ChatGPT
  │ a ticket, "read" ───────────▶ │ prepares the picture           │
  │ ◀── the question has an ID ── │ asks ─────────────────────────▶
  │                               │ ◀────────────────── the answer
  │ ◀── the facts, "find" ─────── │ forgets the answer
  │                               │ gets the map if needed ───────▶
  │ ◀── the question has an ID ── │ asks ─────────────────────────▶
  │                               │ ◀────────────────── the answer
  │ ◀── the match, or a question ─│ forgets the answer
```

[reading.rs](../app/src/reading.rs) does up to three photos and one place at a time. The picture is made from the original, which stays on the phone until the photo is read.

| What went wrong | What the phone does |
| --- | --- |
| The AI service is down, or Overpass | Tries again after 30 seconds, 2, 10 and 30 minutes, 2 and 6 hours, then gives up |
| The AI service has reached its spend cap, or all phones together what they may spend today | Leaves it alone for five minutes, as often as it takes |
| The mapper's own plan cannot be used | [Everything waits](#a-chatgpt-plan) |
| No connection | Keeps the task, and tries again until there is one |
| An answer that is of no use | Asks once more after 30 seconds, which costs again |
| The photo is damaged, or was refused | Gives up |
| The budget is used up | Photos wait, and can be checked by hand. The app asks every 15 seconds while it is on the screen. Places are listed without a suggestion |
| The app ends each time that it does this | Gives up after ten times, because it is probably the reason |

**In the background,** a [job](../app/android/src/Work.kt) keeps reading going, from Android 14 on. Tried on the emulator with Android 16:

| | Reading goes on |
| --- | --- |
| Another app on the screen, or the screen off | Yes |
| The app swiped away after leaving it | Yes |
| The app swiped away while it is on the screen, or stopped by Android | When it is opened again |
| Android before 14 | Only while the app is on the screen, which the app says |
| Everything waits for two minutes, such as for the AI service | Not until Android starts the job again, or the app is opened |

## Nothing is paid twice

Each question has an ID, which is in the phone's database before anybody is asked. It stays the same until there is a result, or until the answer turns out to be of no use.

- **Pinhole:** there is one answer for each ID and phone. While it is on its way, everyone who asks waits for the same one. Afterwards, the server keeps it until the phone has saved the result, or for 14 days. So a phone that lost its connection or was stopped gets the same answer. If the server stops, it waits up to 20 seconds for answers that are on their way. What is cut off is [charged with its estimate](data-model.md#budgets-for-the-ai).
- **ChatGPT:** the phone saves each answer as a file, together with what exactly was asked, before it does anything else with it.

## Pinhole AI

[How a phone gets its token](activation.md).

| Request | Answer |
| --- | --- |
| `GET /device` | The phone's code, and for about how many photos its budget is enough |
| `DELETE /device` | Turns it off, and deletes the answers that are still there |
| `GET /ai?waiting=2` | The models, and for about how many photos the budget is enough. `waiting` is how many photos were read and still need their place, for which it is kept |
| `POST /ai/{id}?kind=read&waiting=2` | Asks. The body is the question in the format of the model, which the server checks and writes anew |
| `GET /ai/{id}` | The answer to what was asked before, or `no_answer` |
| `DELETE /ai/{id}` | The phone has saved the result |

**Slow answers.** Cloudflare's proxy gives up on a request after 100 seconds, and a model may take longer. So after 40 seconds, the server answers 202, and the phone asks for the same answer with `GET`. The work goes on in between, and also if nobody asks again.

**What the server checks:** only the two models that the settings name, in [their form](../worker/src/question.ts) without anything extra. A question about a photo has the instructions, one JPEG of at most 3000 pixels with one text, and the schema of the answer. That is at most 8 MB with 32 KB of words, and at most 8000 tokens for the answer. A question about places has only text, of at most 256 KB. Everything else is refused at every level, such as a second photo or a link. The server then writes the question anew from what it understood, so the gateway gets only what was checked. A new field has to be in that form on the server before a phone sends it.

Someone could still ask something else with their own budget. That is accepted, because every phone has little of it, all together have a limit, and no single question costs much more than a cent.

It does not hear which photo a question is about, where it was taken, or what came of it.
