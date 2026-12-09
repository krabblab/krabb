import { execFileSync } from 'node:child_process';
import { existsSync, mkdirSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import { dirname, join, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';

import { site } from '../site.config.ts';

import type { Version } from '../src/lib/versions.ts';

const here = dirname(fileURLToPath(import.meta.url));
const root = resolve(here, '..', '..');
const cache = resolve(here, '..', '.cache', 'docs');
const tagPattern = /^v(\d+)\.(\d+)\.(\d+)(-[0-9A-Za-z.-]+)?$/;

function git(...args: string[]): string {
    return execFileSync('git', args, { cwd: root, encoding: 'utf8' }).trim();
}

interface Tag {
    name: string;
    major: number;
    minor: number;
    patch: number;
    pre: string;
}

function parse(name: string): Tag | undefined {
    const match = tagPattern.exec(name);

    if (!match) {
        return undefined;
    }

    return {
        name,
        major: Number(match[1]),
        minor: Number(match[2]),
        patch: Number(match[3]),
        pre: match[4] ?? '',
    };
}

function compare(a: Tag, b: Tag): number {
    const order = b.major - a.major || b.minor - a.minor || b.patch - a.patch;

    if (order !== 0) {
        return order;
    }

    // A release sorts above its own candidates.
    if (a.pre === '' || b.pre === '') {
        return a.pre === '' ? -1 : 1;
    }

    return b.pre.localeCompare(a.pre, 'en', { numeric: true });
}

function releaseTags(): Tag[] {
    const tags = git('tag', '--list', 'v*')
        .split('\n')
        .map(parse)
        .filter((tag): tag is Tag => tag !== undefined)
        .filter((tag) => tag.pre === '')
        .sort(compare);

    // One version per minor release, its newest patch: the docs follow vX.Y, not every vX.Y.Z.
    const seen = new Set<string>();

    return tags.filter((tag) => {
        const minor = `${tag.major}.${tag.minor}`;

        if (seen.has(minor)) {
            return false;
        }

        seen.add(minor);
        return true;
    });
}

/** Extracts a tag's guides once: tags are immutable, so the commit is the cache key. */
function extract(tag: Tag, commit: string): boolean {
    const target = join(cache, tag.name);
    const stamp = join(target, '.commit');

    if (existsSync(stamp) && readFileSync(stamp, 'utf8') === commit) {
        return true;
    }

    const listing = git('ls-tree', '--name-only', tag.name, 'krabb-docs/');

    if (listing === '') {
        console.warn(`docs: ${tag.name} has no krabb-docs/, so it is skipped.`);
        return false;
    }

    rmSync(target, { recursive: true, force: true });
    mkdirSync(target, { recursive: true });

    const archive = execFileSync('git', ['archive', '--format=tar', tag.name, 'krabb-docs'], {
        cwd: root,
        maxBuffer: 64 * 1024 * 1024,
    });

    execFileSync('tar', ['-x', '-C', target], { input: archive });
    writeFileSync(stamp, commit);
    console.log(`docs: extracted ${tag.name}.`);

    return true;
}

function main(): void {
    mkdirSync(cache, { recursive: true });

    const versions: Version[] = [];

    for (const tag of releaseTags()) {
        const commit = git('rev-list', '-n', '1', tag.name);

        if (!extract(tag, commit)) {
            continue;
        }

        const minor = `v${tag.major}.${tag.minor}`;

        versions.push({
            id: minor,
            label: minor,
            ref: tag.name,
            release: tag.name,
            commit,
            status: 'stable',
            latest: versions.length === 0,
            dir: join(cache, tag.name, 'krabb-docs'),
        });
    }

    // Edge is the default branch: the docs for changes no release carries yet. A preview can
    // point it at another checkout's krabb-docs, such as a docs pull request's worktree.
    const edgeDir = process.env['DOCS_EDGE_DIR'] ? resolve(process.env['DOCS_EDGE_DIR']) : join(root, 'krabb-docs');

    versions.push({
        id: 'edge',
        label: 'Edge',
        ref: site.branch,
        commit: git('rev-parse', 'HEAD'),
        status: 'edge',
        latest: versions.length === 0,
        dir: edgeDir,
    });

    writeFileSync(join(cache, 'versions.json'), `${JSON.stringify(versions, null, 4)}\n`);
    console.log(`docs: ${versions.map((version) => version.id).join(', ')}.`);
}

main();
