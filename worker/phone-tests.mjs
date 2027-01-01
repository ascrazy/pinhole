// One isolated Worker per phone integration test. Only this entry point can inspect the ledger.
import { once } from "node:events";
import { build } from "esbuild";
import { Miniflare, Log, LogLevel } from "miniflare";

const [, , world, budget] = process.argv;
const bundle = await build({
	stdin: {
		resolveDir: import.meta.dirname,
		contents: `
			import worker, { Ledger as Base, Asker } from "./src/index.ts";
			import { ledger } from "./src/objects.ts";
			export { Asker };
			export class Ledger extends Base {
				pending() {
					return this.ctx.storage.sql.exec("SELECT count(*) AS n FROM ai_questions").one().n;
				}
			}
			export default {
				async fetch(request) {
					const path = new URL(request.url).pathname;
					if (path === "/pending") return Response.json(await ledger().pending());
					return worker.fetch(request);
				}
			};
		`,
	},
	bundle: true,
	write: false,
	format: "esm",
	external: ["cloudflare:*", "node:*"],
});
const text = (value) => ({ type: "text", value });
const mf = new Miniflare({
	host: "127.0.0.1",
	port: 0,
	// Would ask Cloudflare where this computer is.
	cf: false,
	log: new Log(LogLevel.ERROR),
	workers: [
		{
			config: {
				name: "pinhole-ai",
				compatibilityDate: "2026-12-17",
				compatibilityFlags: ["nodejs_compat"],
				manifest: {
					mainModule: "index.js",
					modulesRoot: import.meta.dirname,
					modules: { "index.js": { type: "esm", contents: bundle.outputFiles[0].text } },
				},
				exports: {
					Ledger: { type: "durable-object", storage: "sqlite" },
					Asker: { type: "durable-object", storage: "sqlite" },
				},
				env: {
					ADMIN_TOKEN: text("only for the phone integration tests"),
					AI_STAND_IN: text(world),
					OVERPASS_URL: text(`${world}/map`),
					TILES_URL: text(`${world}/tiles/{z}/{x}/{y}`),
					APP_SIGNERS: text(""),
					AI_BUDGET_PER_DEVICE: text(budget),
					AI_BUDGET_PER_DAY: text("1000"),
					VISION_MODEL: text("meta/muse-ember-1.1"),
					DECISION_MODEL: text("typesafe/jev-1.14.0"),
				},
			},
		},
	],
});
process.stdout.write(`${(await mf.ready).origin}\n`);
// The test reads only the address. Logs of the Worker go where a failed test shows them.
process.stdout.write = process.stderr.write.bind(process.stderr);
process.stdin.resume();
await once(process.stdin, "end");
await mf.dispose();
