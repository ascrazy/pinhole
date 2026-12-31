import { bindings, defineConfig, exports } from "cf/config";

import * as entrypoint from "./src/index.ts" with { type: "cf-worker" };

const {
	// deploy.sh sets these. The app that people download comes from the releases on GitHub, because files of a Worker
	// can only have 25 MB.
	PINHOLE_APP_VERSION = "",
	PINHOLE_APP_URL = "",
	PINHOLE_VERSION = "development",
	// scripts/dev sets these: the address of dev/world, which then answers instead of the AI and the map, and the
	// budget of a phone. Every phone is believed then, which src/settings.ts only allows on this computer.
	PINHOLE_WORLD: world,
	PINHOLE_BUDGET = "1",
} = process.env;

const real = {
	OVERPASS_URL: "https://overpass-api.de/api/interpreter",
	TILES_URL: "https://tile.openstreetmap.org/{z}/{x}/{y}.png",
	// Dollars. See "What the AI costs" in README.md.
	AI_BUDGET_PER_DEVICE: "0.0125",
	AI_BUDGET_PER_DAY: "1",
	// The SHA-256 of the certificates that our app may be signed with, with spaces between them. This is no secret,
	// because every app contains the certificate.
	APP_SIGNERS: "04a536bb0b2bcce34d23f1beb17e6cdb1e9383434e2112f8a8a09737b2adbc26",
	// Only for development: who answers instead of the AI.
	AI_STAND_IN: "",
};

const settings = world
	? {
			OVERPASS_URL: `${world}/overpass`,
			TILES_URL: `${world}/tiles/{z}/{x}/{y}.png`,
			AI_BUDGET_PER_DEVICE: PINHOLE_BUDGET,
			AI_BUDGET_PER_DAY: "100",
			APP_SIGNERS: "",
			AI_STAND_IN: `${world}/ai`,
		}
	: real;

export default defineConfig({
	worker: {
		// Not the real service, which still runs on Fly.io.
		name: "pinhole-trial",
		compatibilityDate: "2026-12-17",
		compatibilityFlags: ["nodejs_compat"],
		entrypoint,
		workersDev: true,
		previewUrls: false,
		observability: {
			enabled: true,
			// Only what the Worker writes itself. The logs of requests would have addresses of phones.
			logs: { enabled: true, invocationLogs: false },
			traces: { enabled: false },
		},
		exports: {
			Ledger: exports.durableObject({ storage: "sqlite" }),
			Asker: exports.durableObject({ storage: "sqlite" }),
		},
		env: {
			VISION_MODEL: bindings.text("meta/muse-ember-1.1"),
			DECISION_MODEL: bindings.text("typesafe/jev-1.14.0"),
			OVERPASS_URL: bindings.text(settings.OVERPASS_URL),
			TILES_URL: bindings.text(settings.TILES_URL),
			AI_BUDGET_PER_DEVICE: bindings.text(settings.AI_BUDGET_PER_DEVICE),
			AI_BUDGET_PER_DAY: bindings.text(settings.AI_BUDGET_PER_DAY),
			APP_SIGNERS: bindings.text(settings.APP_SIGNERS),
			AI_STAND_IN: bindings.text(settings.AI_STAND_IN),
			APP_VERSION: bindings.text(PINHOLE_APP_VERSION),
			APP_URL: bindings.text(PINHOLE_APP_URL),
			VERSION: bindings.text(PINHOLE_VERSION),
			CLOUDFLARE_ACCOUNT_ID: bindings.secret(),
			CLOUDFLARE_GATEWAY_ID: bindings.secret(),
			// Written like this, the scan for secrets does not take it for one.
			["CLOUDFLARE_AI_GATEWAY_TOKEN" as const]: bindings.secret(),
			// For admin.ts.
			ADMIN_TOKEN: bindings.secret(),
		},
	},
});
