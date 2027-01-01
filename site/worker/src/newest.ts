/** Finds the newest app on GitHub, so that a release needs no new pages. */
import { env } from "cloudflare:workers";

/** The app keeps its version in releases that do not change it, so the two can differ. */
export type Newest = { version: string; app: string };

/** For how long an answer counts, in milliseconds. */
const FRESH = 60_000;
/** Only a name. Nothing is asked there. */
const KEPT = "https://newest.invalid/";
const ASKED = "x-asked";

/** Asks at most about once a minute. While GitHub does not answer, the last answer stays good for a week. */
export async function newest(): Promise<Newest | undefined> {
	const kept = await caches.default.match(KEPT);
	const last = kept && understood(await kept.json());
	if (last && Date.now() - Number(kept.headers.get(ASKED)) < FRESH) {
		return last;
	}
	try {
		// A plain file of the release. GitHub's API would only answer 60 times an hour, for everybody who shares an
		// address with this Worker.
		const response = await fetch(`${env.RELEASES}/latest/download/release.json`, {
			signal: AbortSignal.timeout(5000),
		});
		const found = response.ok ? understood(await response.json()) : undefined;
		if (!found) {
			throw new Error(`GitHub answers ${response.status}, without a version`);
		}
		await caches.default.put(
			KEPT,
			Response.json(found, {
				headers: { "cache-control": "max-age=604800", [ASKED]: String(Date.now()) },
			}),
		);
		return found;
	} catch (error) {
		console.error({ message: "cannot find the newest release", error: String(error) });
		return last;
	}
}

/** The versions become part of the page, so they can only be numbers. */
function understood(release: unknown): Newest | undefined {
	return typeof release === "object" &&
		release !== null &&
		"version" in release &&
		"app" in release &&
		isVersion(release.version) &&
		isVersion(release.app)
		? { version: release.version, app: release.app }
		: undefined;
}

function isVersion(value: unknown): value is string {
	return typeof value === "string" && /^\d+(\.\d+)+$/.test(value);
}
