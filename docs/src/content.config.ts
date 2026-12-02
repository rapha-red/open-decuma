import { defineCollection } from 'astro:content';
import { glob } from 'astro/loaders';
import { docsSchema } from '@astrojs/starlight/schema';
import { LANG, pageId } from './site.mjs';

// This build's language only: src/content/docs/<lang>/, ids in the language's addresses.
export const collections = {
	docs: defineCollection({
		loader: glob({ base: `./src/content/docs/${LANG}`, pattern: '**/[^_]*.{md,mdx}', generateId: ({ entry }) => pageId(entry) }),
		schema: docsSchema(),
	}),
};
