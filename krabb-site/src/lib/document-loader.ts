import { readFileSync } from 'node:fs';
import { resolve } from 'node:path';
import { pathToFileURL } from 'node:url';

import { site } from '../../site.config.ts';

import type { Loader } from 'astro/loaders';

/** Root documents that can become site pages; the optional ones sit behind a flag. */
const documents = [
    {
        id: 'changelog',
        file: 'CHANGELOG.md',
        enabled: site.features.changelog,
        description: 'What changed in each Krabb release.',
    },
    {
        id: 'roadmap',
        file: 'ROADMAP.md',
        enabled: site.features.roadmap,
        description: 'What comes next for Krabb, release by release.',
    },
    {
        id: 'privacy',
        file: 'PRIVACY.md',
        enabled: true,
        description: 'What the Krabb website does with your data: no cookies, no analytics.',
    },
];

/** Loads the root documents as pages, the changelog and roadmap when their flags are on. */
export function documentLoader(): Loader {
    return {
        name: 'krabb-documents',

        load: async (context) => {
            context.store.clear();

            for (const document of documents.filter((entry) => entry.enabled)) {
                const path = resolve(process.cwd(), '..', document.file);
                const body = readFileSync(path, 'utf8');
                const rendered = await context.renderMarkdown(body, { fileURL: pathToFileURL(path) });
                const title = /^#\s+(.+)$/m.exec(body)?.[1] ?? document.id;

                const data = await context.parseData({
                    id: document.id,
                    data: { title, description: document.description, file: document.file },
                });

                context.store.set({ id: document.id, data, body, rendered });
            }
        },
    };
}
