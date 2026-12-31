import { cpSync, mkdirSync, rmSync, writeFileSync } from "node:fs";

const here = `${import.meta.dirname}/`;

/** Puts the landing page where Cloudflare serves it from, which costs no requests to the Worker. */
export function copySite(): void {
	const site = `${here}../site`;
	const to = `${here}public`;
	rmSync(to, { recursive: true, force: true });
	mkdirSync(`${to}/site`, { recursive: true });
	mkdirSync(`${to}/app`);
	cpSync(`${site}/index.html`, `${to}/index.html`);
	for (const file of ["inbox.webp", "review.webp", "edit.webp", "bricolage.woff2", "inter.woff2"]) {
		cpSync(`${site}/${file}`, `${to}/site/${file}`);
	}
	cpSync(`${here}../favicon.svg`, `${to}/app/logo.svg`);
	// Their names stay the same when they change, so browsers must ask again some day.
	writeFileSync(`${to}/_headers`, "/site/*\n  Cache-Control: public, max-age=86400\n");
}
