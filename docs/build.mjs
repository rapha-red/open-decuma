// Builds both languages into dist/ as they sit in the website's tree (dist/docs, dist/en/docs) and
// writes dist/pages.json: one entry per page (path, lang, title, description, eyebrow = the
// sidebar section, alternates), read by the site's sitemap merge (ship-site.sh) and the social
// card generator.
import { execFileSync } from 'node:child_process';
import { readFileSync, readdirSync, rmSync, writeFileSync, statSync } from 'node:fs';
import { join, relative } from 'node:path';
import { BASES, DESCRIPTIONS, pageId } from './src/site.mjs';

const astro = join('node_modules', '.bin', 'astro');
rmSync('dist', { recursive: true, force: true });
// The API reference reads a copy of ../openapi/openapi.json with boolean schemas (`true` for any
// value) written as `{}`: the same meaning, and the form starlight-openapi can render.
const schemaish = (x) => (x === true ? {} : x === false ? { not: {} } : fix(x));
const fix = (x) => {
	if (Array.isArray(x)) return x.map(fix);
	if (!x || typeof x !== 'object') return x;
	const out = {};
	for (const [k, v] of Object.entries(x)) {
		if (k === 'properties' && v && typeof v === 'object') out[k] = Object.fromEntries(Object.entries(v).map(([n, s]) => [n, schemaish(s)]));
		else if (['items', 'not', 'contains', 'propertyNames', 'if', 'then', 'else'].includes(k)) out[k] = schemaish(v);
		else if (['anyOf', 'oneOf', 'allOf', 'prefixItems'].includes(k) && Array.isArray(v)) out[k] = v.map(schemaish);
		else out[k] = fix(v);
	}
	return out;
};
writeFileSync('node_modules/.openapi.json', JSON.stringify(fix(JSON.parse(readFileSync('../openapi/openapi.json', 'utf8')))));
for (const lang of ['de', 'en']) execFileSync(astro, ['build'], { stdio: 'inherit', env: { ...process.env, DOCS_LANG: lang } });

rmSync('dist/docs/sitemap-index.xml'); rmSync('dist/docs/sitemap-0.xml'); rmSync('dist/en/docs/sitemap-index.xml'); rmSync('dist/en/docs/sitemap-0.xml');
const files = (d) => readdirSync(d).flatMap((n) => (statSync(join(d, n)).isDirectory() ? files(join(d, n)) : [join(d, n)]));
const attr = (html, re) => (html.match(re)?.[1] ?? '').replace(/&amp;/g, '&').replace(/&quot;/g, '"').replace(/&#39;/g, "'");
const pages = files('dist')
	.filter((f) => f.endsWith('.html') && !/\/(pagefind|_astro)\//.test(f))
	.map((f) => {
		// The site's CSP allows no inline script: Starlight's few (sidebar scroll memory, the search
		// shortcut hint) are progressive enhancements and go; JSON-LD would stay.
		const html = readFileSync(f, 'utf8').replace(/<script(?![^>]*\bsrc=)(?![^>]*application\/ld\+json)[^>]*>[\s\S]*?<\/script>/g, '');
		writeFileSync(f, html);
		const path = '/' + relative('dist', f).replace(/(\/index)?\.html$/, '');
		const lang = attr(html, /<html lang="([^"]+)"/);
		return {
			path,
			lang,
			title: attr(html, /<meta property="og:title" content="([^"]*)"/),
			// a page's own description; the site-wide one means it has none
			description: ((d) => (d === DESCRIPTIONS[lang] ? '' : d))(attr(html, /<meta name="description" content="([^"]*)"/)),
			// the sidebar group that holds the page's link (every group is open, so the one with aria-current)
			eyebrow: html.split('<details').find((g) => g.includes('aria-current="page"'))?.match(/<span class="large"[^>]*>([^<]+)<\/span>/)?.[1]
				// the API reference's operation pages sit below its one sidebar link
				?? (path.startsWith(`${BASES[lang]}/${pageId('referenz/api', lang)}`) ? (lang === 'en' ? 'Reference' : 'Referenz') : 'Docs'),
			alternates: Object.fromEntries([...html.matchAll(/<link rel="alternate" hreflang="([^"]+)" href="([^"]+)"/g)].map((m) => [m[1], m[2]])),
		};
	})
	.sort((a, b) => a.path.localeCompare(b.path));
writeFileSync('dist/pages.json', JSON.stringify(pages, null, 1) + '\n');
console.log(`docs: ${pages.length} pages (${pages.filter((p) => p.lang === 'de').length} de, ${pages.filter((p) => p.lang === 'en').length} en)`);
