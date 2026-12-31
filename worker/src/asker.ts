/**
 * One question of a phone to the AI. It goes on when nobody waits for it any more, so an answer that is paid for is kept.
 * And there is only one for each ID, so asking twice at the same moment is one question, too.
 *
 * It stores nothing. The photo is only in its memory, until the AI has answered.
 */
import { DurableObject } from "cloudflare:workers";
import { gunzipSync } from "node:zlib";

import { BUDGET, MODELS } from "./settings.ts";
import type { Use } from "./budget.ts";
import { ask, gateway, tokens } from "./gateway.ts";
import type { Failure } from "./gateway.ts";
import { ledger } from "./objects.ts";
import { noAnswer, Problem } from "./problem.ts";
import { checked, longest, Unfit } from "./question.ts";

/** How long a request waits for a result. The phone gives up after 60 seconds. */
const PATIENCE = 40_000;
/** A question has to arrive within this time. */
const LONGEST = 280_000;

/** Which question it is, and who pays for it. */
export interface Asked {
	phone: number;
	id: string;
	use: Use;
	/** How many photos of this phone were read and still need their place, for which the budget is kept. */
	waiting: number;
}

/** The header in which the Worker says that. Only the Worker can reach this object. */
export const ASKED = "x-asked";

type Outcome = { answer: string } | { problem: Problem };

async function after<T>(ms: number, value: T): Promise<T> {
	await scheduler.wait(ms);
	return value;
}

export class Asker extends DurableObject {
	#flight: Promise<Outcome> | undefined;

	/** `POST` asks, and `GET` only waits for the answer. */
	override async fetch(request: Request): Promise<Response> {
		try {
			if (request.method === "POST") {
				// Written by the Worker itself.
				// oxlint-disable-next-line typescript/no-unsafe-type-assertion
				const asked = JSON.parse(request.headers.get(ASKED) ?? "") as Asked;
				const question = checked(MODELS, asked.use, await read(request, longest(asked.use)));
				this.#flight ??= this.#start(asked, question);
			}
			if (!this.#flight) {
				throw noAnswer();
			}
			const outcome = await Promise.race([this.#flight, after(PATIENCE, undefined)]);
			if (!outcome) {
				return new Response(null, { status: 202 });
			}
			if ("problem" in outcome) {
				throw outcome.problem;
			}
			return new Response(outcome.answer, { headers: { "content-type": "application/json" } });
		} catch (error) {
			if (error instanceof Unfit) {
				return new Problem(422, "invalid_question", error.message).response();
			}
			if (error instanceof Problem) {
				return error.response();
			}
			throw error;
		}
	}

	#start(asked: Asked, question: Uint8Array<ArrayBuffer>): Promise<Outcome> {
		const flight = answer(asked, question)
			.catch((error: unknown): Outcome => {
				console.error({ message: "cannot pass a question on", error: String(error) });
				return { problem: new Problem(500, "internal_error", "a question could not be passed on") };
			})
			.finally(() => {
				this.#flight = undefined;
			});
		this.ctx.waitUntil(flight);
		return flight;
	}
}

async function read(
	request: { headers: Headers; body: ReadableStream<Uint8Array> | null },
	limit: number,
): Promise<Uint8Array<ArrayBuffer>> {
	const tooLong = (): Problem => Problem.malformed("the question is too long");
	const encoding = request.headers.get("content-encoding") ?? "identity";
	if (encoding !== "gzip" && encoding !== "identity") {
		throw new Problem(415, "unsupported_encoding", "only gzip is understood");
	}
	const parts: Array<Uint8Array> = [];
	let length = 0;
	const arrive = async (): Promise<"arrived"> => {
		for await (const part of request.body ?? []) {
			length += part.length;
			if (length > limit) {
				throw tooLong();
			}
			parts.push(part);
		}
		return "arrived";
	};
	if ((await Promise.race([arrive(), after(LONGEST, "late")])) === "late") {
		throw new Problem(408, "upload_stalled", "the question did not arrive in time");
	}
	const arrived = Buffer.concat(parts, length);
	if (encoding === "identity") {
		return arrived;
	}
	try {
		return gunzipSync(arrived, { maxOutputLength: limit });
	} catch {
		throw Problem.malformed("the question is too long, or not compressed as it says");
	}
}

async function answer(asked: Asked, question: Uint8Array<ArrayBuffer>): Promise<Outcome> {
	const { phone, id, use, waiting } = asked;
	const to = gateway();
	if (!to) {
		return { problem: new Problem(503, "no_ai", "this server has no AI service") };
	}
	const begun = await ledger().begin(phone, id, use, waiting);
	switch (begun.kind) {
		case "known":
			return { answer: begun.answer };
		case "later":
			return {
				problem: new Problem(
					409,
					"budget_busy",
					"your other photos need the rest of your AI budget right now",
				),
			};
		case "usedUp":
			return { problem: new Problem(402, "budget_used_up", "your AI budget is used up") };
		case "notToday":
			console.warn({ message: "all phones together have spent what they may today" });
			// As when Cloudflare's cap is reached, so photos wait and nothing counts as failed.
			return {
				problem: new Problem(
					424,
					"ai_limit",
					"all phones together have used what there is for today",
				),
			};
		case "reserved":
	}
	const started = Date.now();
	const model = use === "read" ? MODELS.reads : MODELS.finds;
	const got = await ask(to, use, model, question);
	const used = got.ok ? tokens(use, model, got.json) : undefined;
	const failure = got.ok ? undefined : got.failure;
	// Refusals are free. If it is not known what became of a request, it may have been paid for.
	const cost = used ? BUDGET.cost(use, used) : failure?.isFree ? 0 : BUDGET.estimate(use);
	await ledger().settle(
		begun.id,
		cost,
		got.ok && used ? { text: got.text, tokens: used } : undefined,
	);
	// Nothing of the question or the answer in the log.
	console.log({
		message: "asked the AI",
		question: `${phone}/${id}`,
		use,
		ms: Date.now() - started,
		...used,
		cost,
		error: failure?.code,
		detail: failure?.detail,
	});
	return got.ok ? { answer: got.text } : { problem: refused(got.failure) };
}

/** The AI did not do what it should. The status says whether another try can help. */
function refused({ code, again, wait }: Failure): Problem {
	// Not 502, because a proxy can put a page of its own in the place of that. What the AI said is in our log.
	return new Problem(again ? 424 : 422, code, "a service behind the server refused", wait);
}
