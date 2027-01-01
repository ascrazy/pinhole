import { cpSync, mkdirSync, readdirSync, rmSync, writeFileSync } from "node:fs";

/** Puts what is only a file where Cloudflare serves it from. */
export function copyPages(): void {
	const site = `${import.meta.dirname}/..`;
	const to = `${import.meta.dirname}/public`;
	rmSync(to, { recursive: true, force: true });
	mkdirSync(`${to}/site`, { recursive: true });
	mkdirSync(`${to}/app`);
	cpSync(`${site}/index.html`, `${to}/index.html`);
	for (const file of readdirSync(site).filter((name) => /\.(webp|woff2)$/.test(name))) {
		cpSync(`${site}/${file}`, `${to}/site/${file}`);
	}
	cpSync(`${site}/../favicon.svg`, `${to}/app/logo.svg`);
	// Their names stay the same when they change, so browsers must ask again some day.
	writeFileSync(`${to}/_headers`, "/site/*\n  Cache-Control: public, max-age=86400\n");
}
