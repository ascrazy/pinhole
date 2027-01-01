import { expect, it } from "vitest";

import { Budget, fromDollars } from "../src/budget.ts";

const BUDGET = new Budget(0.0125, 1, "meta/muse-ember-1.1", "typesafe/jev-1.14.0");

it("gives a new phone about ten photos", () => {
	expect(BUDGET.photos(BUDGET.perDevice)).toBe(10);
	expect(BUDGET.photos(1_000_000)).toBe(811);
	expect(BUDGET.photos(-5)).toBe(0);
});

it("takes the cost from the tokens", () => {
	const read = (input?: number, output?: number): number => BUDGET.cost("read", { input, output });
	// (5000 × 0.07 + 1200 × 0.35) × 1.05
	expect(read(5000, 1200)).toBe(809);
	expect(read(5000)).toBe(BUDGET.estimate("read"));
	expect(read()).toBe(BUDGET.estimate("read"));
	expect(BUDGET.cost("find", { input: 9000, output: undefined })).toBe(397);
	expect(BUDGET.cost("find", { input: 1, output: 20 })).toBe(1);
});

it("is exact", () => {
	// (3745 × 0.07 + 51 × 0.35) × 1.05 is 294 exactly. With these fractions, JavaScript gets a little more.
	expect(BUDGET.cost("read", { input: 3745, output: 51 })).toBe(294);
	for (let input = 0; input < 20_000; input += 97) {
		for (let output = 0; output < 8000; output += 89) {
			const exact = (BigInt(input) * 70n + BigInt(output) * 350n) * 105n;
			const cost = BigInt(BUDGET.cost("read", { input, output }));
			expect(cost * 100_000n - exact >= 0n && cost * 100_000n - exact < 100_000n).toBe(true);
		}
	}
});

it("refuses what is no amount or has no price", () => {
	expect(() => new Budget(0.01, 1, "meta/unknown", "typesafe/jev-1.14.0")).toThrow("not known");
	expect(() => fromDollars(-1)).toThrow();
	expect(() => fromDollars(Number.NaN)).toThrow();
	expect(fromDollars(0.0125)).toBe(12_500);
});
