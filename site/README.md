# The landing page and the download page

`index.html` is at `/`, and the pictures and fonts are at `/site/`. The page loads nothing from other servers.

It is as high as the window, and the screens get the height that the rest leaves. Only windows lower than 560 pixels scroll. On phones and upright tablets, the screens become a row to swipe through, which moves by itself until somebody touches it.

The screens are pictures of the real app in the light theme, 390 x 844 points at double size. The shops, their numbers and their photos are made up, and nothing of it is on OpenStreetMap. The map shows a real corner in Amsterdam. When the look of these screens changes, take them again.

The fonts are the Latin parts of Bricolage Grotesque and Inter from Google Fonts, under the licence in `OFL.txt`.

`app.html` is the page at `/app/`, where people download the app. `android.html` with the newest version comes in place of `{{android}}`. It has the header, colours and corners of `index.html`, so change them in both. Obtainium reads this page too, so it may only have one link to an APK. `/app/latest.json` has the same version for the app, which [offers updates](../docs/flow.md#a-newer-version).

## The Worker

[worker/](worker) serves all of this at `pinhole.ascrazy.me`, as a Cloudflare Worker of its own, apart from [Pinhole AI](../worker/README.md). It knows nothing about a release beforehand. When somebody opens the download page, it [asks GitHub](worker/src/newest.ts) for the newest published release, at most about once a minute, and the button leads to the app there. If GitHub does not answer, it offers what it found last. So a new app needs no new pages, and a release only has to be published at the right time.

[Releases](../README.md#releases) bring changes to the pages along. The landing page, pictures and fonts cost none of the 100,000 requests a day that the free plan allows for all Workers together. Opening the download page costs one, and so does downloading the app.

In `site/worker/`, after `npm ci`: `npm test`, `npm run check`, and `npm run dev` to see the pages. `PINHOLE_SITE_TRIAL=pinhole-site-trial npx cf deploy --profile pinhole-workers` puts them at a temporary address at `workers.dev`. Delete that Worker afterwards.

The backend in `server/` has the same pages for people who run Pinhole themselves, if it also offers the phone app. They are built into it, so a new picture or font needs a line in `server/src/api/site.rs`.

### Its address

Two routes lead there, which are added once in Cloudflare's dashboard, for the domain under *Workers Routes*. A deploy leaves them as they are, so the token for releases needs no permission for the domain.

| Route | Worker | |
| --- | --- | --- |
| `pinhole.ascrazy.me/*` | `pinhole-site` | The pages |
| `pinhole.ascrazy.me/api/*` | `pinhole-ai` | Older versions of the app, which ask for Pinhole AI at this address |

*SSL/TLS → Edge Certificates → Always Use HTTPS* has to be on for the domain. The Worker does not lead http to https, because it does not run for the landing page.

Routes need a proxied DNS record for the name. It is still that of the server on Fly.io, which answers again if the routes are deleted.
