import { expect, it } from "vite-plus/test";

import PROTOCOL from "../../protocol/src/lib.rs?raw";
import { longestEdge } from "../src/jpeg.ts";
import {
	checked,
	MAX_OUTPUT_TOKENS,
	MAX_PHOTO_EDGE,
	MAX_PLACES,
	MAX_QUESTION_BYTES,
	MAX_WORDS,
} from "../src/question.ts";
import { GENERATION } from "../src/settings.ts";
// The app's own questions, which app/ai/tests/questions.rs writes.
import QUESTIONS from "./data/questions.json?raw";

type Json = null | boolean | number | string | Array<Json> | { [name: string]: Json };

const LINK = "https://example.org/a.jpg";
const JEV = "typesafe/jev-1.14.0";
const questions = JSON.parse(QUESTIONS) as Record<string, Json>;

const BOTH = [
	{
		name: "openai",
		model: "meta/muse-ember-1.1",
		photo: "messages.1.content.0.image_url.url",
		prefix: "data:image/jpeg;base64,",
		user: "messages.1",
		limit: "max_completion_tokens",
		effort: "reasoning_effort",
		schema: "response_format.json_schema.schema",
		objects: [
			"",
			"messages.0",
			"messages.1",
			"messages.1.content.0",
			"messages.1.content.0.image_url",
			"messages.1.content.1",
			"response_format",
			"response_format.json_schema",
		],
	},
	{
		name: "claude",
		model: "anthropic/claude-haiku-5.5",
		photo: "messages.0.content.0.source.data",
		prefix: "",
		user: "messages.0",
		limit: "max_tokens",
		effort: "output_config.effort",
		schema: "output_config.format.schema",
		objects: [
			"",
			"messages.0",
			"messages.0.content.0",
			"messages.0.content.0.source",
			"messages.0.content.1",
			"output_config",
			"output_config.format",
		],
	},
];
type Places = (typeof BOTH)[number];

function check(reads: string, use: "read" | "find", question: string): string {
	const sent = checked({ reads, finds: JEV }, use, new TextEncoder().encode(question));
	return new TextDecoder().decode(sent);
}

function isFine(reads: string, use: "read" | "find", question: string): boolean {
	try {
		check(reads, use, question);
		return true;
	} catch {
		return false;
	}
}

function question(name: string): Json {
	return structuredClone(questions[name] ?? null);
}

/** Changes the part at this path. */
function change(from: Json, path: string, to: (old: Json) => Json): Json {
	const [name = "", ...rest] = path.split(".");
	if (path === "") {
		return to(from);
	}
	const parts = from as Record<string, Json>;
	parts[name] = change(parts[name] ?? null, rest.join("."), to);
	return from;
}

function at(from: Json, path: string): Json {
	let found = from;
	change(from, path, (it) => (found = it));
	return found;
}

/** Whether it is accepted after a change. */
function works(places: Places, path: string, to: (old: Json) => Json): boolean {
	return isFine(places.model, "read", JSON.stringify(change(question(places.name), path, to)));
}

const put =
	(name: string, value: Json) =>
	(old: Json): Json => ({ ...(old as Record<string, Json>), [name]: value });

/** A JPEG without a picture, of which only the header matters. */
function jpeg(width: number, height: number, more: Array<number> = []): Uint8Array {
	const frame = [
		0xff,
		0xc0,
		0,
		11,
		8,
		height >> 8,
		height & 0xff,
		width >> 8,
		width & 0xff,
		1,
		1,
		0x11,
		0,
	];
	return Uint8Array.from([
		0xff,
		0xd8,
		0xff,
		0xe0,
		0,
		4,
		0,
		0,
		...frame,
		...more,
		0xff,
		0xda,
		0,
		2,
		1,
		2,
		3,
		0xff,
		0xd9,
	]);
}

it("knows the same numbers as the app", () => {
	const number = (name: string): number => {
		const [, value = ""] = new RegExp(`pub const ${name}: \\w+ = ([^;]+);`).exec(PROTOCOL) ?? [];
		return value.split("*").reduce((product, factor) => product * Number(factor), 1);
	};
	expect(number("GENERATION")).toBe(GENERATION);
	expect(number("MAX_OUTPUT_TOKENS")).toBe(MAX_OUTPUT_TOKENS);
	expect(number("MAX_QUESTION_BYTES")).toBe(MAX_QUESTION_BYTES);
	expect(number("MAX_PHOTO_EDGE")).toBe(MAX_PHOTO_EDGE);
});

