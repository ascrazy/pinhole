/**
 * Everything that this service remembers: which phones use Pinhole AI, what they have spent, and answers that they have
 * not fetched yet. There is only one, so two requests can never use the same money. Nothing here says who uses a phone,
 * and tokens are only stored as hashes. Amounts are in millionths of a dollar.
 *
 * An estimate is set aside before each request, and corrected to the real cost afterwards. All of it is kept for the
 * phone that caused it, also after Pinhole AI was turned off there. So that gives nothing back.
 */
import { DurableObject } from "cloudflare:workers";

import type { Tokens, Use } from "./budget.ts";
import { BUDGET } from "./settings.ts";

const MINUTE = 60_000;
const DAY = 24 * 60 * MINUTE;
/** How old a request is that surely ended without telling us. None takes that long. */
const LOST = 60 * MINUTE;
/** How long an answer is kept that no phone deletes. */
const KEPT = 14 * DAY;

/** The same tables as in server/migrations, so that their rows can move here. */
const SCHEMA = `
CREATE TABLE IF NOT EXISTS devices (
  id            INTEGER PRIMARY KEY,
  -- SHA-256 of the number that Android has for this phone and our app. It stays after Pinhole AI was turned
  -- off, so that the free photos do not start again.
  android_hash  TEXT NOT NULL UNIQUE CHECK (length(android_hash) = 64),
  -- NULL: turned off.
  token_sha256  TEXT UNIQUE,
  extra         INTEGER NOT NULL DEFAULT 0 CHECK (extra >= 0),   -- on top of what the settings give every phone
  spent         INTEGER NOT NULL DEFAULT 0 CHECK (spent >= 0),
  activated_at  INTEGER NOT NULL
) STRICT;
-- What all phones together have spent on a day, which has a limit. Days are counted from 1970, in UTC.
CREATE TABLE IF NOT EXISTS ai_days (
  day    INTEGER PRIMARY KEY,
  spent  INTEGER NOT NULL DEFAULT 0 CHECK (spent >= 0)
) STRICT;
-- One row for each request that runs right now, with what it is expected to cost.
CREATE TABLE IF NOT EXISTS ai_reservations (
  id         INTEGER PRIMARY KEY AUTOINCREMENT,
  device_id  INTEGER NOT NULL REFERENCES devices(id) ON DELETE CASCADE,
  question   TEXT NOT NULL,
  amount     INTEGER NOT NULL CHECK (amount > 0),
  at         INTEGER NOT NULL,
  UNIQUE (device_id, question)
) STRICT;
-- Answers of the AI that were paid for, by an ID that the phone made for the question. If it loses its
-- connection or is stopped, it asks for the same ID again. It deletes the answer once it has the result.
CREATE TABLE IF NOT EXISTS ai_questions (
  device_id      INTEGER NOT NULL REFERENCES devices(id) ON DELETE CASCADE,
  id             TEXT NOT NULL CHECK (length(id) = 36),
  answer_json    TEXT NOT NULL,
  input_tokens   INTEGER,
  output_tokens  INTEGER,
  asked_at       INTEGER NOT NULL,
  PRIMARY KEY (device_id, id)
) STRICT, WITHOUT ROWID;
CREATE INDEX IF NOT EXISTS ai_questions_asked ON ai_questions(asked_at);
`;

export interface Device {
	/** Short enough to read out. The app shows it, and whoever runs the service finds the phone with it. */
	code: string;
	/** About how many photos its budget is enough for in all, and how many more. */
	photos_limit: number;
	photos_left: number;
}

/** What came of asking for a request. */
export type Begun =
	/** It was asked before. */
	| { kind: "known"; answer: string }
	/** It can start. Once it is over, pass this number to {@link Ledger.settle}. */
	| { kind: "reserved"; id: number }
	/** Not now, but perhaps once the other requests of the same phone are over. */
	| { kind: "later" }
	| { kind: "usedUp" }
	/** All phones together have spent what they may today. */
	| { kind: "notToday" };

export type Found =
	| { kind: "known"; answer: string }
	| { kind: "running"; device: number }
	| { kind: "nothing" };

