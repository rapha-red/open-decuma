// The language of this build and how a page's address maps between the twins. Content files have
// the same path under de/ and en/ (the twin check, scripts/docs-twins.py); the German path is the
// German address, the English address renames segments by EN below.
export const LANG = process.env.DOCS_LANG === 'en' ? 'en' : 'de';
export const SITE = 'https://decuma.de';
export const BASES = { de: '/docs', en: '/en/docs' };
export const BASE = BASES[LANG];
/** The description of a page that has none of its own (the social card then has no subtitle). */
export const DESCRIPTIONS = {
	de: 'Dokumentation von OpenDecuma: Buchhaltung und Steuern, Open Source, API-first, bereit für Agents.',
	en: 'OpenDecuma documentation: bookkeeping and tax, open source, API-first, ready for agents.',
};
const EN = {
	anleitungen: 'guides',
	entwickler: 'developers',
	referenz: 'reference',
	schnellstart: 'quickstart',
	architektur: 'architecture',
	verifikation: 'verification',
	abdeckung: 'coverage',
	'app-vertrag': 'app-contract',
};
/** The page id (address below the base) of a content path such as `entwickler/index.md`, in a language. */
export function pageId(path, lang = LANG) {
	const key = path.replace(/\.mdx?$/, '').replace(/(^|\/)index$/, '') || 'index';
	return lang === 'en' && key !== 'index' ? key.split('/').map((s) => EN[s] ?? s).join('/') : key;
}
/** The German key of an address below a base, in a language (the inverse of pageId). */
export function keyOf(id, lang) {
	if (lang !== 'en') return id;
	const back = Object.fromEntries(Object.entries(EN).map(([k, v]) => [v, k]));
	return id.split('/').map((s) => back[s] ?? s).join('/');
}
/** The absolute address of the page at `id` (below this build's base) in language `to`. */
export function twinUrl(id, to) {
	const key = keyOf(id, LANG);
	const target = pageId(key === 'index' ? 'index' : key, to);
	return SITE + BASES[to] + (target === 'index' || target === '' ? '' : '/' + target);
}
export const API_BASE = pageId('referenz/api');
