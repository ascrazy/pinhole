import { cloudflareTest } from "@cloudflare/vitest-plugin";
import { defineConfig } from "vite-plus";

import { copyPages } from "./pages.ts";

copyPages();

export default defineConfig({
	test: { silent: "passed-only" },
	plugins: [
		cloudflareTest({
			config: true,
			// Vite passes the files on, but the tests don't use it for that.
			miniflare: { assets: { directory: "./public", binding: "ASSETS" } },
		}),
	],
});
