import { bindings, defineConfig } from "cf/config";

import * as entrypoint from "./src/index.ts" with { type: "cf-worker" };

const {
	// deploy/build-worker.sh sets this.
	PINHOLE_VERSION = "development",
	// To try it out: the name of another Worker, which then has an address at workers.dev.
	PINHOLE_SITE_TRIAL: trial,
} = process.env;

export default defineConfig({
	worker: {
		// Routes lead pinhole.ascrazy.me here. They were added once by hand, and a deploy leaves them as they are: with
		// them in this file, each release would need a permission for the whole domain. See README.md.
		name: trial ?? "pinhole-site",
		compatibilityDate: "2026-12-17",
		entrypoint,
		workersDev: trial !== undefined,
		previewUrls: false,
		// Everything else that is a file costs no request. The landing page does, so that http can lead to https.
		assets: { runWorkerFirst: ["/"] },
		observability: {
			enabled: true,
			// Only what the Worker writes itself. The logs of requests would have addresses of people.
			logs: { enabled: true, invocationLogs: false },
			traces: { enabled: false },
		},
		env: {
			ASSETS: bindings.assets(),
			RELEASES: bindings.text("https://github.com/ascrazy/pinhole/releases"),
			VERSION: bindings.text(PINHOLE_VERSION),
		},
	},
});
