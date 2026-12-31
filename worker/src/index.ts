/** Pinhole AI on Cloudflare Workers: passes the questions of phones on, and charges their budgets. */
import { env } from "cloudflare:workers";

import { activate, hash, issue } from "./activation.ts";
import { admin } from "./admin.ts";
import { ASKED } from "./asker.ts";
import type { Asked } from "./asker.ts";
import { file, page } from "./download.ts";
import { gateway } from "./gateway.ts";
import { asker, ledger } from "./objects.ts";
import { noAnswer, Problem } from "./problem.ts";
import { GENERATION, MODELS } from "./settings.ts";

export { Asker } from "./asker.ts";
export { Ledger } from "./ledger.ts";

/** More photos than this never wait for their place. The number only keeps budget back. */
const MOST_WAITING = 1000;

export default {
	async fetch(request: Request): Promise<Response> {
		const started = Date.now();
		const url = new URL(request.url);
		let response: Response;
		try {
			response = await answer(request, url);
		} catch (error) {
			if (error instanceof Problem) {
				response = error.response();
			} else {
				console.error({ message: "internal error", error: String(error) });
				response = new Problem(
					500,
					"internal_error",
					"something went wrong; see the service log",
				).response();
			}
		}
		const { method } = request;
		console.log({
			message: "request",
			method,
			path: url.pathname,
			status: response.status,
			ms: Date.now() - started,
		});
		return response;
	},
} satisfies ExportedHandler<Env>;

async function answer(request: Request, url: URL): Promise<Response> {
	if (isTooOld(request.headers)) {
		throw tooOld();
	}
	if (request.headers.has("origin")) {
		throw new Problem(403, "origin_not_allowed", "web pages may not use the API");
	}
	const { pathname } = url;
	// The runtime leaves the content away for HEAD.
	const method = request.method === "HEAD" ? "GET" : request.method;
	const only = (...allowed: Array<string>): void => {
		if (!allowed.includes(method)) {
			throw new Problem(405, "method_not_allowed", "this endpoint does not support that method");
		}
	};
	if (pathname === "/healthz") {
		only("GET");
		await ledger().ping();
		return Response.json({ status: "ok", version: env.VERSION });
	}
	if (pathname === "/app") {
		// Without the slash, the links on the page would lead nowhere.
		return new Response(null, { status: 308, headers: { location: "/app/" } });
	}
	if (pathname === "/app/") {
		only("GET");
		return page(url);
	}
	if (pathname.startsWith("/app/files/")) {
		only("GET");
		return file(pathname.slice("/app/files/".length)) ?? notFound();
	}
	if (pathname.startsWith("/admin/")) {
		return admin(request, pathname.slice("/admin".length), bearer(request.headers));
	}
	if (!pathname.startsWith("/api/v1/")) {
		return notFound();
	}
	const path = pathname.slice("/api/v1".length);
	// What the server did until phones kept and published everything themselves. Apps up to 0.2.156 still ask here if they
	// have something from before that. They cannot go on without the answer, and the next one can.
	if (/^\/(session|export|changesets|publish\/[^/]+)$/.test(path)) {
		throw tooOld();
	}
	if (path === "/servers") {
		only("GET");
		return Response.json({ overpass_url: env.OVERPASS_URL, tiles_url: env.TILES_URL });
	}
	if (path === "/device/challenge") {
		only("GET");
		return Response.json({ challenge: await issue(await ledger().challengeKey(), Date.now()) });
	}
	if (path === "/device") {
		only("GET", "POST", "DELETE");
		if (method === "POST") {
			return activate(request);
		}
		const token = await tokenOf(request.headers);
		if (method === "DELETE") {
			active((await ledger().turnOff(token)) || undefined);
			return new Response(null, { status: 204 });
		}
		return Response.json(active(await ledger().device(token)));
	}
	if (path === "/ai") {
		only("GET");
		const token = await tokenOf(request.headers);
		const { waiting } = parameters(url, ["waiting"]);
		const photosLeft = active(await ledger().photosLeft(token, waiting));
		return Response.json({ models: gateway() ? MODELS : null, photos_left: photosLeft });
	}
	const [, question] = /^\/ai\/([^/]+)$/.exec(path) ?? [];
	if (question !== undefined) {
		only("GET", "POST", "DELETE");
		return about(request, method, url, question);
	}
	return notFound();
}

