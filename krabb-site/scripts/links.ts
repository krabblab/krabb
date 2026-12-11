import { existsSync, readdirSync, readFileSync, statSync } from 'node:fs';
import { join, relative, resolve } from 'node:path';

/** Fails when an internal link or #anchor in the built site points at nothing. */
const dist = resolve(import.meta.dirname, '..', 'dist');
const ids = new Map<string, Set<string>>();
const failures: string[] = [];

function* pages(dir: string): Generator<string> {
    for (const name of readdirSync(dir)) {
        const path = join(dir, name);

        if (statSync(path).isDirectory()) {
            if (name !== 'pagefind') {
                yield* pages(path);
            }
        } else if (name.endsWith('.html')) {
            yield path;
        }
    }
}

function target(pathname: string): string | undefined {
    const path = join(dist, decodeURIComponent(pathname));

    for (const candidate of [path, join(path, 'index.html'), `${path}.html`]) {
        if (existsSync(candidate) && statSync(candidate).isFile()) {
            return candidate;
        }
    }

    return undefined;
}

function anchors(file: string): Set<string> {
    let found = ids.get(file);

    if (!found) {
        const html = readFileSync(file, 'utf8');

        found = new Set([...html.matchAll(/\sid="([^"]+)"/g)].map((match) => match[1]!));
        ids.set(file, found);
    }

    return found;
}

for (const page of pages(dist)) {
    const html = readFileSync(page, 'utf8');
    const from = `/${relative(dist, page).replace(/index\.html$/, '')}`;

    for (const match of html.matchAll(/\s(?:href|src)="([^"]+)"/g)) {
        const raw = match[1]!.replaceAll('&amp;', '&');

        if (/^(https?:|mailto:|data:|javascript:)/.test(raw) || raw.startsWith('//')) {
            continue;
        }

        const url = new URL(raw, `https://site${from}`);
        const file = target(url.pathname);

        if (!file) {
            failures.push(`${from} → ${raw}: no such page`);
            continue;
        }

        const hash = decodeURIComponent(url.hash.slice(1));

        if (hash && hash !== 'top' && file.endsWith('.html') && !anchors(file).has(hash)) {
            failures.push(`${from} → ${raw}: no #${hash} there`);
        }
    }
}

if (failures.length > 0) {
    console.error(`links: ${failures.length} broken:\n  ${failures.join('\n  ')}`);
    process.exit(1);
}

console.log('links: every internal link and anchor resolves.');
