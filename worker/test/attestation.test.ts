import { expect, it } from "vite-plus/test";

// Real ones, from github.com/android/keyattestation (Apache 2.0).
import SERVERS_ROOTS from "../../server/src/attestation/roots.pem?raw";
import EMULATOR from "../../server/tests/data/attestation/emulator.json?raw";
import FACTORY from "../../server/tests/data/attestation/factory.pem?raw";
import NEW_ROOT from "../../server/tests/data/attestation/new_root.pem?raw";
import REMOTE from "../../server/tests/data/attestation/remote.pem?raw";
import UNLOCKED from "../../server/tests/data/attestation/unlocked.pem?raw";
import { CHALLENGE, issue, isValid } from "../src/activation.ts";
import { APP, bound, describe, Flaw, isFrom, verify } from "../src/attestation.ts";
import { hexadecimal } from "../src/bytes.ts";
import { fromPem, read } from "../src/certificate.ts";
import { ROOTS } from "../src/roots.ts";

const STORE = "com.android.vending";
const GOOGLE = "com.google.android.attestation";
/** 1 October 2025, and 1 March 2026. */
const OCTOBER = 1_759_276_800;
const MARCH = 1_772_323_200;
const STORE_SIGNER = "8P1sW0EPJcslw7UzRsiXL64w+O50Ed+RBICtay1g24M=";
const SIGNER = "EDk47kU35Z6O55L2VFBPuDRvxrNG0LvEQV/DOfz8jsE=";
const FACTORY_SAYS = "Pq/k1d0AkN5aQrQytCSBr1zimWNlayWExZpJLeFtAMk=";
const REMOTE_SAYS = "ZDY4OGQ3NjMtNjExOC00Y2E2LTk0YjItZTZjZDllZDdlNGU0";
const NEW_ROOT_SAYS = "NjQxN2Y5MmMtZGFlZi00Y2MxLTg4MjgtNWJiMzkzMzhmZmQ1";

type Chain = Array<Uint8Array<ArrayBuffer>>;

async function check(
	chain: Chain,
	app: string,
	signer: string,
	challenge: string,
	now: number,
	revoked: Array<string> = [],
): Promise<string> {
	try {
		await verify(chain, {
			app,
			signers: ["00", hexadecimal(Uint8Array.fromBase64(signer))],
			challenge: Uint8Array.fromBase64(challenge),
			now,
			revoked: new Set(revoked),
		});
		return "fine";
	} catch (error) {
		if (error instanceof Flaw) {
			return error.kind;
		}
		throw error;
	}
}

const good = fromPem(FACTORY);
const goodWith = (chain: Chain, revoked: Array<string> = []): Promise<string> =>
	check(chain, STORE, STORE_SIGNER, FACTORY_SAYS, OCTOBER, revoked);

it("trusts the same keys as the server on Fly.io", () => {
	expect(fromPem(ROOTS).length).toBeGreaterThan(1);
	expect(ROOTS).toBe(SERVERS_ROOTS);
});

it("recognises real phones", async () => {
	// Its certificates are over by then, but the key is as good as before.
	for (const now of [OCTOBER, 1_800_000_000]) {
		expect(await check(good, STORE, STORE_SIGNER, FACTORY_SAYS, now)).toBe("fine");
	}
	const remote = fromPem(REMOTE);
	expect(await check(remote, GOOGLE, SIGNER, REMOTE_SAYS, OCTOBER)).toBe("fine");
	// The certificates of newer phones are not valid for long.
	expect(await check(remote, GOOGLE, SIGNER, REMOTE_SAYS, MARCH)).toBe("untrusted");
	expect(await check(fromPem(NEW_ROOT), GOOGLE, SIGNER, NEW_ROOT_SAYS, MARCH)).toBe("fine");
});

