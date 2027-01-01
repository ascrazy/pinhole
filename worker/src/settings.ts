import { env } from "cloudflare:workers";

import { Budget } from "./budget.ts";

/** Which generation the app has to be of. protocol/src/lib.rs says what each number means. */
export const GENERATION = 6;

/** What phones hear about the AI behind this service. */
export const MODELS = { reads: env.VISION_MODEL, finds: env.DECISION_MODEL };

export const BUDGET = new Budget(
	Number(env.AI_BUDGET_PER_DEVICE),
	Number(env.AI_BUDGET_PER_DAY),
	env.VISION_MODEL,
	env.DECISION_MODEL,
);

/** Who may have signed our app, in hexadecimal. */
export const SIGNERS = env.APP_SIGNERS.toLowerCase()
	.split(/\s+/)
	.filter((signer) => signer !== "");

/** Whether an address is this computer. On Cloudflare, no request has such an address. */
export function isHere(url: string): boolean {
	return new URL(url).hostname === "127.0.0.1";
}

/**
 * Whether everyone is believed, because an emulator has no secure hardware. A service that the internet can reach never
 * does that, and neither does one that knows our app.
 */
export function isForDevelopment(url: string): boolean {
	return SIGNERS.length === 0 && isHere(url);
}
