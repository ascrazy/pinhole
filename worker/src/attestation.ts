/**
 * Whether a request really comes from our app, on a phone whose Android nobody has changed.
 *
 * The phone's secure hardware makes a key, and signs what it knows about it: which app asked for it, whether the phone is
 * locked, and our challenge. The certificates lead to one of Google's public keys. See docs/activation.md, and
 * developer.android.com/privacy-and-security/security-key-attestation.
 */

import { hexadecimal, isSame, sha256 } from "./bytes.ts";
import { fromPem, isSignedBy, read } from "./certificate.ts";
import type { Certificate } from "./certificate.ts";
import { all, only, Unreadable } from "./der.ts";
import { ROOTS } from "./roots.ts";

export const APP = "me.ascrazy.pinhole";
/** 1.3.6.1.4.1.11129.2.1.17: what the secure hardware says about a key. */
const DESCRIPTION = "2b06010401d679020111";
/**
 * 1.3.6.1.4.1.11129.2.1.30: only in certificates that phones get from Google again and again. Those are not valid for
 * long.
 */
const PROVISIONED = "2b06010401d67902011e";
const LONGEST_CHAIN = 10;

/** Why a proof does not count. */
const FLAWS = {
	unreadable: "the certificates cannot be read",
	untrusted: "the certificates do not lead to Google, or are not valid any more",
	revoked: "one of the keys was revoked",
	software: "the key is not in secure hardware",
	changed: "the phone is unlocked, or its system was changed",
	otherApp: "another app asked for it",
	otherRequest: "it is for another request",
};
type Kind = keyof typeof FLAWS;

export class Flaw extends Error {
	constructor(readonly kind: Kind) {
		super(FLAWS[kind]);
	}
}

/** What a proof has to say. */
export interface Expected {
	app: string;
	/** The SHA-256 of the certificates that our app may be signed with, in hexadecimal. */
	signers: Array<string>;
	challenge: Uint8Array;
	/** In seconds since 1970. */
	now: number;
	/** The serial numbers of keys that do not count, in hexadecimal. */
	revoked: ReadonlySet<string>;
}

/** Checks a proof: the certificates from the new key to the root. Throws a {@link Flaw}. */
export async function verify(
	chain: Array<Uint8Array<ArrayBuffer>>,
	expected: Expected,
): Promise<void> {
	try {
		await check(chain, expected);
	} catch (error) {
		throw error instanceof Unreadable ? new Flaw("unreadable") : error;
	}
}

async function check(chain: Array<Uint8Array<ArrayBuffer>>, expected: Expected): Promise<void> {
	if (chain.length < 2 || chain.length > LONGEST_CHAIN) {
		throw new Flaw("unreadable");
	}
	const certificates = chain.map(read);
	await ensureTrust(certificates, expected.now);
	const [first, ...above] = certificates;
	if (above.some(({ serial }) => expected.revoked.has(serial))) {
		throw new Flaw("revoked");
	}
	// Whoever has a real key can sign more certificates with it, and write anything into those. So only the first one may
	// say something, and what is above it may not have said anything.
	if (above.some(({ extensions }) => extensions.has(DESCRIPTION))) {
		throw new Flaw("untrusted");
	}
	const description = first?.extensions.get(DESCRIPTION);
	if (!description) {
		throw new Flaw("software");
	}
	checkDescription(describe(description), expected);
}

async function ensureTrust(chain: Array<Certificate>, now: number): Promise<void> {
	for (const [n, issuer] of chain.slice(1).entries()) {
		const certificate = chain[n];
		const fits = isSame(certificate.issuer, issuer.subject);
		if (!fits || !(await isSignedBy(certificate, issuer.publicKey))) {
			throw new Flaw("untrusted");
		}
	}
	const root = chain.at(-1);
	const isGoogle = fromPem(ROOTS).some(
		(known) => root && isSame(read(known).publicKey, root.publicKey),
	);
	if (!isGoogle) {
		throw new Flaw("untrusted");
	}
	// Keys from the factory are in the phone for good. Google says to go on trusting them after their certificates are
	// over, as long as they are not revoked.
	const isShortLived = chain.some(({ extensions }) => extensions.has(PROVISIONED));
	if (isShortLived && chain.slice(1).some(({ from, until }) => now < from || now > until)) {
		throw new Flaw("untrusted");
	}
}

/** The parts of a key's description that matter here. */
interface Description {
	/** 1 or more if it comes from secure hardware. */
	level: Uint8Array<ArrayBuffer>;
	challenge: Uint8Array<ArrayBuffer>;
	/** What Android says. */
	byAndroid: Uint8Array<ArrayBuffer>;
	/** What the hardware says. */
	byHardware: Uint8Array<ArrayBuffer>;
}

const APPS = 709;
const ROOT_OF_TRUST = 704;

export function describe(der: Uint8Array<ArrayBuffer>): Description {
	const parts = all(only(der).content);
	const content = (n: number): Uint8Array<ArrayBuffer> => {
		const found = parts[n];
		if (!found) {
			throw new Unreadable();
		}
		return found.content;
	};
	return {
		level: content(1),
		challenge: content(4),
		byAndroid: content(6),
		byHardware: content(7),
	};
}

/** An entry of a list, by its number. */
function entry(list: Uint8Array<ArrayBuffer>, wanted: number): Uint8Array<ArrayBuffer> | undefined {
	const found = all(list).find(({ tag }) => tag === wanted);
	return found && only(found.content).content;
}

function checkDescription(description: Description, expected: Expected): void {
	const [level] = description.level;
	if (description.level.length !== 1 || (level !== 1 && level !== 2)) {
		throw new Flaw("software");
	}
	// Only the hardware's word counts for this.
	const trust = entry(description.byHardware, ROOT_OF_TRUST);
	if (!trust) {
		throw new Flaw("changed");
	}
	const [, locked, state] = all(trust);
	const says = (part: typeof locked, byte: number): boolean =>
		part?.content.length === 1 && part.content[0] === byte;
	// 0: Android is as its maker has signed it. 1 is a system with a key of the phone's owner.
	if (!says(locked, 0xff) || !says(state, 0)) {
		throw new Flaw("changed");
	}
	if (!isFrom(description, expected)) {
		throw new Flaw("otherApp");
	}
	if (!isSame(description.challenge, expected.challenge)) {
		throw new Flaw("otherRequest");
	}
}

/** An unchanged Android tells the truth about which app it is. */
export function isFrom(
	description: Description,
	expected: Pick<Expected, "app" | "signers">,
): boolean {
	const inside = entry(description.byAndroid, APPS);
	const [apps, signers, ...others] = inside ? all(only(inside).content) : [];
	if (!apps || !signers || others.length > 0) {
		return false;
	}
	const [app, ...more] = all(apps.content);
	const digests = all(signers.content);
	if (!app || more.length > 0 || digests.length === 0) {
		return false;
	}
	const name = new TextDecoder("latin1").decode(all(app.content)[0]?.content);
	const isKnown = (digest: Uint8Array): boolean => expected.signers.includes(hexadecimal(digest));
	return name === expected.app && digests.every(({ content }) => isKnown(content));
}

/**
 * What the hardware signs: our challenge, and which phone it is. So nobody can swap that afterwards. `Device.kt` does the
 * same.
 */
export function bound(challenge: string, androidId: string): Promise<Uint8Array<ArrayBuffer>> {
	return sha256(`${challenge}\n${androidId}`);
}
