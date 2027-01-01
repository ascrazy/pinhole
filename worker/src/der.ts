/** Reads DER, the format of certificates, without understanding more than its elements. */

export interface Element {
	/** With the class of the tag. */
	first: number;
	/** The number of the tag. */
	tag: number;
	content: Uint8Array<ArrayBuffer>;
	/** All of the element. */
	raw: Uint8Array<ArrayBuffer>;
}

export class Unreadable extends Error {}

/** The first element, and what comes after it. */
function next(der: Uint8Array<ArrayBuffer>): [Element, Uint8Array<ArrayBuffer>] {
	let at = 0;
	const take = (): number => {
		const byte = der[at];
		if (byte === undefined) {
			throw new Unreadable();
		}
		at += 1;
		return byte;
	};
	const first = take();
	let tag = first & 0x1f;
	if (tag === 0x1f) {
		tag = 0;
		for (let more = true; more;) {
			const byte = take();
			tag = tag * 128 + (byte & 0x7f);
			more = (byte & 0x80) !== 0;
			if (tag > 0xff_ff) {
				throw new Unreadable();
			}
		}
	}
	let length = take();
	if (length > 0x7f) {
		const bytes = length & 0x7f;
		if (bytes < 1 || bytes > 4) {
			throw new Unreadable();
		}
		length = 0;
		for (let n = 0; n < bytes; n += 1) {
			length = length * 256 + take();
		}
	}
	const end = at + length;
	if (end > der.length) {
		throw new Unreadable();
	}
	return [
		{ first, tag, content: der.subarray(at, end), raw: der.subarray(0, end) },
		der.subarray(end),
	];
}

/** All elements after each other. */
export function all(der: Uint8Array<ArrayBuffer>): Array<Element> {
	const found: Array<Element> = [];
	let rest = der;
	while (rest.length > 0) {
		const [element, after] = next(rest);
		found.push(element);
		rest = after;
	}
	return found;
}

/** The only element. */
export function only(der: Uint8Array<ArrayBuffer>): Element {
	const [element, rest] = next(der);
	if (rest.length > 0) {
		throw new Unreadable();
	}
	return element;
}

/** The element at this place, which must have this first byte. */
export function part(elements: Array<Element>, at: number, first: number): Element {
	const element = elements[at];
	if (element?.first !== first) {
		throw new Unreadable();
	}
	return element;
}
