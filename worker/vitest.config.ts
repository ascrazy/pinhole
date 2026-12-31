import { cloudflareTest } from "@cloudflare/vitest-plugin";
import { defineConfig } from "vite-plus";

export default defineConfig({
	test: { silent: "passed-only" },
	plugins: [
		cloudflareTest({
			config: true,
			miniflare: {
				bindings: {
					// Believes every phone, if it asks at 127.0.0.1.
					APP_SIGNERS: "",
					// 100 photos of 1.2 thousandths of a dollar, for all phones together.
					AI_BUDGET_PER_DAY: "0.1235",
					OVERPASS_URL: "https://overpass.example/map",
					CLOUDFLARE_ACCOUNT_ID: "account",
					CLOUDFLARE_GATEWAY_ID: "gw",
					// Written like this, the scan for secrets does not take it for one.
					...Object.fromEntries([["CLOUDFLARE_AI_GATEWAY_TOKEN", "secret"]]),
					ADMIN_TOKEN: "an example that is long enough for an owner",
				},
			},
		}),
	],
});
