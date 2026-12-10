import { resolve } from 'node:path';

import * as pagefind from 'pagefind';

/** Indexes the built site; only elements marked data-pagefind-body are searched. */
async function main(): Promise<void> {
    const dist = resolve(import.meta.dirname, '..', 'dist');
    const { index, errors } = await pagefind.createIndex({});

    if (!index) {
        throw new Error(`search: ${errors.join(', ')}`);
    }

    const added = await index.addDirectory({ path: dist });

    if (added.errors.length > 0) {
        throw new Error(`search: ${added.errors.join(', ')}`);
    }

    await index.writeFiles({ outputPath: resolve(dist, 'pagefind') });
    await pagefind.close();

    console.log(`search: indexed ${added.page_count} pages.`);
}

await main();
