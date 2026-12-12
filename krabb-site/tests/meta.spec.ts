import { createHash } from 'node:crypto';
import { readdirSync, readFileSync, statSync } from 'node:fs';
import { join, relative, resolve } from 'node:path';

import { expect, test } from '@playwright/test';

const dist = resolve(import.meta.dirname, '..', 'dist');

function* pages(dir: string): Generator<string> {
    for (const name of readdirSync(dir)) {
        const path = join(dir, name);

        if (statSync(path).isDirectory()) {
            if (name !== 'pagefind' && name !== '_astro') {
                yield* pages(path);
            }
        } else if (name.endsWith('.html')) {
            yield path;
        }
    }
}

function meta(html: string, key: string): string | undefined {
    const match = new RegExp(`<meta (?:property|name)="${key}" content="([^"]*)"`).exec(html);

    return match?.[1];
}

/** Width and height from a PNG's IHDR chunk. */
function size(file: string): [number, number] {
    const head = readFileSync(file).subarray(16, 24);

    return [head.readUInt32BE(0), head.readUInt32BE(4)];
}

const required = [
    'og:title', 'og:description', 'og:type', 'og:url', 'og:image', 'og:image:width', 'og:image:height',
    'og:image:type', 'og:image:alt', 'og:site_name', 'og:locale',
    'twitter:card', 'twitter:title', 'twitter:description', 'twitter:image',
];

test('every page has complete Open Graph and Twitter tags with a fitting image', () => {
    const problems: string[] = [];

    for (const file of pages(dist)) {
        const html = readFileSync(file, 'utf8');
        const page = `/${relative(dist, file)}`;

        if (html.includes('http-equiv="refresh"')) {
            continue;
        }

        for (const key of required) {
            if (!meta(html, key)) {
                problems.push(`${page}: no ${key}`);
            }
        }

        const image = meta(html, 'og:image');

        if (image) {
            const path = join(dist, new URL(image).pathname);
            const [width, height] = size(path);

            if (width !== 1200 || height !== 630) {
                problems.push(`${page}: image is ${width} × ${height}`);
            }

            if (statSync(path).size > 300 * 1024) {
                problems.push(`${page}: image is over 300 KB`);
            }

            // Apps keep a link's image by its address, so the address must change with the picture.
            const hash = createHash('sha256').update(readFileSync(path)).digest('hex').slice(0, 12);

            if (new URL(image).searchParams.get('v') !== hash) {
                problems.push(`${page}: image address does not carry its hash ${hash}`);
            }

            if (meta(html, 'twitter:image') !== image) {
                problems.push(`${page}: twitter:image differs from og:image`);
            }
        }

        const title = /<title>([^<]*)<\/title>/.exec(html)?.[1] ?? '';
        const description = meta(html, 'description') ?? '';

        if (title.length >= 60) {
            problems.push(`${page}: title has ${title.length} characters`);
        }

        if (description.length >= 160 || description.length === 0) {
            problems.push(`${page}: description has ${description.length} characters`);
        }

        if (meta(html, 'og:type') === 'article' && !meta(html, 'article:published_time')) {
            problems.push(`${page}: article without published time`);
        }
    }

    expect(problems).toEqual([]);
});

test('icons and the web manifest are present', () => {
    for (const file of ['favicon.svg', 'favicon-32.png', 'apple-touch-icon.png', 'icon-512.png', 'icon-maskable.png', 'site.webmanifest']) {
        expect(statSync(join(dist, file)).size, file).toBeGreaterThan(0);
    }

    expect(size(join(dist, 'favicon-32.png'))).toEqual([32, 32]);
    expect(size(join(dist, 'apple-touch-icon.png'))).toEqual([180, 180]);
    expect(size(join(dist, 'icon-maskable.png'))).toEqual([512, 512]);
});

test('the post is in the feed and the agent files exist', () => {
    expect(readFileSync(join(dist, 'rss.xml'), 'utf8')).toContain('/blog/welcome-krabb/');
    expect(readFileSync(join(dist, 'llms.txt'), 'utf8')).toContain('/docs/concepts/');
    expect(readFileSync(join(dist, 'llms-full.txt'), 'utf8')).toContain('# Workflows');
});
