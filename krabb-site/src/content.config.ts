import { defineCollection } from 'astro:content';
import { glob } from 'astro/loaders';
import { z } from 'astro/zod';

import { site } from '../site.config.ts';
import { sceneNames } from './components/cover/scenes.ts';
import { outfitNames } from './components/pinch/outfits.ts';
import { poseNames } from './components/pinch/poses.ts';
import { docsLoader } from './lib/docs-loader.ts';
import { documentLoader } from './lib/document-loader.ts';

const small = new Set(['a', 'an', 'and', 'as', 'at', 'but', 'by', 'for', 'in', 'of', 'on', 'or', 'the', 'to', 'vs', 'with']);

/** Title Case as COPYWRITING.md asks: every major word starts with a capital. */
function titleCase(title: string): boolean {
    return title.split(/\s+/).every((word, index) => {
        const letters = word.replace(/^[^A-Za-z]+/, '');

        if (letters === '' || /\d/.test(word) || /^[a-z]+[A-Z.]/.test(letters)) {
            return true;
        }

        return (index > 0 && small.has(letters.toLowerCase())) || /^[A-Z]/.test(letters);
    });
}

const authors = Object.keys(site.authors) as [string, ...string[]];
const tags = site.tags as [string, ...string[]];

const blog = defineCollection({
    loader: glob({
        base: '../krabb-blog',
        pattern: '*/index.md',
        generateId: ({ entry }) => entry.split('/')[0] ?? entry,
    }),
    schema: z.object({
        title: z.string().refine(titleCase, 'title must be in Title Case'),
        date: z.coerce.date(),
        summary: z.string().max(199),
        author: z.enum(authors),
        tags: z.array(z.enum(tags)).optional(),
        cover: z.object({
            variant: z.enum(sceneNames),
            title: z.string().max(24).optional(),
            kicker: z.string().optional(),
            pinch: z.enum(poseNames).optional(),
            outfit: z.enum(outfitNames).optional(),
        }),
        draft: z.boolean().optional(),
    }),
});

const docs = defineCollection({
    loader: docsLoader(),
    schema: z.object({
        title: z.string(),
        description: z.string(),
        version: z.string(),
        slug: z.string(),
        path: z.string(),
    }),
});

const pages = defineCollection({
    loader: documentLoader(),
    schema: z.object({
        title: z.string(),
        description: z.string(),
        file: z.string(),
    }),
});

export const collections = { blog, docs, pages };
