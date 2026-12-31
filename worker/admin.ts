/** What the owner of the service can do. `node worker/admin.ts` says how. */
import { readFileSync, writeFileSync } from "node:fs";
import { DatabaseSync } from "node:sqlite";

import type { Books } from "./src/ledger.ts";

const USAGE = `Usage: PINHOLE_ADMIN_TOKEN=... node worker/admin.ts <address> <command>

phones                    list the phones that have used Pinhole AI, the newest first, and what is left of their budgets
give <code> <dollars>     give a phone more to spend, on top of what is left. The code is in the settings of the app,
                          such as 1A2B-3C4D
forget-phone <code>       delete everything about a phone. It can turn Pinhole AI on again, with a new budget
backup <file.json>        save the phones and what they have spent
restore <file>            take the phones over from such a file, or from a pinhole.db of the server on Fly.io. Only works
                          while there are none
dev-token                 print a token for a made-up phone. Only for development

Cloudflare also keeps the last 30 days of the database by itself.`;

function fail(why: string): never {
	console.error(why);
	process.exit(1);
}

const [address = "", command = "", ...values] = process.argv.slice(2);
const token = process.env["PINHOLE_ADMIN_TOKEN"];

async function call<T>(method: string, path: string, body?: object): Promise<T> {
	const response = await fetch(`${address.replace(/\/$/, "")}/admin${path}`, {
		method,
		headers: { authorization: `Bearer ${token ?? fail(USAGE)}` },
		...(body && { body: JSON.stringify(body) }),
	});
	const text = await response.text();
	if (!response.ok) {
		fail(`${response.status}: ${text}`);
	}
	// oxlint-disable-next-line typescript/no-unsafe-type-assertion -- src/admin.ts answers with it.
	return (text === "" ? undefined : JSON.parse(text)) as T;
}

function books(file: string): Books {
	const isDatabase = readFileSync(file).subarray(0, 15).toString("latin1") === "SQLite format 3";
	if (!isDatabase) {
		// oxlint-disable-next-line typescript/no-unsafe-type-assertion -- `backup` has written it.
		return JSON.parse(readFileSync(file, "utf8")) as Books;
	}
	const db = new DatabaseSync(file, { readOnly: true });
	const all = (query: string): unknown => db.prepare(query).all();
	// oxlint-disable-next-line typescript/no-unsafe-type-assertion -- The columns are these.
	return {
		devices: all(
			"SELECT android_hash, token_sha256, extra, spent, activated_at FROM devices ORDER BY id",
		),
		ai_days: all("SELECT day, spent FROM ai_days ORDER BY day"),
	} as Books;
}

const [first = "", second = ""] = values;
switch (`${command} ${values.length}`) {
	case "phones 0": {
		const phones = await call<Array<{ code: string; photos_left: number; is_active: boolean }>>(
			"GET",
			"/phones",
		);
		for (const { code, photos_left, is_active } of phones) {
			console.log(`${code} (about ${photos_left} photos left${is_active ? "" : ", turned off"})`);
		}
		break;
	}
	case "give 2": {
		const { photos_left } = await call<{ photos_left: number }>("POST", "/give", {
			code: first,
			dollars: Number(second),
		});
		console.log(`${first} can read about ${photos_left} more photos now.`);
		break;
	}
	case "forget-phone 1":
		await call("POST", "/forget-phone", { code: first });
		console.log(`Everything about ${first} is deleted.`);
		break;
	case "backup 1":
		writeFileSync(first, JSON.stringify(await call("GET", "/books")), { mode: 0o600, flag: "wx" });
		console.log(first);
		break;
	case "restore 1": {
		const from = books(first);
		await call("POST", "/books", from);
		console.log(`${from.devices.length} phones are here now.`);
		break;
	}
	case "dev-token 0":
		console.log((await call<{ token: string }>("POST", "/dev-token")).token);
		break;
	default:
		fail(USAGE);
}
