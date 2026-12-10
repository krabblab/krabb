import { readFileSync } from 'node:fs';
import { resolve } from 'node:path';

export interface Version {
    id: string;
    label: string;
    /** The Git ref that links to GitHub use: a release tag, or the branch the docs follow. */
    ref: string;
    /** The full release a minor's docs come from, such as v0.1.0; Next has none. */
    release?: string | undefined;
    commit: string;
    status: 'stable' | 'next';
    latest: boolean;
    /** Read from this checkout, so it is watched in development and checked against the nav. */
    live?: boolean | undefined;
    /** Absolute folder holding this version's guides. */
    dir: string;
}

const manifest = resolve(process.cwd(), '.cache', 'docs', 'versions.json');

let loaded: Version[] | undefined;

export function versions(): Version[] {
    if (loaded) {
        return loaded;
    }

    try {
        loaded = JSON.parse(readFileSync(manifest, 'utf8')) as Version[];
    } catch {
        throw new Error('docs: .cache/docs/versions.json is missing. Run `pnpm docs` first.');
    }

    return loaded;
}

export function latest(): Version {
    const found = versions().find((version) => version.latest);

    if (!found) {
        throw new Error('docs: versions.json names no latest version.');
    }

    return found;
}

export function version(id: string): Version {
    const found = versions().find((entry) => entry.id === id);

    if (!found) {
        throw new Error(`docs: unknown docs version ${id}.`);
    }

    return found;
}

/** The URL prefix of a version: the latest stable lives at the docs root. */
export function prefix(entry: Version): string {
    return entry.latest ? '/docs/' : `/docs/${entry.id}/`;
}

/** A guide's URL in a version; the README is the version's home. */
export function guideUrl(entry: Version, slug: string): string {
    return slug === 'index' ? prefix(entry) : `${prefix(entry)}${slug}/`;
}

/** A guide's raw Markdown URL, next to its page. */
export function rawUrl(entry: Version, slug: string): string {
    return `${prefix(entry).replace(/\/$/, '')}/${slug}.md`;
}

/** The latest stable release in full, such as v0.1.0, for machine-readable metadata. */
export function releaseFull(): string {
    const stable = versions().find((entry) => entry.status === 'stable' && entry.latest);

    return stable?.release ?? 'Mainline';
}

/** The release as people read it on the site, such as v0.1: patch numbers stay on GitHub. */
export function releaseLabel(): string {
    return releaseFull().replace(/^(v\d+\.\d+)\.\d+.*$/, '$1');
}
