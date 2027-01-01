/** Pinhole's landing page, and the page where people and updaters like Obtainium download the app. */
import { env } from "cloudflare:workers";

import ANDROID from "../../android.html?raw";
import PAGE from "../../app.html?raw";
import { newest } from "./newest.ts";

export default {
	async fetch(request: Request): Promise<Response> {
		const url = new URL(request.url);
		if (url.protocol === "http:" && !["127.0.0.1", "localhost"].includes(url.hostname)) {
			url.protocol = "https:";
			return Response.redirect(url.href, 301);
		}
		if (!["GET", "HEAD"].includes(request.method)) {
			return new Response("There are only pages here.\n", {
				status: 405,
				headers: { allow: "GET, HEAD" },
			});
		}
		const { pathname } = url;
		if (pathname === "/") {
			return env.ASSETS.fetch(request);
		}
		if (pathname === "/healthz") {
			return Response.json({ status: "ok", version: env.VERSION });
		}
		if (pathname === "/app") {
			url.pathname = "/app/";
			return Response.redirect(url.href, 308);
		}
		if (pathname === "/app/") {
			return download(url.host);
		}
		// The app asks for it, to offer an update.
		if (pathname === "/app/latest.json") {
			const offered = await newest();
			return offered
				? Response.json({ version: offered.app })
				: Response.json({ error: "the newest version is not known now" }, { status: 503 });
		}
		const [, version] = /^\/app\/files\/pinhole-([\d.]+)\.apk$/.exec(pathname) ?? [];
		if (version !== undefined) {
			const offered = await newest();
			if (offered?.app === version) {
				// A file here can only have 25 MB, so the app stays at GitHub.
				return Response.redirect(
					`${env.RELEASES}/download/v${offered.version}/pinhole-${version}.apk`,
					302,
				);
			}
		}
		return new Response("There is nothing here.\n", { status: 404 });
	},
} satisfies ExportedHandler<Env>;

async function download(host: string): Promise<Response> {
	const offered = await newest();
	const android = offered
		? ANDROID.trimEnd().replaceAll("{{version}}", offered.app).replaceAll("{{host}}", host)
		: `<p>The newest version is <a href="${env.RELEASES}/latest">on GitHub</a>.</p>`;
	return new Response(PAGE.replace("{{android}}", android), {
		status: offered ? 200 : 503,
		headers: { "content-type": "text/html; charset=utf-8" },
	});
}
