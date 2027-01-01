import { env, exports } from "cloudflare:workers";
import { afterEach, beforeEach, expect, it, vi } from "vite-plus/test";

const HERE = "https://pinhole.example";
let github: () => Response;
let asked: Array<string>;

beforeEach(() => {
	asked = [];
	github = () => Response.json({ version: "0.2.170", app: "0.2.168", commit: "abc" });
	vi.spyOn(globalThis, "fetch").mockImplementation(async (url) => {
		asked.push(String(url));
		return github();
	});
});

afterEach(async () => {
	vi.restoreAllMocks();
	vi.useRealTimers();
	await caches.default.delete("https://newest.invalid/");
});

function get(path: string, init?: RequestInit): Promise<Response> {
	return exports.default.fetch(new Request(HERE + path, { redirect: "manual", ...init }));
}

it("offers the newest app, with one link that leads to its release", async () => {
	const page = await get("/app/");
	expect(page.status).toBe(200);
	expect(page.headers.get("content-type")).toBe("text/html; charset=utf-8");
	const html = await page.text();
	expect(html).toContain("<p>Version 0.2.168, for Android 10 or newer</p>");
	expect(html).toContain('href="obtainium://add/https://pinhole.example/app/"');
	expect(html).not.toContain("{{");
	// An updater must not be able to choose an old version.
	const links = [...html.matchAll(/href="([^"]*\.apk)"/g)].map(([, link]) => link);
	expect(links).toEqual(["/app/files/pinhole-0.2.168.apk"]);

	const file = await get("/app/files/pinhole-0.2.168.apk");
	expect(file.status).toBe(302);
	expect(file.headers.get("location")).toBe(
		"https://github.com/ascrazy/pinhole/releases/download/v0.2.170/pinhole-0.2.168.apk",
	);
	expect((await get("/app/files/pinhole-0.2.167.apk")).status).toBe(404);
	expect(asked).toEqual([
		"https://github.com/ascrazy/pinhole/releases/latest/download/release.json",
	]);
});

it("tells the app which version is the newest", async () => {
	const latest = await get("/app/latest.json");
	expect(await latest.json()).toEqual({ version: "0.2.168" });
	await caches.default.delete("https://newest.invalid/");
	github = () => new Response("no", { status: 502 });
	expect((await get("/app/latest.json")).status).toBe(503);
});

it("finds a new release by itself after a minute, and keeps the last one while GitHub is down", async () => {
	const now = Date.now();
	vi.useFakeTimers({ now, toFake: ["Date"] });
	await get("/app/");
	github = () => Response.json({ version: "0.2.171", app: "0.2.171" });
	vi.setSystemTime(now + 59_000);
	expect(await (await get("/app/")).text()).toContain("Version 0.2.168,");
	vi.setSystemTime(now + 61_000);
	expect(await (await get("/app/")).text()).toContain("Version 0.2.171,");
	github = () => new Response("no", { status: 502 });
	vi.setSystemTime(now + 200_000);
	expect(await (await get("/app/")).text()).toContain("Version 0.2.171,");
});

it.each([
	["an error", () => new Response("no", { status: 502 })],
	["no version of the app", () => Response.json({ version: "0.2.170" })],
	["something that is no version", () => Response.json({ version: "0.2.170", app: "<b>" })],
])("leads to GitHub if it only gets %s", async (_, answer) => {
	github = answer;
	const page = await get("/app/");
	expect(page.status).toBe(503);
	expect(await page.text()).toContain("https://github.com/ascrazy/pinhole/releases/latest");
});

it("has every file that the pages need", async () => {
	const pages = (await (await get("/")).text()) + (await (await get("/app/")).text());
	const found = pages.matchAll(
		/(?:(?:href|src)="|url\()(\/(?:site|app)\/[^")]+\.(?:svg|webp|woff2))/g,
	);
	const needed = new Set([...found].map(([, path]) => path ?? ""));
	expect(needed.size).toBeGreaterThan(5);
	for (const path of needed) {
		expect((await env.ASSETS.fetch(HERE + path)).status, path).toBe(200);
	}
});

it("leads to the right address", async () => {
	const plain = await exports.default.fetch(
		new Request("http://pinhole.example/app/?a=b", { redirect: "manual" }),
	);
	expect([plain.status, plain.headers.get("location")]).toEqual([301, `${HERE}/app/?a=b`]);
	const slash = await get("/app");
	expect([slash.status, slash.headers.get("location")]).toEqual([308, `${HERE}/app/`]);
	expect((await get("/nothing")).status).toBe(404);
	expect((await get("/app/", { method: "POST" })).status).toBe(405);
	expect(await (await get("/healthz")).json()).toEqual({ status: "ok", version: "development" });
});
