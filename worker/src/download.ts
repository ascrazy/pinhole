/** The phone app's own page: the newest APK, for a browser or for an updater like Obtainium. */
import { env } from "cloudflare:workers";

import PAGE from "../../site/app.html?raw";

export function page(url: URL): Response {
	const { APP_VERSION: version, APP_URL: file } = env;
	const isPublished = /^[0-9.]+$/.test(version) && file !== "";
	// Only one link to a file, so that an updater cannot choose an old version.
	const content = isPublished
		? `<p>Version ${version}, for Android 10 or newer</p>
  <a class="button main" href="/app/files/pinhole-${version}.apk">Download APK</a>
  <a class="button" href="obtainium://add/https://${url.host}/app/">Add to Obtainium</a>
  <p class="hint"><a href="https://obtainium.imranr.dev">Obtainium</a> is an app that installs new versions for you.</p>`
		: "<p>No version has been published yet.</p>";
	return new Response(PAGE.replace("{{android}}", content), {
		headers: { "content-type": "text/html; charset=utf-8" },
	});
}

/** Where the app with this name is. Files of a Worker can only have 25 MB, so it is at GitHub. */
export function file(name: string): Response | undefined {
	return env.APP_URL !== "" && name === `pinhole-${env.APP_VERSION}.apk`
		? Response.redirect(env.APP_URL, 302)
		: undefined;
}
