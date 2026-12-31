/**
 * The form that questions must have before we pay for them.
 *
 * Only what is in here is allowed, and everything else is refused at every level: a second photo, a link, another message
 * or tools. What goes on to the gateway is written anew from what was understood, so a model never sees anything that was
 * not checked, not even if it reads odd JSON differently.
 *
 * Phones stay installed for long, so the forms must also fit what earlier versions of the app send. New fields must be
 * here before a phone sends them.
 *
 * A Worker has little time to compute, and a photo is nearly all of a question. So the photo is cut out before the rest is
 * read as JSON, and put back afterwards.
 */
import { Buffer } from "node:buffer";

import type { Use } from "./budget.ts";
import { isClaude } from "./gateway.ts";
import { longestEdge } from "./jpeg.ts";

/** These three are in protocol/src/lib.rs, too. */
export const MAX_OUTPUT_TOKENS = 8000;
export const MAX_QUESTION_BYTES = 8 * 1024 * 1024;
export const MAX_PHOTO_EDGE = 3000;
/** The longest question about a place. 120 places and all kinds of businesses have about 40 KB. */
export const MAX_PLACES = 256 * 1024;
/** The longest question about a photo, without the photo. */
export const MAX_WORDS = 32 * 1024;

/** Why we don't want to pay for a question. */
export class Unfit extends Error {}

export function longest(use: Use): number {
	return use === "read" ? MAX_QUESTION_BYTES : MAX_PLACES;
}

type Check = (value: unknown) => void;

function unfit(): never {
	// Nothing of the question, because nobody should get to see it.
	throw new Unfit("not a question for this model");
}

function ensure(fits: boolean): asserts fits {
	if (!fits) {
		unfit();
	}
}

const text: Check = (value) => ensure(typeof value === "string");
const flag: Check = (value) => ensure(typeof value === "boolean");

function oneOf(...allowed: Array<string>): Check {
	return (value) => ensure(typeof value === "string" && allowed.includes(value));
}

function fieldsOf(value: unknown): Array<[string, unknown]> {
	ensure(typeof value === "object" && value !== null && !Array.isArray(value));
	return Object.entries(value);
}

/** An object with all of the first fields, maybe some of the second ones, and no others. */
function object(required: Record<string, Check>, optional: Record<string, Check> = {}): Check {
	const checks = new Map(Object.entries({ ...required, ...optional }));
	const names = Object.keys(required);
	return (value) => {
		const fields = fieldsOf(value);
		for (const [name, inside] of fields) {
			(checks.get(name) ?? unfit)(inside);
		}
		ensure(names.every((name) => fields.some(([other]) => other === name)));
	};
}

/** An object with any fields. Their order says something, and JavaScript would change that of numbers. */
function record(check: Check, names: Check = text): Check {
	return (value) => {
		for (const [name, inside] of fieldsOf(value)) {
			names(name);
			ensure(!/^\d+$/.test(name));
			check(inside);
		}
	};
}

function list(check: Check): Check {
	return (value) => {
		ensure(Array.isArray(value));
		for (const item of value) {
			check(item);
		}
	};
}

function tuple(...checks: Array<Check>): Check {
	return (value) => {
		ensure(Array.isArray(value) && value.length === checks.length);
		for (const [n, check] of checks.entries()) {
			check(value[n]);
		}
	};
}

const answerLength: Check = (value) => {
	ensure(typeof value === "number" && Number.isInteger(value) && value >= 0);
	if (value > MAX_OUTPUT_TOKENS) {
		throw new Unfit("the answer could be too long");
	}
};

/** The parts of JSON Schema that describe our answers. Links to other schemas are not among them. */
const schema: Check = (value) => schemaFields(value);
const schemaFields = object(
	{},
	{
		additionalProperties: flag,
		anyOf: list(schema),
		description: text,
		enum: list(text),
		items: schema,
		properties: record(schema),
		required: list(text),
		type: text,
	},
);

function offered(model: string): Check {
	return (value) => {
		text(value);
		if (value !== model) {
			throw new Unfit("this model is not offered");
		}
	};
}

// Before PR #126, phones sent "medium" to every model.
const effort = oneOf("minimal", "low", "medium", "high");