/** Asks the AI, or finds the answer. Asking again with the same ID is safe, and gives the same answer. */
async function about(
	request: Request,
	method: string,
	url: URL,
	question: string,
): Promise<Response> {
	const token = await tokenOf(request.headers);
	if (method === "POST") {
		const phone = active(await ledger().phone(token));
		const { use, waiting } = parameters(url, ["kind", "waiting"]);
		if (!use) {
			throw Problem.malformed("`kind` must be `read` or `find`");
		}
		const asked: Asked = { phone, id: valid(question), use, waiting };
		const headers = new Headers({ [ASKED]: JSON.stringify(asked) });
		const encoding = request.headers.get("content-encoding");
		if (encoding !== null) {
			headers.set("content-encoding", encoding);
		}
		return asker(phone, asked.id).fetch("https://asker/", {
			method: "POST",
			headers,
			body: request.body,
		});
	}
	const id = valid(question);
	if (method === "DELETE") {
		active((await ledger().forget(token, id)) || undefined);
		return new Response(null, { status: 204 });
	}
	const found = active(await ledger().find(token, id));
	switch (found.kind) {
		case "known":
			return new Response(found.answer, { headers: { "content-type": "application/json" } });
		case "running":
			return asker(found.device, id).fetch("https://asker/");
		case "nothing":
			throw noAnswer();
	}
}

function notFound(): never {
	throw new Problem(404, "not_found", "no such endpoint");
}

function tooOld(): Problem {
	return new Problem(426, "app_too_old", "this version of the app is too old; update it");
}

/** Whether an app says that it is of an older generation. Everything else says nothing. */
export function isTooOld(headers: Headers, oldest = GENERATION): boolean {
	const number = (name: string): number | undefined => {
		const last = headers.get(name)?.split(".").at(-1) ?? "";
		return /^\d{1,9}$/.test(last) ? Number(last) : undefined;
	};
	const version = number("x-app-version");
	// Before there were generations, apps only sent their version. From 0.1.50 on, they can sign in.
	const generation =
		number("x-app-generation") ?? (version === undefined ? undefined : Number(version >= 50));
	return generation !== undefined && generation < oldest;
}

function bearer(headers: Headers): string | undefined {
	return /^Bearer (.+)$/.exec(headers.get("authorization") ?? "")?.[1];
}

/** What to look for in the ledger. */
function tokenOf(headers: Headers): Promise<string> {
	return hash(active(bearer(headers)));
}

/** Lets only phones through that use Pinhole AI. */
function active<T>(found: T | undefined): T {
	if (found === undefined) {
		throw new Problem(401, "activation_needed", "turn Pinhole AI on first");
	}
	return found;
}

function parameters(
	url: URL,
	allowed: Array<string>,
): { use: "read" | "find" | undefined; waiting: number } {
	const names = [...url.searchParams.keys()];
	if (names.some((name) => !allowed.includes(name)) || new Set(names).size !== names.length) {
		throw Problem.malformed("unknown parameters");
	}
	const kind = url.searchParams.get("kind");
	const waiting = url.searchParams.get("waiting") ?? "0";
	if (!/^\d{1,9}$/.test(waiting)) {
		throw Problem.malformed("`waiting` must be a number");
	}
	return {
		use: kind === "read" || kind === "find" ? kind : undefined,
		waiting: Math.min(Number(waiting), MOST_WAITING),
	};
}

function valid(id: string): string {
	if (!/^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$/i.test(id)) {
		throw Problem.malformed("the ID of a question must be a UUID");
	}
	return id.toLowerCase();
}