it("refuses what does not fit", async () => {
	expect(await check(good, APP, STORE_SIGNER, FACTORY_SAYS, OCTOBER)).toBe("otherApp");
	// The same name, but somebody else has built it.
	expect(await check(good, STORE, SIGNER, FACTORY_SAYS, OCTOBER)).toBe("otherApp");
	expect(await check(good, STORE, STORE_SIGNER, REMOTE_SAYS, OCTOBER)).toBe("otherRequest");
	expect(await check(fromPem(UNLOCKED), GOOGLE, SIGNER, "", 1_727_389_885)).toBe("changed");

	// It ends before Google's root, or with somebody else's.
	expect(await goodWith(good.slice(0, 3))).toBe("untrusted");
	expect(await goodWith([...good.slice(0, 3), ...fromPem(NEW_ROOT).slice(4)])).toBe("untrusted");
	expect(await goodWith([])).toBe("unreadable");
	expect(await goodWith([Uint8Array.of(1), Uint8Array.of(2)])).toBe("unreadable");
	// A certificate that says nothing about a key.
	expect(await goodWith(good.slice(1))).toBe("software");
});

it("notices every change of a certificate", async () => {
	const [first = new Uint8Array()] = good;
	for (let at = 0; at < first.length; at += 1) {
		const forged = Uint8Array.from(first);
		forged[at] = (forged[at] ?? 0) ^ 1;
		expect(await goodWith([forged, ...good.slice(1)]), `byte ${at}`).not.toBe("fine");
	}
	// Nor may there be anything after it, or something missing.
	expect(await goodWith([Uint8Array.from([...first, 0]), ...good.slice(1)])).toBe("unreadable");
	expect(await goodWith([first.slice(0, -1), ...good.slice(1)])).toBe("unreadable");
});

it("refuses revoked keys", async () => {
	// As in Google's list: without zeros in front.
	expect(await goodWith(good, ["3882667606589968575"])).toBe("revoked");
	expect(await goodWith(good, ["1"])).toBe("fine");
});

// Our own app on an emulator, whose certificates do not lead to Google. What they say is as on a phone.
it("understands what our app asks", async () => {
	const asked = JSON.parse(EMULATOR) as {
		challenge: string;
		android_id: string;
		certificates: Array<string>;
	};
	const chain = asked.certificates.map((text) => Uint8Array.fromBase64(text));
	const signers = ["3621db7c7cfe0437d8f4ea4f823ff3786eb12671bbea4a466b32e075853b8972"];
	const challenge = await bound(asked.challenge, asked.android_id);
	const expected = { app: APP, signers, challenge, now: MARCH, revoked: new Set<string>() };
	await expect(verify(chain, expected)).rejects.toMatchObject({ kind: "untrusted" });
	const said = read(chain[0] ?? new Uint8Array()).extensions.get("2b06010401d679020111");
	const says = describe(said ?? new Uint8Array());
	expect(isFrom(says, expected)).toBe(true);
	expect(hexadecimal(says.challenge)).toBe(hexadecimal(challenge));
	expect(hexadecimal(says.challenge)).not.toBe(
		hexadecimal(await bound(asked.challenge, "another phone")),
	);
});

it("knows its own challenges, which are soon over", async () => {
	const [key, other] = [new Uint8Array(32).fill(1), new Uint8Array(32).fill(2)];
	const challenge = await issue(key, 1_000_000);
	expect(await isValid(key, challenge, 1_000_000)).toBe(true);
	expect(await isValid(key, challenge, 1_000_000 + CHALLENGE - 1)).toBe(true);
	expect(await isValid(key, challenge, 1_000_000 + CHALLENGE)).toBe(false);
	expect(await isValid(key, challenge, 999_999)).toBe(false);
	expect(await isValid(other, challenge, 1_000_000)).toBe(false);
	for (const broken of ["", "x", "AAAA", challenge.slice(1), challenge.slice(0, 40), "ä"]) {
		expect(await isValid(key, broken, 1_000_000), broken).toBe(false);
	}
	expect(await issue(key, 1_000_000)).not.toBe(challenge);
});
