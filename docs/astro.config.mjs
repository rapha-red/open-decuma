// OpenDecuma docs (Starlight). One build per language: DOCS_LANG=de (base /docs, the default) or
// en (base /en/docs); `npm run build` (build.mjs) runs both and writes the page list.
import { defineConfig } from 'astro/config';
import starlight from '@astrojs/starlight';
import starlightOpenAPI from 'starlight-openapi';
import { LANG, BASE, API_BASE, SITE, pageId } from './src/site.mjs';

const de = LANG === 'de';
// The API reference is one sidebar link: its overview lists every operation (551 links on every
// page cost 200 KB each).
const api = { label: 'API', link: `/${API_BASE}` };
const t = (d, e) => (de ? d : e);
const group = (label, items) => ({ label, items: items.map((k) => (typeof k === 'string' ? { slug: pageId(k) } : k)) });

export default defineConfig({
	site: SITE,
	base: BASE,
	outDir: `./dist${BASE}`,
	trailingSlash: 'never',
	build: { format: 'directory', assets: '_astro' },
	// No inline script (the site's CSP is script-src 'self').
	vite: { build: { assetsInlineLimit: 0 } },
	integrations: [
		starlight({
			title: 'OpenDecuma Docs',
			description: t(
				'Dokumentation von OpenDecuma: Buchhaltung und Steuern, Open Source, API-first, bereit für Agents.',
				'OpenDecuma documentation: bookkeeping and tax, open source, API-first, ready for agents.',
			),
			logo: { src: './assets/opendecuma.svg', replacesTitle: true },
			favicon: '/icon.svg',
			locales: { root: { label: t('Deutsch', 'English'), lang: LANG } },
			social: [{ icon: 'github', label: 'GitHub', href: 'https://github.com/rapha-red/open-decuma' }],
			customCss: ['./src/styles/brand.css'],
			disable404Route: true,
			credits: false,
			expressiveCode: { themes: ['github-light'], useStarlightDarkModeSwitch: false, useStarlightUiThemeColors: false },
			components: {
				Head: './src/components/Head.astro',
				SocialIcons: './src/components/SocialIcons.astro',
				ThemeSelect: './src/components/Empty.astro',
				ThemeProvider: './src/components/Empty.astro',
			},
			plugins: [
				starlightOpenAPI([
					{
						base: API_BASE,
						schema: './node_modules/.openapi.json', // build.mjs: ../openapi/openapi.json, boolean schemas as {}
												// curl only: one snippet per operation keeps the pages small.
						snippets: { operation: { clients: { shell: ['curl'] } } },
					},
				]),
			],
			sidebar: [
				group('Start', ['index', 'start/schnellstart', 'start/demo']),
				group('Self-Hosting', ['self-hosting/index', 'self-hosting/backup', 'self-hosting/updates']),
				group(t('Anleitungen', 'Guides'), ['belege', 'bank', 'ustva', 'zm', 'jahresabschluss'].map((s) => `anleitungen/${s}`)),
				group(t('Entwickler', 'Developers'), ['index', 'rest', 'app-vertrag', 'cli', 'mcp', 'sdks', 'ports-hooks', 'architektur', 'verifikation'].map((s) => `entwickler/${s}`)),
				group(t('Referenz', 'Reference'), [api, 'referenz/cli', 'referenz/mcp', 'referenz/abdeckung']),
			],
		}),
	],
});
