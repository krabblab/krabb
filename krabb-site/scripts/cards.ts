import { createHash } from 'node:crypto';
import { existsSync, readdirSync, readFileSync, statSync, writeFileSync } from 'node:fs';
import { join, resolve } from 'node:path';

import { origin } from '../site.config.ts';

// Telegram, Facebook, LinkedIn, X and Slack keep a link's image under its address, so a card
// redrawn at the same address never reaches a share. Each card address carries a hash of the
// image itself, which changes exactly when the picture does, whatever changed it.

function* pages(dir: string): Generator<string> {
    for (const name of readdirSync(dir)) {
        const path = join(dir, name);

        if (statSync(path).isDirectory()) {
            yield* pages(path);
        } else if (name.endsWith('.html')) {
            yield path;
        }
    }
}

const dist = resolve(import.meta.dirname, '..', 'dist');
const escaped = origin.replace(/[.*+?^${}()|[\]\\]/g, '\\$&');
const card = new RegExp(`${escaped}(/og/[^"'?#\\s]+\\.png)(?=["'])`, 'g');
const hashes = new Map<string, string>();

function version(path: string): string {
    const known = hashes.get(path);

    if (known) {
        return known;
    }

    // Page addresses are percent-encoded; the built file keeps its plain name.
    const file = join(dist, decodeURIComponent(path));

    if (!existsSync(file)) {
        throw new Error(`cards: ${path} is linked but was not built.`);
    }

    const hash = createHash('sha256').update(readFileSync(file)).digest('hex').slice(0, 12);

    hashes.set(path, hash);

    return hash;
}

let stamped = 0;

for (const page of pages(dist)) {
    const html = readFileSync(page, 'utf8');
    const next = html.replace(card, (_, path: string) => `${origin}${path}?v=${version(path)}`);

    if (next !== html) {
        writeFileSync(page, next);
        stamped += 1;
    }
}

console.log(`cards: ${hashes.size} images versioned on ${stamped} pages.`);
