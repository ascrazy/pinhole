import { exports } from "cloudflare:workers";

import type { Asker } from "./asker.ts";
import type { Ledger } from "./ledger.ts";

/** The only one. The first request ever decides where in the world it is, so this says it. */
export function ledger(): DurableObjectStub<Ledger> {
	return exports.Ledger.getByName("ledger", { locationHint: "eeur" });
}

export function asker(phone: number, question: string): DurableObjectStub<Asker> {
	return exports.Asker.getByName(`${phone}/${question}`);
}