/** Exactly one photo, and one text after it. */
function fromUser(image: Check): Check {
	return object({
		content: tuple(image, object({ text, type: oneOf("text") })),
		role: oneOf("user"),
	});
}

function openAi(model: string, photo: Check): Check {
	const image = object({
		image_url: object({ detail: oneOf("high"), url: photo }),
		type: oneOf("image_url"),
	});
	return object({
		max_completion_tokens: answerLength,
		messages: tuple(object({ content: text, role: oneOf("system") }), fromUser(image)),
		model: offered(model),
		reasoning_effort: effort,
		response_format: object({
			json_schema: object({ name: text, schema, strict: flag }),
			type: oneOf("json_schema"),
		}),
	});
}

function claude(model: string, photo: Check): Check {
	const source = object({ data: photo, media_type: oneOf("image/jpeg"), type: oneOf("base64") });
	return object({
		max_tokens: answerLength,
		messages: tuple(fromUser(object({ source, type: oneOf("image") }))),
		model: offered(model),
		output_config: object({ effort, format: object({ schema, type: oneOf("json_schema") }) }),
		system: text,
	});
}

const choice = object({ criteria: record(text), instructions: text, type: oneOf("choice") });

function jev(model: string): Check {
	return object({
		input: object({
			// Without places, there only is the question about the kind of business.
			questions: object({ kind: choice }, { place: choice, relation: choice }),
			state: object({
				places: record(text),
				sign: record(text, oneOf("name", "category", "hours", "phone", "website")),
			}),
		}),
		model: offered(model),
	});
}

function parsed(question: Uint8Array): unknown {
	try {
		return JSON.parse(new TextDecoder("utf-8", { fatal: true, ignoreBOM: true }).decode(question));
	} catch {
		return unfit();
	}
}

/** Whether these are the letters of a photo that the app has made. */
function isPhoto(base64: string): boolean {
	let jpeg: Uint8Array;
	try {
		jpeg = Uint8Array.fromBase64(base64, { lastChunkHandling: "strict" });
	} catch {
		return false;
	}
	// Spaces and line breaks were skipped. The app sends none.
	if (Math.ceil(jpeg.length / 3) * 4 !== base64.length) {
		return false;
	}
	const edge = longestEdge(jpeg);
	return edge !== undefined && edge <= MAX_PHOTO_EDGE;
}

/** What to send to the gateway for a question of a phone. If we don't want to pay for it, throws {@link Unfit}. */
export function checked(
	models: { reads: string; finds: string },
	use: Use,
	question: Uint8Array<ArrayBuffer>,
): Uint8Array<ArrayBuffer> {
	if (question.length > longest(use)) {
		throw new Unfit("the question is too long");
	}
	if (use === "find") {
		const asked = parsed(question);
		jev(models.finds)(asked);
		return new TextEncoder().encode(JSON.stringify(asked));
	}
	const bytes = Buffer.from(question.buffer, question.byteOffset, question.byteLength);
	// How every JPEG starts. If a text before the photo has this in it, something else is cut out and does not fit below.
	const start = bytes.indexOf("/9j/");
	const end = start < 0 ? -1 : bytes.indexOf('"', start);
	if (end < 0) {
		throw new Unfit("the photo is not in the question");
	}
	if (question.length - (end - start) > MAX_WORDS) {
		throw new Unfit("the question has too many words");
	}
	// Nobody knows it before, so no text can have it as well.
	const mark = crypto.randomUUID();
	const words = parsed(
		Buffer.concat([bytes.subarray(0, start), Buffer.from(mark), bytes.subarray(end)]),
	);
	const reads = models.reads;
	if (isClaude(reads)) {
		claude(reads, oneOf(mark))(words);
	} else {
		openAi(reads, oneOf(`data:image/jpeg;base64,${mark}`))(words);
	}
	const photo = bytes.subarray(start, end);
	if (!isPhoto(photo.toString("latin1"))) {
		throw new Unfit("the photo is not one that the app makes");
	}
	const [before = "", after = ""] = JSON.stringify(words).split(mark);
	return Uint8Array.from(Buffer.concat([Buffer.from(before), photo, Buffer.from(after)]));
}
