/** What phones do with this service, through its HTTP API, with a fake AI. */
import { env, exports } from "cloudflare:workers";
import { gzipSync } from "node:zlib";
import { reset, runInDurableObject } from "cloudflare:test";
import { afterEach, beforeEach, expect, it, vi } from "vite-plus/test";

import type { Ledger } from "../src/ledger.ts";
import { ledger } from "../src/objects.ts";
import { BUDGET } from "../src/settings.ts";
import QUESTIONS from "./data/questions.json?raw";

const questions = JSON.parse(QUESTIONS) as Record<string, unknown>;
const READ = JSON.stringify(questions["openai"]);
const FIND = JSON.stringify(questions["two_places"]);
const [MINE, OTHER, THIRD] = ["aa", "bb", "cc"].map(
	(end) => `0193f0c2-0000-7000-8000-0000000000${end}`,
) as [string, string, string];
/** (5000 × 0.07 + 1200 × 0.35) × 1.05 for a photo, and 9000 × 0.042 × 1.05 for its place. */
const PHOTO = 809;
const FOUND = 397;
const SAID = {
	choices: [{ finish_reason: "stop" }],
	usage: { prompt_tokens: 5000, completion_tokens: 1200 },
};

let ai: {
	status: number;
	answer: unknown;
	done: Promise<void>;
	asked: Array<string>;
	headers: Headers;
	question: string;
};
let mine: string;

beforeEach(async () => {
	ai = {
		status: 200,
		answer: SAID,
		done: Promise.resolve(),
		asked: [],
		headers: new Headers(),
		question: "",
	};
	vi.spyOn(globalThis, "fetch").mockImplementation(async (url, init) => {
		ai.asked.push(new URL(String(url)).pathname.replace("/client/v4/accounts/account/ai/", ""));
		ai.headers = new Headers(init?.headers);
		ai.question = await new Response(init?.body).text();
		const { status, answer } = ai;
		await ai.done;
		return Response.json(
			String(url).endsWith("/run") ? { result: { usage: { input_tokens: 9000 } } } : answer,
			{
				status,
				headers: { "retry-after": "7" },
			},
		);
	});
	mine = await activated("0123456789abcdef");
});

afterEach(async () => {
	vi.restoreAllMocks();
	await reset();
});

type Said = Record<string, unknown>;

async function call(
	method: string,
	path: string,
	more: RequestInit & { token?: string } = {},
): Promise<[number, Said]> {
	const response = await exports.default.fetch(`http://127.0.0.1${path}`, {
		method,
		...more,
		headers: {
			...(more.token && { authorization: `Bearer ${more.token}` }),
			...(more.headers as object),
		},
	});
	const text = await response.text();
	const isProblem = response.headers.get("content-type") === "application/problem+json";
	expect(isProblem, text).toBe(response.status >= 400);
	return [response.status, text === "" ? {} : (JSON.parse(text) as Said)];
}

const get = (path: string, token = mine): Promise<[number, Said]> =>
	call("GET", `/api/v1${path}`, { token });
const drop = (path: string, token = mine): Promise<[number, Said]> =>
	call("DELETE", `/api/v1${path}`, { token });
const post = (path: string, body: BodyInit, token = mine): Promise<[number, Said]> =>
	call("POST", `/api/v1${path}`, { token, body });
const ask = (id: string, token = mine, waiting = 0): Promise<[number, Said]> =>
	post(`/ai/${id}?kind=read&waiting=${waiting}`, READ, token);

async function activated(phone: string): Promise<string> {
	const [, { challenge }] = await call("GET", "/api/v1/device/challenge");
	const body = JSON.stringify({ challenge, android_id: phone, certificates: [] });
	const [status, { token }] = await call("POST", "/api/v1/device", { body });
	expect(status).toBe(200);
	return String(token);
}

function sql<T extends Record<string, SqlStorageValue>>(query: string): Promise<Array<T>> {
	return runInDurableObject(ledger(), (_: Ledger, state) =>
		state.storage.sql.exec<T>(query).toArray(),
	);
}

async function number(query: string): Promise<number> {
	const [row] = await sql<{ n: number }>(`SELECT (${query}) AS n`);
	return row?.n ?? Number.NaN;
}

async function spent(): Promise<number> {
	expect(await number("SELECT count(*) FROM ai_reservations")).toBe(0);
	const [phones, days] = [
		await number("SELECT coalesce(sum(spent), 0) FROM devices"),
		await number("SELECT coalesce(sum(spent), 0) FROM ai_days"),
	];
	expect(phones).toBe(days);
	return phones;
}

