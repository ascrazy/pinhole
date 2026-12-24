# Milestone 0: check the assumptions

Experiments for [Milestone 0 of the backend plan](backend-plan.md#0-check-the-assumptions). The code in `experiments/m0` is throwaway.

| Check | Status |
| --- | --- |
| Opening hours library | Done; it changed the plan |
| Real phone photos | Waiting for photos |
| HEIC decision | Waiting for photos |
| Nearby search at five places | Tool works at one test location; waiting for places |
| Model through Cloudflare | Works with the made-up sign; waiting for real photos |
| No photos in gateway logs | Waiting for a look at the dashboard |

## Run it

Install the tools first; see the [README](../README.md#setup).

Keep photos, places and results outside the repository, for example in `~/osm-companion-m0`. Run commands from `experiments/m0`.

**Photos.** Transfer about ten photos the way you normally would, then:

```sh
cargo run -- photos ~/osm-companion-m0/photos
```

It reports whether GPS exists without printing coordinates. Add `--show-gps` to see them.

**Nearby search.** Copy `places.example.toml` to `~/osm-companion-m0/places.toml`, fill in five places, then:

```sh
cargo run -- nearby ~/osm-companion-m0/places.toml
```

Add `--all` to list every candidate.

**Opening hours.**

```sh
cargo run -- hours
```

`compare_hours.js` repeats the comparison with opening_hours.js; its header has the commands.

**Model.** Put the Cloudflare settings in `mise.local.toml`; see the [README](../README.md#secrets). Start with the made-up sign, which contains nothing private:

```sh
cargo run -- vision fixtures/sign-rotated-gps.jpg --out ~/osm-companion-m0/results
```

Then use real photos, naming the business as OpenStreetMap does:

```sh
cargo run -- vision ~/osm-companion-m0/photos/IMG_1.jpg --out ~/osm-companion-m0/results \
  --name "Bakkerij Voorbeeld" --category shop=bakery
```

`--dry-run` writes the exact image that would be sent and sends nothing.

**Logs.** After the first live request, open the gateway's logs in the Cloudflare dashboard. The entry should show tokens and cost, and no photo or response text.

## Results

### Opening hours, 2026-12-24

Tested 693 distinct `opening_hours` values from central Amsterdam and Munich with `opening-hours` 2.1.6, and compared with opening_hours.js 3.16.0.

- The library parsed 690 of 693.
- 580 were plain weekly schedules. One is never open. Our renderer kept the exact week for the other 579, and opening_hours.js read all 579 the same way.

**Late nights need a comma.** The plan joined days with `; `. In `Fr 22:00-02:00; Sa 10:00-16:00`, Saturday's rule replaces the whole of Saturday, so Friday ends at midnight. Both libraries read it that way, and the specification describes `; ` as replacing a day's hours. A `; ` changed the meaning of 76 of the 580 plain values. The renderer now uses `, ` when any day runs past midnight.

**Existing values cannot always be compared.** The two libraries disagree on 93 of the 690 parsed values:

| Values | Cause |
| --- | --- |
| 57 | Past midnight with `; `: they differ on whether an earlier rule also cuts the night before |
| 17 | Comments such as `"by appointment"`: Rust reads some as open, JavaScript as unknown |
| 10 | Open-ended times such as `17:00+` |
| 9 | A space in a day list: Rust reads `Sa, Su 17:00-02:00` as open all Saturday |

The plan now compares schedules only for values in our supported subset, and warns otherwise.

**A successful parse is not a strict check.** The library accepts `Mo-Fr 9:00-17:00`, `mo-fr 09:00-17:00` and `Mo-Fr 09:00-25:00`. It rejects `Mo-Fr 9-17`, `Mon-Fri 09:00-17:00` and a missing separator. For values typed by the user, save the library's normalized text.

### Model request, 2026-12-24

Checked with the SDK's mock client; nothing was sent.

- `anthropic` 0.5.0 supports a gateway address and bearer token. It calls Cloudflare's documented `/ai/v1/messages` address with the schema, effort and logging headers.
- The image sent is upright and contains no EXIF.

### First live request, 2026-12-24

The made-up sign went through the `osm-companion` gateway to Claude Haiku 5.5, using the SDK unchanged.

- Cloudflare accepted the image, the SDK's API version and the structured output. No Reqwest fallback is needed.
- Name, phone, website and hours were all correct: `Mo-Fr 09:00-17:30; Sa 10:00-16:00`. The December closure was reported as a notice, not as hours.
- It used 4,852 input and 891 output tokens and took 11 seconds, for about $0.001. The plan assumed 7,500 and 1,500 tokens. This image was smaller than a phone photo will be.
- The gateway-only token was enough.

The same sign was then sent with different name hints, to see whether the model repeats the hint instead of reading:

| Hint | Name returned | Subject visible |
| --- | --- | --- |
| Bakkerij Voorbeeld | Bakkerij Voorbeeld | Yes |
| None | BAKKERIJ VOORBEELD | Yes |
| Fietsenwinkel De Trapper | BAKKERIJ VOORBEELD | **No** |
| Bakkerij Voorbeeldt & Zonen | Bakkerij Voorbeeld | **Unsure** |

It never returned a name that was not on the sign, and it noticed the wrong business. The hint did change the capitals, so the plan now takes the name from `supporting_text`. Phone, website and hours were the same in all four runs. One run marked the clear hours as ambiguous, so expect some needless warnings. This is one clean, made-up sign; real photos will be harder.

## Data

`fixtures/opening_hours.txt` contains data from [OpenStreetMap](https://www.openstreetmap.org/copyright), © OpenStreetMap contributors, available under the Open Database License. `fixtures/sign-rotated-gps.jpg` is generated by `make_sign.py`; the shop is made up.
