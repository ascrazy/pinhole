import workersLint from "@cloudflare/oxlint-config/vite-plus";
import { cloudflare } from "@cloudflare/vite-plugin";
import { defineConfig } from "vite-plus";

import { copySite } from "./site.ts";

copySite();

export default defineConfig({
	plugins: [cloudflare()],
	// For the page of the app.
	server: { fs: { allow: [".."] } },
	fmt: { useTabs: true },
	lint: {
		extends: [workersLint],
		env: workersLint.env,
		ignorePatterns: workersLint.ignorePatterns,
		options: { typeAware: true, typeCheck: true },
		rules: {
			// JSON from outside is `unknown` until question.ts and activation.ts have looked at every part of it.
			"quality/no-unknown-returns": "off",
			"quality/no-unsafe-dictionary-type": "off",
			"@nkzw/no-instanceof": "off",
			"unicorn/consistent-function-scoping": "off",
		},
		overrides: [
			{
				// `import * as entrypoint` lets defineConfig infer the Worker's types.
				files: ["cloudflare.config.ts"],
				rules: { "import/no-namespace": "off" },
			},
			{
				// Runs in a terminal.
				files: ["admin.ts"],
				rules: { "no-console": "off" },
			},
			{
				// Tests change examples whose form they know.
				files: ["test/**"],
				rules: { "typescript/no-unsafe-type-assertion": "off" },
			},
			{
				// Workers Logs captures console output from the Worker.
				files: ["src/**"],
				rules: { "no-console": ["error", { allow: ["log", "warn", "error"] }] },
			},
		],
	},
});
