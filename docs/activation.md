# Activating Pinhole AI

Pinhole AI gives people a few photos before they trust the app with their ChatGPT plan. So it needs no account: the mapper taps *Activate*, reads what is sent, and agrees. Each phone gets its free photos once. [What they cost, and how that is counted](data-model.md#budgets-for-the-ai).

Nothing is sent before that. OpenStreetMap is [only for publishing](publishing.md), and neither has to do with the other.

## How the server knows a phone

Android has a number for each phone and app (`ANDROID_ID`), which stays the same when the app is installed again. Anybody could send any number, so the phone's secure hardware confirms it, with [key attestation](https://developer.android.com/privacy-and-security/security-key-attestation):

1. The app asks for a challenge: `GET /device/challenge`. It is good for five minutes.
2. [Device.kt](../phone/android/src/Device.kt) lets the hardware make a key for the SHA-256 of the challenge and the number. The hardware signs what it knows about that key, with certificates that lead to one of Google's public keys.
3. The app sends them with the number: `POST /device`. The key is of no more use, and deleted.
4. The server [checks them](../src/attestation.rs), and gives the phone a token for its questions.

| What the server checks | So this does not work |
| --- | --- |
| The signatures lead to Google, and none of the keys is on [Google's list](https://android.googleapis.com/attestation/status) of revoked ones | Making a proof up, or with a key that is known to be stolen |
| The key is in secure hardware | An emulator |
| The phone is locked, and its Android is as its maker has signed it | An Android that lies about its number or about the app |
| `me.ascrazy.pinhole` has asked, signed with our key (`app_signers`) | A changed copy of the app |
| The hash of the challenge and the number | Sending another number, or an old proof again |

**What still works for someone who wants more free photos:** resetting the phone, because it then has a new number. A key that was stolen and that Google does not know of yet. A hole in Android. Therefore all phones together can only spend `ai_budget_per_day`.

**Who cannot use it:** people with an unlocked phone or another Android, also GrapheneOS, whose key is not the maker's. The app says so and offers ChatGPT. Everything else works.

Google Play has something that also survives a reset (*device recall* of the Play Integrity API). It is a beta for apps that sell something in Google Play, so it is not for us.

A server for development has no `app_signers`, and believes everyone. With them, it is as strict as the real one.

## What the server keeps

| | |
| --- | --- |
| A hash of Android's number, how much was spent, and when it was activated | For good, so that the free photos do not start again |
| The hash of the token | Until it is turned off |
| Answers of the AI | Until the phone has saved what came of them, or for 14 days |

There is no account to delete. **Turn off and clear data** in the settings deletes the last two. The beginning of the hash is the code in the settings, such as `1A2B-3C4D`, with which the owner of the server finds a phone: `pinhole phones`, `pinhole give` and `pinhole forget-phone`. See [README](../README.md#pinhole-ai).

## From before

Until 2026-12-31, Pinhole AI needed an invitation, and signing in with OpenStreetMap a second time. After the update, it is off until the mapper activates it, and starts with the budget of a new phone. What was left of an account's budget is gone.

The old session is only used to [fetch what the server still has](local-first.md#what-exists-already), and then ended. The accounts, invitations and everything about them can go from the server together with the old photos' rows.