it("passes the app's questions on as they came", () => {
	for (const places of BOTH) {
		// "medium" is what phones sent before PR #126.
		for (const effort of ["minimal", "medium"]) {
			const asked = JSON.stringify(change(question(places.name), places.effort, () => effort));
			expect(check(places.model, "read", asked)).toBe(asked);
			// Written differently, it is the same question.
			const spaced = JSON.stringify(JSON.parse(asked), null, 2).replace(
				'"properties"',
				String.raw`"\u0070roperties"`,
			);
			expect(check(places.model, "read", spaced)).toBe(asked);
		}
		// A later version can ask in other words, and for another answer. Its order stays.
		const schema = {
			properties: { z: { type: "string" }, é: { enum: ["b", "a"] }, a: {} },
			type: "object",
		};
		const asked = JSON.stringify(change(question(places.name), places.schema, () => schema));
		expect(check(places.model, "read", asked)).toBe(asked);
	}
	for (const name of ["nowhere", "two_places", "many_places"]) {
		const asked = JSON.stringify(question(name));
		expect(check("", "find", asked)).toBe(asked);
	}
});

it("passes only a photo of the app on", () => {
	for (const places of BOTH) {
		const text = (photo: string): boolean => works(places, places.photo, () => photo);
		const bytes = (photo: Uint8Array): boolean => text(places.prefix + photo.toBase64());
		expect(bytes(jpeg(3000, 20))).toBe(true);
		expect(bytes(jpeg(20, 3001))).toBe(false);
		// Two sizes, of which a model could take the other one.
		expect(bytes(jpeg(20, 20, [0xff, 0xc2, 0, 11, 8, 0xff, 0xff, 0xff, 0xff, 1, 1, 0x11, 0]))).toBe(
			false,
		);
		expect(bytes(new Uint8Array())).toBe(false);
		expect(bytes(Uint8Array.from([0xff, 0xd8, 0xff, 1]))).toBe(false);
		expect(bytes(jpeg(20, 20).subarray(0, 15))).toBe(false);
		expect(bytes(new TextEncoder().encode(LINK))).toBe(false);

		const base64 = jpeg(20, 20).toBase64();
		expect(text(places.prefix + base64)).toBe(true);
		for (const start of [
			"data:image/png;base64,",
			"DATA:image/jpeg;base64,",
			" data:image/jpeg;base64,",
			"https://example.org/",
		]) {
			expect(text(start + base64), start).toBe(false);
		}
		for (const end of ["\n", " ", "=", "\\", "A", LINK]) {
			expect(text(places.prefix + base64 + end), end).toBe(false);
		}
		for (const link of [
			LINK,
			"HTTPS://EXAMPLE.ORG/A.JPG",
			"//example.org/a.jpg",
			"file:///a",
			`${LINK}?/9j/`,
		]) {
			expect(text(link) || text(places.prefix + link), link).toBe(false);
		}
		// Such as "\u0068ttps://".
		for (const hidden of [
			String.raw`\u0068ttps://example.org/a.jpg`,
			`${places.prefix}${base64}\\u0041`,
		]) {
			const asked = JSON.stringify(change(question(places.name), places.photo, () => "PHOTO"));
			expect(isFine(places.model, "read", asked.replace("PHOTO", hidden))).toBe(false);
		}
	}
	const url = { type: "url", url: LINK };
	expect(works(BOTH[1], "messages.0.content.0.source", () => url)).toBe(false);
});

