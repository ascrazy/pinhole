/** Cloudflare AI Gateway, through which every AI request goes. */
import { env } from "cloudflare:workers";

import type { Tokens, Use } from "./budget.ts";
import { isHere } from "./settings.ts";

const TIMEOUT = 120_000;

/** Why there is no answer. */
export interface Failure {
	code: string;
	/** Whether another try can help. */
	again: boolean;
	/** After how many seconds, if the gateway says so. */
	wait?: number;
	/** For the log. Never contains a photo or an answer. */
	detail: string;
	/** Whether the request surely cost nothing, because it was refused. */
	isFree: boolean;
}

export type Answer = { ok: true; text: string; json: unknown } | { ok: false; failure: Failure };

/** Claude models take Anthropic's format, and all others OpenAI's. */
export function isClaude(model: string): boolean {
	return model.startsWith("anthropic/");
}

/** Where the gateway takes such a request. */
function path(use: Use, model: string): string {
	if (use === "find") {
		return "run";
	}
	return isClaude(model) ? "v1/messages" : "v1/chat/completions";
}

interface Gateway {
	url: string;
	name: string;
	token: string;
}

/** Undefined without the settings for it. Then there is nothing for phones to do. */
export function gateway(): Gateway | undefined {
	// Costs nothing. Real photos and the real token must not go to just any address.
	if (env.AI_STAND_IN !== "") {
		if (!isHere(env.AI_STAND_IN)) {
			throw new Error("AI_STAND_IN must be on this computer");
		}
		return { url: env.AI_STAND_IN, name: "example", token: "example" };
	}
	const { CLOUDFLARE_ACCOUNT_ID: account, CLOUDFLARE_GATEWAY_ID: name } = env;
	const token = env.CLOUDFLARE_AI_GATEWAY_TOKEN;
	if (!account || !name || !token) {
		return undefined;
	}
	return { url: `https://api.cloudflare.com/client/v4/accounts/${account}/ai`, name, token };
}

export async function ask(
	to: Gateway,
	use: Use,
	model: string,
	question: Uint8Array<ArrayBuffer>,
): Promise<Answer> {
	const unavailable = (detail: string): Answer => ({
		ok: false,
		// It may have arrived, and cost something.
		failure: { code: "unavailable", again: true, detail, isFree: false },
	});
	let response: Response;
	let text: string;
	try {
		response = await fetch(`${to.url}/${path(use, model)}`, {
			method: "POST",
			headers: {
				authorization: `Bearer ${to.token}`,
				"cf-aig-gateway-id": to.name,
				// Neither the question nor the answer belongs in the gateway's log.
				"cf-aig-collect-log-payload": "false",
				"cf-aig-skip-cache": "true",
				"content-type": "application/json",
			},
			body: question,
			// A redirect could carry a photo or a token elsewhere.
			redirect: "manual",
			signal: AbortSignal.timeout(TIMEOUT),
		});
		text = await response.text();
	} catch (error) {
		return unavailable(String(error));
	}
	if (!response.ok) {
		return { ok: false, failure: refused(response, text) };
	}
	try {
		return { ok: true, text, json: JSON.parse(text) };
	} catch {
		return unavailable("not JSON");
	}
}

function refused(response: Response, body: string): Failure {
	const { status } = response;
	const after = response.headers.get("retry-after") ?? "";
	const wait = /^\d{1,9}$/.test(after) ? { wait: Number(after) } : {};
	const failure = (code: string, again: boolean): Failure => ({
		code,
		again,
		...wait,
		detail: `${status}: ${body.slice(0, 300)}`,
		// After a timeout in between, the work may have been done.
		isFree: ![408, 504, 524].includes(status),
	});
	// The gateway's own refusals for a spend cap, a rate limit or missing credits. They end by themselves or once someone
	// pays, however long that takes. A spend cap answers 429 with "Spending limit exceeded", but Cloudflare's
	// documentation shows several forms, so every 429 counts.
	if (
		status === 402 ||
		status === 429 ||
		(status === 403 && body.slice(0, 300).toLowerCase().includes("insufficient balance"))
	) {
		return failure("ai_limit", true);
	}
	if (status === 401 || status === 403) {
		return failure("not_allowed", true);
	}
	if (status === 408 || status >= 500) {
		return failure("unavailable", true);
	}
	return failure("rejected", false);
}

function field(value: unknown, name: string): unknown {
	return typeof value === "object" && value !== null
		? Object.entries(value).find(([other]) => other === name)?.[1]
		: undefined;
}

export function tokens(use: Use, model: string, answer: unknown): Tokens {
	let inside = answer;
	if (use === "find") {
		// The answer comes wrapped once or twice.
		while (typeof field(inside, "result") === "object" && field(inside, "result") !== null) {
			inside = field(inside, "result");
		}
	}
	const usage = field(inside, "usage");
	const number = (name: string): number | undefined => {
		const value = field(usage, name);
		return typeof value === "number" && Number.isInteger(value) && value >= 0 ? value : undefined;
	};
	return use === "read" && !isClaude(model)
		? { input: number("prompt_tokens"), output: number("completion_tokens") }
		: { input: number("input_tokens"), output: number("output_tokens") };
}
