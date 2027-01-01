/** Errors as `application/problem+json`, each with a stable `code`. */
export class Problem extends Error {
	constructor(
		readonly status: number,
		readonly code: string,
		readonly detail: string,
		/** After how many seconds another try makes sense, if that is known. */
		readonly wait?: number,
	) {
		super(code);
	}

	static malformed(detail: string): Problem {
		return new Problem(400, "malformed_request", detail);
	}

	response(): Response {
		const headers = new Headers({ "content-type": "application/problem+json" });
		if (this.wait !== undefined) {
			headers.set("retry-after", String(Math.max(this.wait, 1)));
		}
		const { status, code, detail } = this;
		return new Response(JSON.stringify({ type: "about:blank", status, code, detail }), {
			status,
			headers,
		});
	}
}

export function noAnswer(): Problem {
	return new Problem(404, "no_answer", "the AI was not asked about this, or did not answer");
}
