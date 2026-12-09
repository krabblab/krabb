import { createHash } from 'node:crypto';
import { readdirSync, readFileSync } from 'node:fs';
import { join, relative, resolve, sep } from 'node:path';
import { pathToFileURL } from 'node:url';

import nav from '../../docs.nav.ts';
import { versions, type Version } from './versions.ts';

import type { Loader, LoaderContext } from 'astro/loaders';

const pipeline = [
    'src/lib/remark-guide.ts',
    'src/lib/rehype-blocks.ts',
    'src/lib/callouts.ts',
    'src/lib/hast.ts',
    'src/lib/versions.ts',
    'site.config.ts',
    'astro.config.ts',
    'pnpm-lock.yaml',
];
const root = resolve(process.cwd(), '..');

/** A digest of the Markdown pipeline, so changing a plugin renders every guide again. */
function pipelineDigest(): string {
    const hash = createHash('sha256');

    for (const file of pipeline) {
        hash.update(readFileSync(resolve(process.cwd(), file)));
    }

    return hash.digest('hex');
}

function slugOf(file: string): string {
    return file === 'README.md' ? 'index' : file.slice(0, -3);
}

/** `main` must list every guide in docs.nav.ts, so a new guide is never left out. */
function checkNav(guides: string[]): void {
    const listed = new Set(nav.flatMap((group) => group.slugs));
    const missing = guides.filter((slug) => slug !== 'index' && !listed.has(slug));

    if (missing.length > 0) {
        const files = missing.map((slug) => `krabb-docs/${slug}.md`).join(', ');

        throw new Error(`docs: add ${files} to krabb-site/docs.nav.ts.`);
    }
}

async function loadFile(
    context: LoaderContext,
    version: Version,
    file: string,
    digestBase: string,
): Promise<string> {
    const path = join(version.dir, file);
    const slug = slugOf(file);
    const id = `${version.id}/${slug}`;
    const body = readFileSync(path, 'utf8');
    const digest = context.generateDigest(`${digestBase}:${version.latest}:${version.ref}:${body}`);
    const existing = context.store.get(id);

    if (existing?.digest === digest) {
        return id;
    }

    const rendered = await context.renderMarkdown(body, { fileURL: pathToFileURL(path) });
    const matter = (rendered.metadata?.frontmatter ?? {}) as { title?: string; description?: string };

    const data = await context.parseData({
        id,
        data: {
            title: matter.title ?? slug,
            description: matter.description ?? '',
            version: version.id,
            slug,
            path: relative(root, path).split(sep).join('/').replace(/^krabb-site\/\.cache\/docs\/[^/]+\//, ''),
        },
    });

    context.store.set({ id, data, body, rendered, digest });

    return id;
}

async function loadVersion(context: LoaderContext, version: Version, digestBase: string): Promise<string[]> {
    const files = readdirSync(version.dir).filter((name) => name.endsWith('.md')).sort();

    if (version.status === 'main') {
        checkNav(files.map(slugOf));
    }

    const ids: string[] = [];

    for (const file of files) {
        ids.push(await loadFile(context, version, file, digestBase));
    }

    return ids;
}

/**
 * Feeds the `docs` collection from every extracted version of krabb-docs, with ids
 * `<version>/<slug>`. Tagged versions are immutable, so their entries come from the
 * content cache unless the Markdown pipeline changed.
 */
export function docsLoader(): Loader {
    return {
        name: 'krabb-docs',

        load: async (context) => {
            const digestBase = pipelineDigest();
            const keep = new Set<string>();

            for (const version of versions()) {
                for (const id of await loadVersion(context, version, digestBase)) {
                    keep.add(id);
                }
            }

            for (const id of context.store.keys()) {
                if (!keep.has(id)) {
                    context.store.delete(id);
                }
            }

            const main = versions().find((version) => version.status === 'main');

            if (!main || !context.watcher) {
                return;
            }

            // `main` is read live, so editing a guide in development refreshes its page.
            context.watcher.add(main.dir);

            context.watcher.on('change', (changed) => {
                if (changed.startsWith(main.dir + sep) && changed.endsWith('.md')) {
                    void loadFile(context, main, relative(main.dir, changed), pipelineDigest());
                }
            });
        },
    };
}
