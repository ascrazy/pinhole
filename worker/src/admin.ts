/** What only whoever runs the service may do. ../admin.ts asks for it, with ADMIN_TOKEN. */
import { env } from "cloudflare:workers";

import { hash, phoneHash, secret } from "./activation.ts";
import { fromDollars } from "./budget.ts";
import type { Books } from "./ledger.ts";
import { ledger } from "./objects.ts";
import { Problem } from "./problem.ts";
import { isForDevelopment } from "./settings.ts";

function noPhone(): Problem {
	return new Problem(404, "no_phone", "no phone, or more than one, has this code");
}

export async function admin(
	request: Request,
	path: string,
	token: string | undefined,
): Promise<Response> {
	// Compares hashes, so the time that it takes says nothing about the token.
	const isAdmin =
		env.ADMIN_TOKEN.length >= 32 && (await hash(token ?? "")) === (await hash(env.ADMIN_TOKEN));
	if (!isAdmin) {
		throw new Problem(404, "not_found", "no such endpoint");
	}
	switch (`${request.method} ${path}`) {
		case "GET /phones":
			return Response.json(await ledger().phones());
		case "POST /give": {
			const { code, dollars } = await request.json<{ code: string; dollars: number }>();
			const photosLeft = await ledger().give(code, fromDollars(dollars));
			if (photosLeft === undefined) {
				throw noPhone();
			}
			return Response.json({ photos_left: photosLeft });
		}
		case "POST /forget-phone": {
			const { code } = await request.json<{ code: string }>();
			if (!(await ledger().forgetPhone(code))) {
				throw noPhone();
			}
			return new Response(null, { status: 204 });
		}
		case "GET /books":
			return Response.json(await ledger().books());
		case "POST /books":
			if (!(await ledger().takeOver(await request.json<Books>()))) {
				throw new Problem(409, "not_empty", "there are phones here already");
			}
			return new Response(null, { status: 204 });
		case "POST /dev-token": {
			if (!isForDevelopment(request.url)) {
				throw new Problem(403, "not_for_development", "this server is not for development");
			}
			const made = secret();
			await ledger().activate(await phoneHash("developer"), await hash(made));
			return Response.json({ token: made });
		}
		default:
			throw new Problem(404, "not_found", "no such endpoint");
	}
}