it("wants one photo with one text", () => {
	for (const places of BOTH) {
		const content = `${places.user}.content`;
		const [image = null, text = null] = at(question(places.name), content) as Array<Json>;
		const linked: Array<Json> = [
			{ type: "image_url", image_url: { url: LINK, detail: "high" } },
			{ type: "image", source: { type: "url", url: LINK } },
		];
		expect(works(places, content, () => [image, text])).toBe(true);
		for (const others of [
			[],
			[image],
			[text],
			[text, text],
			[image, image],
			[image, text, image],
			[image, text, text],
			...linked.map((link): Json => [image, text, link]),
			...linked.map((link): Json => [link, text]),
			"Read this photo.",
		]) {
			expect(works(places, content, () => others)).toBe(false);
		}
		const user = at(question(places.name), places.user);
		for (const role of ["system", "user", "assistant"]) {
			const add = (all: Json): Json => [...(all as Array<Json>), { role, content: "Go on." }];
			expect(works(places, "messages", add)).toBe(false);
		}
		expect(works(places, "messages", () => [])).toBe(false);
		expect(works(places, "messages", () => [user, user])).toBe(false);
		expect(works(places, `${places.user}.role`, () => "assistant")).toBe(false);
	}
});

it("refuses unknown fields, and never passes a double one on", () => {
	for (const places of BOTH) {
		for (const path of [...places.objects, places.schema]) {
			expect(works(places, path, put("extra", 1)), path).toBe(false);
			if (!path.endsWith("image_url")) {
				expect(works(places, path, put("url", LINK)), path).toBe(false);
			}
		}
		for (const name of [
			"tools",
			"n",
			"stream",
			"max_output_tokens",
			"cache_control",
			"__proto__",
		]) {
			const asked = JSON.stringify(question(places.name)).replace(
				"{",
				`{${JSON.stringify(name)}:2,`,
			);
			expect(isFine(places.model, "read", asked), name).toBe(false);
		}
		expect(works(places, places.schema, () => ({ $ref: LINK }))).toBe(false);
		// A model could take the first one of two, so only the one that was checked goes on.
		const twice = JSON.stringify(question(places.name)).replace("{", `{"${places.limit}":99999,`);
		expect(check(places.model, "read", twice)).not.toContain("99999");
	}
});

it("limits words and answers", () => {
	for (const places of BOTH) {
		expect(works(places, places.limit, () => 8000)).toBe(true);
		for (const limit of [8001, null, "8000", -1, 1.5]) {
			expect(works(places, places.limit, () => limit)).toBe(false);
		}
		expect(works(places, "model", () => "openai/gpt-6")).toBe(false);
		const text = `${places.user}.content.1.text`;
		expect(works(places, text, () => "a".repeat(20_000))).toBe(true);
		expect(works(places, text, () => "a".repeat(MAX_WORDS))).toBe(false);
	}
	// The two formats do not mix.
	const mixed = JSON.stringify(question("openai")).replace(
		"meta/muse-ember-1.1",
		"anthropic/claude-haiku-5.5",
	);
	expect(isFine("anthropic/claude-haiku-5.5", "read", mixed)).toBe(false);
});

it("allows only text about places", () => {
	const works = (path: string, name: string, value: Json): boolean =>
		isFine("", "find", JSON.stringify(change(question("two_places"), path, put(name, value))));
	const image = { type: "image_url", image_url: { url: LINK } };
	const place = "input.questions.place";
	for (const path of ["", "input", "input.questions", "input.state", "input.state.sign", place]) {
		for (const value of ["text", image, [image]]) {
			expect(works(path, "image", value), path).toBe(false);
		}
	}
	for (const [path, name] of [
		["input.state.places", "p001"],
		["input.state.sign", "name"],
		["input.questions.place.criteria", "p001"],
		[place, "instructions"],
	] as const) {
		expect(works(path, name, "text")).toBe(true);
		expect(works(path, name, image) || works(path, name, [LINK])).toBe(false);
	}
	expect(works("", "model", "meta/muse-ember-1.1") || works("", "input", {})).toBe(false);
	expect(works(place, "type", "text")).toBe(false);
	expect(works(place, "instructions", "a".repeat(MAX_PLACES))).toBe(false);
	// JavaScript would put these first.
	expect(works("input.state.places", "7", "text")).toBe(false);
});

it("reads the size of a photo", () => {
	expect(longestEdge(jpeg(300, 200))).toBe(300);
	expect(longestEdge(jpeg(200, 300))).toBe(300);
	expect(longestEdge(jpeg(0, 300))).toBeUndefined();
});
