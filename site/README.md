# The landing page and the download page

The backend serves `index.html` at `/`, and the other files at `/site/`, if it also offers the phone app. They are built into it, so a new file needs a line in `server/src/api/site.rs`. The page loads nothing from other servers.

It is as high as the window, and the screens get the height that the rest leaves. Only windows lower than 560 pixels scroll. On phones and upright tablets, the screens become a row to swipe through, which moves by itself until somebody touches it.

The screens are pictures of the real app in the light theme, 390 x 844 points at double size. The shops, their numbers and their photos are made up, and nothing of it is on OpenStreetMap. The map shows a real corner in Amsterdam. When the look of these screens changes, take them again.

The fonts are the Latin parts of Bricolage Grotesque and Inter from Google Fonts, under the licence in `OFL.txt`.

`app.html` is the page at `/app/`, where people download the app. `server/src/api/download.rs` puts the newest version in place of `{{android}}`. It has the header, colours and corners of `index.html`, so change them in both. Obtainium reads this page too, so it may only have one link to an APK.
