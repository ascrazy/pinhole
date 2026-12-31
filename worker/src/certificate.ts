/** The few parts of X.509 certificates that matter for docs/activation.md. */
import { hexadecimal, isSame } from "./bytes.ts";
import { all, only, part, Unreadable } from "./der.ts";

const SEQUENCE = 0x30;
const INTEGER = 0x02;
const BITS = 0x03;
const BYTES = 0x04;
const ID = 0x06;
const VERSION = 0xa0;
const EXTENSIONS = 0xa3;

/** Object identifiers, as they are written in DER. */
const RSA = "2a864886f70d010101";
const ELLIPTIC = "2a8648ce3d0201";
const CURVES = new Map([
	["2a8648ce3d030107", { namedCurve: "P-256", size: 32 }],
	["2b81040022", { namedCurve: "P-384", size: 48 }],
	["2b81040023", { namedCurve: "P-521", size: 66 }],
]);
const SIGNATURES = new Map([
	["2a8648ce3d040302", { key: ELLIPTIC, hash: "SHA-256" }],
	["2a8648ce3d040303", { key: ELLIPTIC, hash: "SHA-384" }],
	["2a8648ce3d040304", { key: ELLIPTIC, hash: "SHA-512" }],
	["2a864886f70d01010b", { key: RSA, hash: "SHA-256" }],
	["2a864886f70d01010c", { key: RSA, hash: "SHA-384" }],
	["2a864886f70d01010d", { key: RSA, hash: "SHA-512" }],
]);

export interface Certificate {
	/** What is signed. */
	signed: Uint8Array<ArrayBuffer>;
	algorithm: string;
	signature: Uint8Array<ArrayBuffer>;
	/** In hexadecimal, without zeros in front. */
	serial: string;
	issuer: Uint8Array<ArrayBuffer>;
	subject: Uint8Array<ArrayBuffer>;
	/** In seconds since 1970. */
	from: number;
	until: number;
	publicKey: Uint8Array<ArrayBuffer>;
	/** By their object identifiers. */
	extensions: Map<string, Uint8Array<ArrayBuffer>>;
}

/** Throws {@link Unreadable} if it is none. */
export function read(der: Uint8Array<ArrayBuffer>): Certificate {
	const outer = only(der);
	if (outer.first !== SEQUENCE) {
		throw new Unreadable();
	}
	const parts = all(outer.content);
	const signed = part(parts, 0, SEQUENCE);
	const algorithms = part(parts, 1, SEQUENCE);
	const algorithm = part(all(algorithms.content), 0, ID);
	const fields = all(signed.content);
	// It is there twice, and only the one inside is signed.
	if (parts.length !== 3 || !isSame(algorithms.raw, part(fields, 2, SEQUENCE).raw)) {
		throw new Unreadable();
	}
	// Only the very first version of certificates leaves it out.
	part(fields, 0, VERSION);
	const dates = all(part(fields, 4, SEQUENCE).content);
	const last = fields.find((field) => field.first === EXTENSIONS);
	return {
		signed: signed.raw,
		algorithm: hexadecimal(algorithm.content),
		signature: bits(part(parts, 2, BITS).content),
		serial: hexadecimal(part(fields, 1, INTEGER).content).replace(/^0+(?=.)/, ""),
		issuer: part(fields, 3, SEQUENCE).raw,
		subject: part(fields, 5, SEQUENCE).raw,
		from: seconds(dates[0]),
		until: seconds(dates[1]),
		publicKey: part(fields, 6, SEQUENCE).raw,
		extensions: last ? extensions(last.content) : new Map<string, Uint8Array<ArrayBuffer>>(),
	};
}

function bits(content: Uint8Array<ArrayBuffer>): Uint8Array<ArrayBuffer> {
	// The first byte says how many bits at the end do not count.
	if (content[0] !== 0) {
		throw new Unreadable();
	}
	return content.subarray(1);
}

function seconds(date: { first: number; content: Uint8Array } | undefined): number {
	const text = new TextDecoder("latin1").decode(date?.content);
	const isShort = date?.first === 0x17;
	const found = (
		isShort ? /^(\d\d)(\d\d)(\d\d)(\d\d)(\d\d)(\d\d)Z$/ : /^(\d{4})(\d\d)(\d\d)(\d\d)(\d\d)(\d\d)Z$/
	).exec(text);
	if (!found || !(isShort || date?.first === 0x18)) {
		throw new Unreadable();
	}
	const [year = 0, month = 0, day, hour, minute, second] = found.slice(1).map(Number);
	const century = isShort ? (year >= 50 ? 1900 : 2000) : 0;
	return Date.UTC(century + year, month - 1, day, hour, minute, second) / 1000;
}

function extensions(content: Uint8Array<ArrayBuffer>): Map<string, Uint8Array<ArrayBuffer>> {
	const found = new Map<string, Uint8Array<ArrayBuffer>>();
	for (const extension of all(only(content).content)) {
		const parts = all(extension.content);
		const id = hexadecimal(part(parts, 0, ID).content);
		if (found.has(id)) {
			throw new Unreadable();
		}
		found.set(id, part(parts, parts.length - 1, BYTES).content);
	}
	return found;
}

/** Whether the owner of this public key has signed the certificate. */
export async function isSignedBy(
	certificate: Certificate,
	publicKey: Uint8Array<ArrayBuffer>,
): Promise<boolean> {
	try {
		const kind = SIGNATURES.get(certificate.algorithm);
		const [key, curveId] = all(part(all(only(publicKey).content), 0, SEQUENCE).content);
		if (!kind || !key || hexadecimal(key.content) !== kind.key) {
			return false;
		}
		const { hash } = kind;
		if (kind.key === RSA) {
			const algorithm = { name: "RSASSA-PKCS1-v1_5", hash };
			const rsa = await crypto.subtle.importKey("spki", publicKey, algorithm, false, ["verify"]);
			return await crypto.subtle.verify(algorithm, rsa, certificate.signature, certificate.signed);
		}
		const curve = CURVES.get(hexadecimal(curveId?.content ?? new Uint8Array()));
		if (!curve) {
			return false;
		}
		const algorithm = { name: "ECDSA", namedCurve: curve.namedCurve, hash };
		const elliptic = await crypto.subtle.importKey("spki", publicKey, algorithm, false, ["verify"]);
		const signature = twoNumbers(certificate.signature, curve.size);
		return await crypto.subtle.verify(algorithm, elliptic, signature, certificate.signed);
	} catch {
		// A key or a signature that nobody can read.
		return false;
	}
}

/** Certificates have the two numbers of a signature in DER, and WebCrypto wants them with a fixed length. */
function twoNumbers(der: Uint8Array<ArrayBuffer>, size: number): Uint8Array<ArrayBuffer> {
	const numbers = all(part([only(der)], 0, SEQUENCE).content);
	const signature = new Uint8Array(2 * size);
	for (const n of [0, 1]) {
		const { content } = part(numbers, n, INTEGER);
		const start = content.findIndex((byte) => byte !== 0);
		const number = start < 0 ? new Uint8Array() : content.subarray(start);
		if (number.length > size || numbers.length !== 2) {
			throw new Unreadable();
		}
		signature.set(number, (n + 1) * size - number.length);
	}
	return signature;
}

/** What is in a PEM file. */
export function fromPem(pem: string): Array<Uint8Array<ArrayBuffer>> {
	const found = pem.matchAll(/-----BEGIN CERTIFICATE-----([^-]*)-----END CERTIFICATE-----/g);
	return [...found].map(([, base64 = ""]) => Uint8Array.fromBase64(base64));
}
