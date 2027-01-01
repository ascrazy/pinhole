/**
 * The longest edge of a photo, from its header. Decoding the picture would need far more memory, and what a model takes
 * for a photo depends on its size and not on what it shows. Undefined if it is not a JPEG, or if its header says two
 * things: then a model could read another size than we do.
 */
export function longestEdge(jpeg: Uint8Array): number | undefined {
	const byte = (at: number): number => jpeg[at] ?? 0;
	const word = (at: number): number => byte(at) * 256 + byte(at + 1);
	if (byte(0) !== 0xff || byte(1) !== 0xd8 || byte(2) !== 0xff) {
		return undefined;
	}
	let edge: number | undefined;
	let at = 2;
	while (at + 4 <= jpeg.length) {
		if (byte(at) !== 0xff) {
			return undefined;
		}
		const marker = byte(at + 1);
		if (marker === 0xff) {
			// Any number of these may come before a marker.
			at += 1;
			continue;
		}
		const length = word(at + 2);
		if (length < 2 || at + 2 + length > jpeg.length) {
			return undefined;
		}
		// The picture itself comes after this.
		if (marker === 0xda) {
			return edge;
		}
		const isFrame = marker >= 0xc0 && marker <= 0xcf && ![0xc4, 0xc8, 0xcc].includes(marker);
		if (isFrame) {
			const [height, width] = [word(at + 5), word(at + 7)];
			if (edge !== undefined || length < 8 || width === 0 || height === 0) {
				return undefined;
			}
			edge = Math.max(width, height);
		}
		at += 2 + length;
	}
	return undefined;
}
