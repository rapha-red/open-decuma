// Places the built docs (dist/, `npm run build`) into a website tree: node place.mjs <tree>.
// Copies dist/docs and dist/en/docs to <tree>/docs and <tree>/en/docs, and lists every page in
// <tree>/sitemap.xml (when it exists) with its hreflang pair, replacing earlier /docs entries.
import { cpSync, existsSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import { join } from 'node:path';

const tree = process.argv[2];
if (!tree || !existsSync(tree)) throw new Error('usage: node place.mjs <website tree>');
const here = new URL('.', import.meta.url).pathname;
const pages = JSON.parse(readFileSync(join(here, 'dist/pages.json'), 'utf8'));
for (const d of ['docs', 'en/docs']) {
	rmSync(join(tree, d), { recursive: true, force: true });
	cpSync(join(here, 'dist', d), join(tree, d), { recursive: true });
}
const sitemap = join(tree, 'sitemap.xml');
if (existsSync(sitemap)) {
	const esc = (s) => s.replace(/&/g, '&amp;').replace(/</g, '&lt;');
	const ours = /<url><loc>https:\/\/decuma\.de\/(?:en\/)?docs(?:\/[^<]*)?<\/loc>.*?<\/url>/g;
	const urls = pages
		.map((p) => `<url><loc>${esc('https://decuma.de' + p.path)}</loc>${Object.entries(p.alternates).map(([l, h]) => `<xhtml:link rel="alternate" hreflang="${l}" href="${esc(h)}"/>`).join('')}</url>`)
		.join('');
	const xml = readFileSync(sitemap, 'utf8').replace(ours, '');
	if (!xml.includes('xmlns:xhtml=')) throw new Error(`${sitemap}: no xhtml namespace for the hreflang links`);
	writeFileSync(sitemap, xml.replace('</urlset>', urls + '</urlset>'));
}
console.log(`docs: ${pages.length} pages placed in ${tree}`);
