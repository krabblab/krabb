import { readFileSync } from 'node:fs';
import { resolve } from 'node:path';
import { pathToFileURL } from 'node:url';

import { site } from '../../site.config.ts';

import type { Loader } from 'astro/loaders';

/**
 * COMPATIBILITY.md as people choosing a platform need it. The file also tells contributors how
 * to record a check, which the page leaves out, and only a ticked box becomes a check mark.
 */
export function compatibility(body: string): string {
    const checks = body.split('\n').filter((line) => line.startsWith('- **'));

    const tables = body
        .split(/\n{2,}/)
        .filter((block) => block.startsWith('|'))
        .map((block) => block.replaceAll('[x]', '✓&nbsp;Yes').replaceAll('[ ]', 'Not&nbsp;yet'));

    if (tables.length === 0 || checks.length === 0) {
        throw new Error('COMPATIBILITY.md has no table or no list of checks.');
    }

    return [
        '# Compatibility',
        'Where Krabb has been checked by a person on a real installation. A build or an automated '
            + 'test alone does not count.',
        ...tables,
        '## What Each Check Covers',
        checks.join('\n'),
    ].join('\n\n');
}

/** Root documents that can become site pages; the optional ones sit behind a flag. */
export const documents = [
    {
        id: 'changelog',
        title: 'Changelog',
        file: 'CHANGELOG.md',
        enabled: site.features.changelog,
        description: 'What changed in each Krabb release.',
    },
    {
        id: 'roadmap',
        title: 'Roadmap',
        file: 'ROADMAP.md',
        enabled: site.features.roadmap,
        description: 'What comes next for Krabb, release by release.',
    },
    {
        id: 'privacy',
        title: 'Privacy',
        file: 'PRIVACY.md',
        enabled: true,
        description: 'What the Krabb website does with your data: no cookies, no analytics.',
    },
    {
        id: 'compatibility',
        title: 'Compatibility',
        file: 'COMPATIBILITY.md',
        enabled: true,
        description: 'The systems and architectures Krabb has been checked on.',
        page: compatibility,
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
                const source = readFileSync(path, 'utf8');
                const body = 'page' in document ? document.page(source) : source;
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
