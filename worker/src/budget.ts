/**
 * What AI requests cost, and how much of that each phone can cause. Amounts are in millionths of a dollar, so that they
 * are whole numbers. Prices are whole numbers too, because 0.07 and the like are not exact in JavaScript.
 */

/** What a request is for. */
export type Use = "read" | "find";

/** How long the question and the answer were, if the answer says so. */
export interface Tokens {
	input: number | undefined;
	output: number | undefined;
}

interface Price {
	input: number;
	output: number;
}

/** Percent of the price that we pay, because Cloudflare adds 5% to every purchase of credits. */
const WITH_FEE = 105;
/**
 * Dollars per billion tokens, which is the same as thousandths of a millionth of a dollar per token: for what the model
 * gets, and for what it answers. From developers.cloudflare.com/ai/models, 2026-12-29.
 */
const PRICES = new Map<string, Price>([
	["meta/muse-ember-1.1", { input: 70, output: 350 }],
	["anthropic/claude-haiku-5.5", { input: 100, output: 500 }],
	["typesafe/jev-1.14.0", { input: 42, output: 0 }],
]);
/**
 * Tokens of an ordinary request. For photos, this is the average of 48 real ones from December 2026, and for places it
 * comes from experiments/match.
 */
const PHOTO = { input: 5100, output: 1250 };
const PLACE = { input: 9000, output: 0 };

function priceOf(model: string): Price {
	const price = PRICES.get(model);
	if (!price) {
		throw new Error(
			`the price of ${model} is not known, so nobody's budget would work: add it to src/budget.ts`,
		);
	}
	return price;
}

/** Rounded up, so that no request is free. */
function cost(price: Price, tokens: { input: number; output: number }): number {
	const exact = (tokens.input * price.input + tokens.output * price.output) * WITH_FEE;
	return Math.ceil(exact / (1000 * 100));
}

/** Millionths of a dollar. */
export function fromDollars(dollars: number): number {
	if (!(dollars >= 0 && dollars <= 1_000_000)) {
		throw new Error(`${dollars} is no amount of dollars that someone can get`);
	}
	return Math.round(dollars * 1e6);
}

/** The prices of the models in use, and what every phone gets. */
export class Budget {
	readonly perDevice: number;
	/** For all phones together. */
	readonly perDay: number;
	readonly #prices: Record<Use, Price>;

	constructor(perDevice: number, perDay: number, visionModel: string, decisionModel: string) {
		this.perDevice = fromDollars(perDevice);
		this.perDay = fromDollars(perDay);
		this.#prices = { read: priceOf(visionModel), find: priceOf(decisionModel) };
	}

	/** What such a request costs on average. */
	estimate(use: Use): number {
		return cost(this.#prices[use], use === "read" ? PHOTO : PLACE);
	}

	/** Reading a photo also sets aside what finding its place will cost. */
	toReserve(use: Use): number {
		return use === "read" ? this.estimate("read") + this.estimate("find") : this.estimate("find");
	}

	/** How many photos an amount is enough for. */
	photos(amount: number): number {
		return Math.floor(Math.max(amount, 0) / this.toReserve("read"));
	}

	/** What an answered request cost. Without numbers of tokens, that is the estimate. */
	cost(use: Use, tokens: Tokens): number {
		const price = this.#prices[use];
		// The answer of a model that takes nothing for it may not say how long it is.
		const output = tokens.output ?? (price.output === 0 ? 0 : undefined);
		if (tokens.input === undefined || output === undefined) {
			return this.estimate(use);
		}
		return cost(price, { input: tokens.input, output });
	}
}