/** Leaves enough for so many photos. */
async function leave(photos: number): Promise<void> {
	await sql(`UPDATE devices SET spent = ${BUDGET.perDevice - photos * BUDGET.toReserve("read")}`);
	await sql(`INSERT INTO ai_days (day, spent) SELECT 0, sum(spent) FROM devices`);
}

it("asks and pays for a question once", async () => {
	expect(await get("/ai")).toEqual([
		200,
		{ models: { reads: "meta/muse-ember-1.1", finds: "typesafe/jev-1.14.0" }, photos_left: 10 },
	]);
	expect(await get(`/ai/${MINE}`)).toMatchObject([404, { code: "no_answer" }]);
	expect(await ask(MINE)).toEqual([200, SAID]);
	// The connection broke, or the app was stopped.
	expect(await ask(MINE)).toEqual([200, SAID]);
	expect(await get(`/ai/${MINE}`)).toEqual([200, SAID]);
	expect([ai.asked, await spent()]).toEqual([["v1/chat/completions"], PHOTO]);
	expect(ai.question).toBe(READ);
	expect(Object.fromEntries(ai.headers)).toMatchObject({
		authorization: "Bearer secret",
		"cf-aig-gateway-id": "gw",
		// Neither the question nor the answer belongs in the gateway's log.
		"cf-aig-collect-log-payload": "false",
	});

	// Nobody else gets it, also not by asking with the same ID.
	const hers = await activated("fedcba9876543210");
	expect((await get(`/ai/${MINE}`, hers))[0]).toBe(404);
	expect((await drop(`/ai/${MINE}`, hers))[0]).toBe(204);
	expect((await get(`/ai/${MINE}`))[0]).toBe(200);

	// It goes once the phone has the result.
	expect((await drop(`/ai/${MINE}`))[0]).toBe(204);
	expect(await number("SELECT count(*) FROM ai_questions")).toBe(0);
	expect((await post(`/ai/${OTHER}?kind=find`, FIND))[0]).toBe(200);
	expect(await spent()).toBe(PHOTO + FOUND);
});

it("is one question if a phone asks twice at the same moment", async () => {
	const { promise, resolve } = Promise.withResolvers<void>();
	ai.done = promise;
	const asking = Promise.all([ask(MINE), ask(MINE)]);
	await vi.waitFor(() => expect(ai.asked).toHaveLength(1));
	resolve();
	const both = await asking;
	expect(both).toEqual([
		[200, SAID],
		[200, SAID],
	]);
	expect([ai.asked.length, await spent()]).toEqual([1, PHOTO]);
});

it("lets a phone that lost its connection wait for the same answer", async () => {
	const { promise, resolve } = Promise.withResolvers<void>();
	ai.done = promise;
	const first = ask(MINE);
	await vi.waitFor(() => expect(ai.asked).toHaveLength(1));
	const again = get(`/ai/${MINE}`);
	resolve();
	expect(await again).toEqual([200, SAID]);
	await first;
	expect([ai.asked.length, await spent()]).toEqual([1, PHOTO]);
});

it("keeps no picture", async () => {
	const body = gzipSync(READ, { level: 1 });
	const asked = await call("POST", `/api/v1/ai/${MINE}?kind=read&waiting=0`, {
		token: mine,
		body,
		headers: { "content-encoding": "gzip" },
	});
	expect(asked).toEqual([200, SAID]);
	expect(ai.question).toBe(READ);
	const rows = JSON.stringify([
		await sql("SELECT * FROM ai_questions"),
		await sql("SELECT * FROM devices"),
	]);
	expect(rows).toContain("completion_tokens");
	expect(rows).not.toContain("/9j/");
});