/** Rows that move from one service to another. */
export interface Books {
	devices: Array<{
		android_hash: string;
		token_sha256: string | null;
		extra: number;
		spent: number;
		activated_at: number;
	}>;
	ai_days: Array<{ day: number; spent: number }>;
}

type Row = Record<string, SqlStorageValue>;

/** Such as `1A2B-3C4D`. */
function codeOf(androidHash: string): string {
	return `${androidHash.slice(0, 4)}-${androidHash.slice(4, 8)}`.toUpperCase();
}

export class Ledger extends DurableObject {
	readonly #sql = this.ctx.storage.sql;

	constructor(ctx: DurableObjectState, env: Env) {
		super(ctx, env);
		this.#sql.exec(SCHEMA);
	}

	#rows<T extends Row>(query: string, ...values: Array<SqlStorageValue>): Array<T> {
		return this.#sql.exec<T>(query, ...values).toArray();
	}

	#number(query: string, ...values: Array<SqlStorageValue>): number {
		return this.#sql.exec<{ n: number }>(query, ...values).one().n;
	}

	/** Changes all or nothing. */
	#together<T>(change: () => T): T {
		return this.ctx.storage.transactionSync(change);
	}

	/** Fails if the database does not answer. */
	ping(): void {
		this.#number("SELECT count(*) AS n FROM ai_days");
	}

	/** Signs our challenges. It stays the same when Cloudflare starts this somewhere else. */
	challengeKey(): Uint8Array<ArrayBuffer> {
		const known = this.ctx.storage.kv.get<Uint8Array<ArrayBuffer>>("challenge-key");
		const key = known ?? crypto.getRandomValues(new Uint8Array(32));
		if (!known) {
			this.ctx.storage.kv.put("challenge-key", key);
		}
		return key;
	}

	/**
	 * Turns Pinhole AI on. A phone that was here before goes on with what is left of its budget. A token from before ends.
	 */
	activate(androidHash: string, tokenHash: string): void {
		this.#sql.exec(
			`INSERT INTO devices (android_hash, token_sha256, activated_at) VALUES (?1, ?2, ?3)
			 ON CONFLICT (android_hash) DO UPDATE
			 SET token_sha256 = excluded.token_sha256, activated_at = excluded.activated_at`,
			androidHash,
			tokenHash,
			Date.now(),
		);
	}

	/** The number of the phone with this token, if Pinhole AI is on there. */
	phone(tokenHash: string): number | undefined {
		return this.#rows<{ id: number }>("SELECT id FROM devices WHERE token_sha256 = ?", tokenHash)[0]
			?.id;
	}

	device(tokenHash: string): Device | undefined {
		const id = this.phone(tokenHash);
		if (id === undefined) {
			return undefined;
		}
		const [row] = this.#rows<{ android_hash: string }>(
			"SELECT android_hash FROM devices WHERE id = ?",
			id,
		);
		const { total } = this.#balance(id);
		return {
			code: codeOf(row?.android_hash ?? ""),
			photos_limit: BUDGET.photos(total),
			photos_left: this.#photosLeft(id, 0),
		};
	}

	/** About how many more photos can be read, if so many were read before and still need their place. */
	photosLeft(tokenHash: string, waiting: number): number | undefined {
		const id = this.phone(tokenHash);
		return id === undefined ? undefined : this.#photosLeft(id, waiting);
	}

	#photosLeft(id: number, waiting: number): number {
		this.#chargeLost();
		return BUDGET.photos(this.#free(id, "read", waiting));
	}

	/** Turns it off, and deletes everything but what the phone has spent. Says whether it was on. */
	turnOff(tokenHash: string): boolean {
		const id = this.phone(tokenHash);
		if (id === undefined) {
			return false;
		}
		this.#together(() => {
			this.#sql.exec("DELETE FROM ai_questions WHERE device_id = ?", id);
			this.#sql.exec("UPDATE devices SET token_sha256 = NULL WHERE id = ?", id);
		});
		return true;
	}

	#balance(id: number): { total: number; spent: number; reserved: number } {
		const [device] = this.#rows<{ extra: number; spent: number }>(
			"SELECT extra, spent FROM devices WHERE id = ?",
			id,
		);
		return {
			total: BUDGET.perDevice + (device?.extra ?? 0),
			spent: device?.spent ?? 0,
			reserved: this.#number(
				"SELECT coalesce(sum(amount), 0) AS n FROM ai_reservations WHERE device_id = ?",
				id,
			),
		};
	}

	/** What a new request can use. Reading leaves enough to find the places of the photos before it. */
	#free(id: number, use: Use, waiting: number): number {
		const { total, spent, reserved } = this.#balance(id);
		return total - spent - reserved - (use === "read" ? waiting * BUDGET.estimate("find") : 0);
	}

	/** Sets the estimate for a question aside, unless it has an answer already. */
	begin(phone: number, question: string, use: Use, waiting: number): Begun {
		return this.#together(() => {
			const answer = this.#answer(phone, question);
			if (answer !== undefined) {
				return { kind: "known", answer };
			}
			this.#chargeLost();
			// Whoever asks here knows that it does not run any more, so it was cut off. It may have cost money.
			this.#charge("device_id = ? AND question = ?", phone, question);
			const free = this.#free(phone, use, waiting);
			const amount = BUDGET.toReserve(use);
			if (free < amount) {
				// Requests that run may turn out to be cheaper.
				return { kind: free + this.#balance(phone).reserved < amount ? "usedUp" : "later" };
			}
			if (this.#today() + amount > BUDGET.perDay) {
				return { kind: "notToday" };
			}
			const id = this.#number(
				"INSERT INTO ai_reservations (device_id, question, amount, at) VALUES (?, ?, ?, ?) RETURNING id AS n",
				phone,
				question,
				amount,
				Date.now(),
			);
			return { kind: "reserved", id };
		});
	}

	/** What all phones have spent since midnight in UTC, with what runs right now. */
	#today(): number {
		return this.#number(
			`SELECT coalesce((SELECT spent FROM ai_days WHERE day = ?), 0)
			      + coalesce((SELECT sum(amount) FROM ai_reservations), 0) AS n`,
			Math.floor(Date.now() / DAY),
		);
	}

	/** Replaces a reservation with the real cost, and keeps the answer until the phone has it. */
	settle(id: number, cost: number, answer?: { text: string; tokens: Tokens }): void {
		this.#together(() => {
			const [row] = this.#rows<{ device_id: number; question: string }>(
				"DELETE FROM ai_reservations WHERE id = ? RETURNING device_id, question",
				id,
			);
			// Otherwise, it was charged as lost already, or the phone was deleted.
			if (!row) {
				return;
			}
			this.#add(row.device_id, cost, Date.now());
			if (answer) {
				this.#sql.exec("DELETE FROM ai_questions WHERE asked_at < ?", Date.now() - KEPT);
				this.#sql.exec(
					`INSERT INTO ai_questions (device_id, id, answer_json, input_tokens, output_tokens, asked_at)
					 VALUES (?, ?, ?, ?, ?, ?) ON CONFLICT DO NOTHING`,
					row.device_id,
					row.question,
					answer.text,
					answer.tokens.input ?? null,
					answer.tokens.output ?? null,
					Date.now(),
				);
			}
		});
	}

	/** Writes down what a request has cost. */
	#add(phone: number, cost: number, at: number): void {
		this.#sql.exec("UPDATE devices SET spent = spent + ? WHERE id = ?", cost, phone);
		this.#sql.exec(
			`INSERT INTO ai_days (day, spent) VALUES (?, ?)
			 ON CONFLICT (day) DO UPDATE SET spent = spent + excluded.spent`,
			Math.floor(at / DAY),
			cost,
		);
	}

	/** Charges reservations in full whose answers nobody will get. They may have cost money. */
	#charge(which: string, ...values: Array<SqlStorageValue>): void {
		const lost = this.#rows<{ device_id: number; amount: number; at: number }>(
			`DELETE FROM ai_reservations WHERE ${which} RETURNING device_id, amount, at`,
			...values,
		);
		for (const { device_id, amount, at } of lost) {
			this.#add(device_id, amount, at);
		}
	}

	#chargeLost(): void {
		this.#charge("at < ?", Date.now() - LOST);
	}

	#answer(phone: number, question: string): string | undefined {
		const [row] = this.#rows<{ answer_json: string }>(
			"SELECT answer_json FROM ai_questions WHERE device_id = ? AND id = ?",
			phone,
			question,
		);
		return row?.answer_json;
	}

	/** The answer to a phone's question, or whether it is on its way. Undefined if Pinhole AI is off there. */
	find(tokenHash: string, question: string): Found | undefined {
		const phone = this.phone(tokenHash);
		if (phone === undefined) {
			return undefined;
		}
		const answer = this.#answer(phone, question);
		if (answer !== undefined) {
			return { kind: "known", answer };
		}
		const isRunning = this.#number(
			"SELECT count(*) AS n FROM ai_reservations WHERE device_id = ? AND question = ?",
			phone,
			question,
		);
		return isRunning ? { kind: "running", device: phone } : { kind: "nothing" };
	}

	/** The phone has made something of an answer. Says whether Pinhole AI is on there. */
	forget(tokenHash: string, question: string): boolean {
		const phone = this.phone(tokenHash);
		if (phone === undefined) {
			return false;
		}
		this.#sql.exec("DELETE FROM ai_questions WHERE device_id = ? AND id = ?", phone, question);
		return true;
	}

	// The rest is for whoever runs the service: see admin.ts.

	/** All that were ever activated, the newest first. */
	phones(): Array<{ code: string; photos_left: number; is_active: boolean }> {
		const rows = this.#rows<{ id: number; android_hash: string; is_active: number }>(
			`SELECT id, android_hash, token_sha256 IS NOT NULL AS is_active
			 FROM devices ORDER BY activated_at DESC, id DESC`,
		);
		return rows.map((row) => ({
			code: codeOf(row.android_hash),
			photos_left: this.#photosLeft(row.id, 0),
			is_active: row.is_active === 1,
		}));
	}

	/** The phone with this code. Undefined if there is none, or if several have it. */
	#byCode(code: string): number | undefined {
		const rows = this.#rows<{ id: number; android_hash: string }>(
			"SELECT id, android_hash FROM devices",
		);
		const found = rows.filter((row) => codeOf(row.android_hash) === code.trim().toUpperCase());
		return found.length === 1 ? found[0]?.id : undefined;
	}

	/** Adds to what a phone can spend. Says for how many photos it is enough then. */
	give(code: string, amount: number): number | undefined {
		const id = this.#byCode(code);
		if (id === undefined) {
			return undefined;
		}
		this.#sql.exec("UPDATE devices SET extra = extra + ? WHERE id = ?", amount, id);
		return this.#photosLeft(id, 0);
	}

	/** Deletes everything about a phone, so it starts again with a new budget. Says whether there was one. */
	forgetPhone(code: string): boolean {
		const id = this.#byCode(code);
		if (id !== undefined) {
			this.#sql.exec("DELETE FROM devices WHERE id = ?", id);
		}
		return id !== undefined;
	}

	books(): Books {
		this.#chargeLost();
		return {
			devices: this.#rows(
				"SELECT android_hash, token_sha256, extra, spent, activated_at FROM devices ORDER BY id",
			),
			ai_days: this.#rows("SELECT day, spent FROM ai_days ORDER BY day"),
		};
	}

	/** Takes over the phones of another service. Only if there are none here, because two budgets cannot be one. */
	takeOver(books: Books): boolean {
		return this.#together(() => {
			if (this.#number("SELECT count(*) AS n FROM devices") > 0) {
				return false;
			}
			for (const row of books.devices) {
				this.#sql.exec(
					"INSERT INTO devices (android_hash, token_sha256, extra, spent, activated_at) VALUES (?, ?, ?, ?, ?)",
					row.android_hash,
					row.token_sha256,
					row.extra,
					row.spent,
					row.activated_at,
				);
			}
			for (const { day, spent } of books.ai_days) {
				this.#sql.exec(
					`INSERT INTO ai_days (day, spent) VALUES (?, ?)
					 ON CONFLICT (day) DO UPDATE SET spent = spent + excluded.spent`,
					day,
					spent,
				);
			}
			return true;
		});
	}
}
