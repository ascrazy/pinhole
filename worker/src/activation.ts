/**
 * Which phones may use Pinhole AI: those with our app, on an Android that nobody has changed. Each has a budget once, and
 * nobody has to say who they are. See docs/activation.md.
 */
import { APP, bound, Flaw, verify } from "./attestation.ts";
import { hexadecimal, sha256 } from "./bytes.ts";
import { ledger } from "./objects.ts";
import { Problem } from "./problem.ts";
import { isForDevelopment, SIGNERS } from "./settings.ts";

/** Android's number has 16 digits. This leaves some room. */
const LONGEST_ID = 64;
const LONGEST_BODY = 256 * 1024;

export async function hash(text: string): Promise<string> {
	return hexadecimal(await sha256(text));
}

/** How a phone is known here. The number itself is not kept. */
export function phoneHash(androidId: string): Promise<string> {
	return hash(`pinhole:${androidId}`);
}

/** 256 random bits. */
export function secret(): string {
	return hexadecimal(crypto.getRandomValues(new Uint8Array(32)));
}

// Challenges need no memory, because they carry their time and our signature.

/** How long a challenge is good for. Some phones first have to get a new key from Google. */
export const CHALLENGE = 5 * 60_000;
const TIME = 8;
const SIGNED = TIME + 16;
const BASE64 = { alphabet: "base64url", omitPadding: true } as const;

function signingKey(key: Uint8Array<ArrayBuffer>): Promise<CryptoKey> {
	return crypto.subtle.importKey("raw", key, { name: "HMAC", hash: "SHA-256" }, false, [
		"sign",
		"verify",
	]);
}

export async function issue(key: Uint8Array<ArrayBuffer>, now: number): Promise<string> {
	const challenge = new Uint8Array(SIGNED);
	new DataView(challenge.buffer).setBigInt64(0, BigInt(now));
	crypto.getRandomValues(challenge.subarray(TIME));
	const signature = await crypto.subtle.sign("HMAC", await signingKey(key), challenge);
	return new Uint8Array([...challenge, ...new Uint8Array(signature)]).toBase64(BASE64);
}

export async function isValid(
	key: Uint8Array<ArrayBuffer>,
	challenge: string,
	now: number,
): Promise<boolean> {
	let bytes: Uint8Array<ArrayBuffer>;
	try {
		bytes = Uint8Array.fromBase64(challenge, { alphabet: "base64url" });
	} catch {
		return false;
	}
	if (bytes.length <= SIGNED) {
		return false;
	}
	const signed = bytes.subarray(0, SIGNED);
	const isOurs = await crypto.subtle.verify(
		"HMAC",
		await signingKey(key),
		bytes.subarray(SIGNED),
		signed,
	);
	const age = now - Number(new DataView(bytes.buffer, bytes.byteOffset).getBigInt64(0));
	return isOurs && age >= 0 && age < CHALLENGE;
}

/** Which keys must not be trusted any more, for example because someone has taken them out of a phone. */
const REVOKED = "https://android.googleapis.com/attestation/status";
/** As its headers say. */
const REVOKED_FOR = 24 * 60 * 60_000;
let known: { at: number; list: ReadonlySet<string> } | undefined;

/** Without the list, nobody can be let in. */
async function revoked(): Promise<ReadonlySet<string>> {
	if (known && Date.now() - known.at < REVOKED_FOR) {
		return known.list;
	}
	try {
		const answer = await fetch(REVOKED, {
			redirect: "manual",
			signal: AbortSignal.timeout(15_000),
		});
		if (!answer.ok) {
			throw new Error(String(answer.status));
		}
		const { entries } = await answer.json<{ entries: Record<string, unknown> }>();
		const list = new Set(Object.keys(entries).map((serial) => serial.toLowerCase()));
		known = { at: Date.now(), list };
		return list;
	} catch (error) {
		console.warn({ message: "cannot get the list of revoked keys", error: String(error) });
		// Not 502, because a proxy can put a page of its own in the place of that.
		throw new Problem(503, "unavailable", "Google's list of revoked keys cannot be reached");
	}
}

interface Activate {
	challenge: string;
	android_id: string;
	certificates: Array<string>;
}

async function asked(request: Request): Promise<Activate> {
	const malformed = Problem.malformed("this is not how a phone asks");
	if (Number(request.headers.get("content-length") ?? Infinity) > LONGEST_BODY) {
		throw malformed;
	}
	const body: unknown = await request.json().catch(() => undefined);
	if (typeof body !== "object" || body === null || Object.keys(body).length !== 3) {
		throw malformed;
	}
	const { challenge, android_id, certificates } = body as Partial<Record<keyof Activate, unknown>>;
	if (
		typeof challenge !== "string" ||
		typeof android_id !== "string" ||
		!Array.isArray(certificates)
	) {
		throw malformed;
	}
	if (
		android_id === "" ||
		android_id.length > LONGEST_ID ||
		!certificates.every((it) => typeof it === "string")
	) {
		throw malformed;
	}
	return { challenge, android_id, certificates };
}

/** Turns Pinhole AI on for a phone. Answers with the token for it, which is not stored anywhere else. */
export async function activate(request: Request): Promise<Response> {
	const believesEveryone = isForDevelopment(request.url);
	if (SIGNERS.length === 0 && !believesEveryone) {
		throw new Problem(503, "activation_not_set_up", "this server does not know our app");
	}
	const body = await asked(request);
	if (!(await isValid(await ledger().challengeKey(), body.challenge, Date.now()))) {
		throw new Problem(409, "challenge_expired", "that took too long; ask for another challenge");
	}
	if (!believesEveryone) {
		await check(body);
	}
	const token = secret();
	await ledger().activate(await phoneHash(body.android_id), await hash(token));
	return Response.json({ token });
}

async function check(body: Activate): Promise<void> {
	let chain: Array<Uint8Array<ArrayBuffer>>;
	try {
		chain = body.certificates.map((text) => Uint8Array.fromBase64(text));
	} catch {
		throw Problem.malformed("this is not how a phone asks");
	}
	try {
		await verify(chain, {
			app: APP,
			signers: SIGNERS,
			challenge: await bound(body.challenge, body.android_id),
			now: Date.now() / 1000,
			revoked: await revoked(),
		});
	} catch (error) {
		if (error instanceof Flaw) {
			// Nothing that says which phone it was.
			console.log({ message: "a phone was not accepted", flaw: error.message });
			throw new Problem(
				403,
				"phone_not_accepted",
				`this phone cannot be accepted: ${error.message}`,
			);
		}
		throw error;
	}
}