it("refuses what it does not want to pay for", async () => {
	const linked = READ.replace(/data:image[^"]*/, "https://example.org/a.jpg");
	expect(await post(`/ai/${MINE}?kind=read`, linked)).toMatchObject([
		422,
		{ code: "invalid_question" },
	]);
	for (const [path, body, status] of [
		["/ai/no-uuid?kind=read", READ, 400],
		[`/ai/${MINE}`, READ, 400],
		[`/ai/${MINE}?kind=read&more=1`, READ, 400],
		[`/ai/${MINE}?kind=read&waiting=-1`, READ, 400],
		[`/ai/${MINE}?kind=find`, READ, 422],
		[`/ai/${MINE}?kind=read`, "a".repeat(8 * 1024 * 1024 + 1), 400],
	] as const) {
		expect((await post(path, body))[0], path).toBe(status);
	}
	for (const [encoding, body, status] of [
		["gzip", READ, 400],
		["gzip", gzipSync("a".repeat(9 * 1024 * 1024)), 400],
		["br", READ, 415],
	] as const) {
		const more = { token: mine, body, headers: { "content-encoding": encoding } };
		expect((await call("POST", `/api/v1/ai/${MINE}?kind=read`, more))[0]).toBe(status);
	}
	expect([ai.asked.length, await spent()]).toEqual([0, 0]);
});

it("passes refusals of the gateway on, which cost nothing", async () => {
	const answer = { error: { message: "Spending limit exceeded" } };
	for (const [status, code, expected] of [
		[429, "ai_limit", 424],
		[402, "ai_limit", 424],
		[401, "not_allowed", 424],
		[503, "unavailable", 424],
		[400, "rejected", 422],
	] as const) {
		ai = { ...ai, status, answer };
		const [got, problem] = await ask(MINE);
		expect([got, problem["code"]]).toEqual([expected, code]);
		expect(JSON.stringify(problem)).not.toContain("Spending");
	}
	expect(await spent()).toBe(0);
	// The model may have been done when the gateway gave up.
	ai.status = 504;
	await ask(MINE);
	expect(await spent()).toBe(BUDGET.estimate("read"));
});

it("lets photos wait while the budget is used up", async () => {
	await leave(1);
	const { promise, resolve } = Promise.withResolvers<void>();
	ai.done = promise;
	const first = ask(MINE);
	await vi.waitFor(() => expect(ai.asked).toHaveLength(1));
	expect(await ask(OTHER)).toMatchObject([409, { code: "budget_busy" }]);
	resolve();
	expect((await first)[0]).toBe(200);
	expect(await ask(OTHER)).toMatchObject([402, { code: "budget_used_up" }]);
	const [, { code }] = await get("/device");
	expect(await owner("POST", "/give", { code, dollars: 1 })).toMatchObject([
		200,
		{ photos_left: 812 },
	]);
	expect((await ask(OTHER))[0]).toBe(200);
});

it("keeps budget for the places of photos that were read before", async () => {
	await leave(1);
	expect(await get("/ai?waiting=1")).toMatchObject([200, { photos_left: 0 }]);
	expect(await ask(MINE, mine, 1)).toMatchObject([402, { code: "budget_used_up" }]);
	expect(ai.asked).toEqual([]);
});

it("charges for a question that was cut off, and asks again", async () => {
	const reserve = "INSERT INTO ai_reservations (device_id, question, amount, at) VALUES";
	await sql(
		`${reserve} (1, '${MINE}', 1000, ${Date.now()}), (1, '${OTHER}', 100, ${Date.now() - 61 * 60_000})`,
	);
	// It would be running, but nothing runs.
	expect(await get(`/ai/${MINE}`)).toMatchObject([404, { code: "no_answer" }]);
	expect((await ask(MINE))[0]).toBe(200);
	expect(await spent()).toBe(1100 + PHOTO);
});

it("has a limit for all phones together", async () => {
	const today = Math.floor(Date.now() / 86_400_000);
	const left = 2 * BUDGET.toReserve("read");
	await sql(`INSERT INTO ai_days (day, spent) VALUES (${today}, ${BUDGET.perDay - left})`);
	const hers = await activated("fedcba9876543210");
	expect((await ask(MINE))[0]).toBe(200);
	expect((await ask(MINE, hers))[0]).toBe(200);
	// Everyone waits, as if the gateway had no money. Nothing counts as failed.
	expect(await ask(THIRD)).toMatchObject([424, { code: "ai_limit" }]);
	expect(await ask(THIRD, hers)).toMatchObject([424, { code: "ai_limit" }]);
	// The next day.
	await sql("UPDATE ai_days SET day = day - 1");
	expect((await ask(THIRD))[0]).toBe(200);
});

it("deletes answers when it is turned off, and gives nothing back", async () => {
	await ask(MINE);
	const before = await get("/device");
	expect(before).toMatchObject([200, { photos_limit: 10, photos_left: 9 }]);
	expect(before[1]["code"]).toMatch(/^[0-9A-F]{4}-[0-9A-F]{4}$/);
	expect((await drop("/device"))[0]).toBe(204);
	expect(await number("SELECT count(*) FROM ai_questions")).toBe(0);
	expect(await ask(OTHER)).toMatchObject([401, { code: "activation_needed" }]);
	// The same phone again.
	mine = await activated("0123456789abcdef");
	expect(await get("/device")).toEqual(before);
	// Only the owner of the service can let it start again.
	const code = String(before[1]["code"]).toLowerCase();
	expect((await owner("POST", "/forget-phone", { code }))[0]).toBe(204);
	expect((await owner("POST", "/forget-phone", { code }))[0]).toBe(404);
	mine = await activated("0123456789abcdef");
	expect(await get("/device")).toMatchObject([200, { photos_left: 10 }]);
});

it("only believes a phone without proof on this computer", async () => {
	const [, { challenge }] = await call("GET", "/api/v1/device/challenge");
	const body = { challenge, android_id: "0123456789abcdef", certificates: [] };
	const response = await exports.default.fetch("https://pinhole.example/api/v1/device", {
		method: "POST",
		body: JSON.stringify(body),
	});
	expect([response.status, (await response.json<Said>())["code"]]).toEqual([
		503,
		"activation_not_set_up",
	]);
	for (const [change, status] of [
		[{ challenge: "AAAA" }, 409],
		[{ android_id: "" }, 400],
		[{ android_id: "a".repeat(65) }, 400],
		[{ certificates: [1] }, 400],
		[{ more: 1 }, 400],
	] as const) {
		expect((await post("/device", JSON.stringify({ ...body, ...change })))[0]).toBe(status);
	}
});

it("lets only active phones in", async () => {
	for (const path of ["/api/v1/device", "/api/v1/ai", `/api/v1/ai/${MINE}`]) {
		for (const authorization of ["", mine, "Bearer ", "Bearer x"]) {
			const [status, { code }] = await call("GET", path, { headers: { authorization } });
			expect([status, code]).toEqual([401, "activation_needed"]);
		}
	}
	expect(await call("GET", "/api/v1/servers")).toMatchObject([
		200,
		{ overpass_url: "https://overpass.example/map" },
	]);
	expect(await call("GET", "/healthz")).toEqual([200, { status: "ok", version: "development" }]);
	expect(await call("GET", "/nothing")).toMatchObject([404, { code: "not_found" }]);
	expect(await call("PUT", "/api/v1/ai")).toMatchObject([405, { code: "method_not_allowed" }]);
	const origin = { headers: { origin: "https://evil.example" } };
	expect(await call("GET", "/api/v1/servers", origin)).toMatchObject([
		403,
		{ code: "origin_not_allowed" },
	]);
});

it("tells apps to update that need what is gone", async () => {
	for (const path of ["session", "export", "changesets", `publish/${MINE}`]) {
		expect(await call("GET", `/api/v1/${path}`)).toMatchObject([426, { code: "app_too_old" }]);
	}
	for (const [headers, status] of [
		[{ "x-app-version": "0.1.49" }, 426],
		[{ "x-app-version": "0.1.99" }, 426],
		[{ "x-app-version": "?" }, 200],
		[{ "x-app-version": "0.1.9", "x-app-generation": "6" }, 200],
		[{ "x-app-generation": "5" }, 426],
	] as const) {
		expect((await call("GET", "/api/v1/servers", { headers }))[0], JSON.stringify(headers)).toBe(
			status,
		);
	}
});

it("leads to the encrypted address", async () => {
	const answer = await exports.default.fetch("http://pinhole.example/api/v1/servers?a=b", {
		redirect: "manual",
	});
	expect([answer.status, answer.headers.get("location")]).toEqual([
		301,
		"https://pinhole.example/api/v1/servers?a=b",
	]);
});

it("leads people to the landing page", async () => {
	const answer = await exports.default.fetch("https://pinhole.example/", { redirect: "manual" });
	expect([answer.status, answer.headers.get("location")]).toEqual([
		302,
		"https://pinhole.ascrazy.me/",
	]);
});

it("has no pages", async () => {
	for (const path of ["/app", "/app/", "/app/files/pinhole-0.2.155.apk"]) {
		expect((await exports.default.fetch(`https://pinhole.example${path}`)).status, path).toBe(404);
	}
});

function owner(method: string, path: string, body?: object): Promise<[number, Said]> {
	return call(method, `/admin${path}`, {
		token: env.ADMIN_TOKEN,
		...(body && { body: JSON.stringify(body) }),
	});
}

it("moves phones with what they have spent", async () => {
	await ask(MINE);
	const [, books] = await owner("GET", "/books");
	const phones = await owner("GET", "/phones");
	expect(phones).toMatchObject([200, [{ photos_left: 9, is_active: true }]]);
	expect((await owner("POST", "/books", books))[0]).toBe(409);
	await sql("DELETE FROM devices");
	await sql("DELETE FROM ai_days");
	expect((await owner("POST", "/books", books))[0]).toBe(204);
	expect(await owner("GET", "/phones")).toEqual(phones);
	// Its token goes on working.
	expect(await get("/device")).toMatchObject([200, { photos_left: 9 }]);
	expect(await spent()).toBe(PHOTO);
	for (const token of ["", "x", mine]) {
		expect((await call("GET", "/admin/books", { token }))[0]).toBe(404);
	}
});
