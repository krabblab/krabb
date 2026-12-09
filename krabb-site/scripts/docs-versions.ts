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

/** Extracts a ref's guides once per commit: a commit is immutable, so it is the cache key. */
function extract(ref: string, folder: string, commit: string): string | undefined {
    const target = join(cache, folder);
    const stamp = join(target, '.commit');

    if (existsSync(stamp) && readFileSync(stamp, 'utf8') === commit) {
        return join(target, 'krabb-docs');
    }

    const listing = git('ls-tree', '--name-only', commit, 'krabb-docs/');

    if (listing === '') {
        console.warn(`docs: ${ref} has no krabb-docs/, so it is skipped.`);
        return undefined;
    }

    rmSync(target, { recursive: true, force: true });
    mkdirSync(target, { recursive: true });

    const archive = execFileSync('git', ['archive', '--format=tar', commit, 'krabb-docs'], {
        cwd: root,
        maxBuffer: 64 * 1024 * 1024,
    });

    execFileSync('tar', ['-x', '-C', target], { input: archive });
    writeFileSync(stamp, commit);
    console.log(`docs: extracted ${ref}.`);

    return join(target, 'krabb-docs');
}

/** The commit a branch points at, from the remote when fetched, else the local branch. */
function branchCommit(branch: string): string | undefined {
    for (const ref of [`refs/remotes/origin/${branch}`, `refs/heads/${branch}`]) {
        try {
            return git('rev-parse', '--verify', '--quiet', ref);
        } catch {
            continue;
        }
    }

    return undefined;
}

/** The minor release a commit's workspace declares, such as v0.1. */
function workspaceMinor(commit?: string): string | undefined {
    const text = commit ? git('show', `${commit}:Cargo.toml`) : readFileSync(join(root, 'Cargo.toml'), 'utf8');
    const match = /\[workspace\.package\][^[]*?version\s*=\s*"(\d+)\.(\d+)\./.exec(text);

    return match ? `v${match[1]}.${match[2]}` : undefined;
}

/**
 * The branch this checkout builds: a pull request's base, the pushed branch, or the local one.
 * Its guides are read live; the other branch's come from Git.
 */
function liveBranch(): string {
    return process.env['DOCS_BRANCH']
        || process.env['GITHUB_BASE_REF']
        || process.env['GITHUB_REF_NAME']
        || git('rev-parse', '--abbrev-ref', 'HEAD');
}

function main(): void {
    mkdirSync(cache, { recursive: true });

    const versions: Version[] = [];
    const onNext = liveBranch() === site.next;
    const liveDir = process.env['DOCS_DIR'] ? resolve(process.env['DOCS_DIR']) : join(root, 'krabb-docs');
    const head = git('rev-parse', 'HEAD');

    // The default branch carries the current line, so its minor's docs follow it, fixes
    // included, rather than waiting for the next patch tag.
    const mainCommit = onNext ? branchCommit(site.branch) : head;
    const mainMinor = onNext ? (mainCommit ? workspaceMinor(mainCommit) : undefined) : workspaceMinor();

    for (const tag of releaseTags()) {
        const minor = `v${tag.major}.${tag.minor}`;
        const fromMain = versions.length === 0 && minor === mainMinor && mainCommit !== undefined;
        let dir: string | undefined;
        let ref = tag.name;
        let commit = git('rev-list', '-n', '1', tag.name);

        if (fromMain && !onNext) {
            dir = liveDir;
            ref = site.branch;
            commit = head;
        } else if (fromMain) {
            dir = extract(site.branch, site.branch, mainCommit);
            ref = site.branch;
            commit = mainCommit;
        } else {
            dir = extract(tag.name, tag.name, commit);
        }

        if (!dir) {
            continue;
        }

        versions.push({
            id: minor,
            label: minor,
            ref,
            release: tag.name,
            commit,
            status: 'stable',
            latest: versions.length === 0,
            live: dir === liveDir,
            dir,
        });
    }

    // Next is the branch for the coming minor release: the docs for work no release carries
    // yet. A preview can point it at another folder, such as a docs pull request's worktree.
    const nextCommit = onNext ? head : branchCommit(site.next);
    const nextDir = process.env['DOCS_NEXT_DIR']
        ? resolve(process.env['DOCS_NEXT_DIR'])
        : onNext ? liveDir : nextCommit ? extract(site.next, site.next, nextCommit) : undefined;

    if (nextDir && nextCommit) {
        versions.push({
            id: 'next',
            label: 'Next',
            ref: site.next,
            commit: nextCommit,
            status: 'next',
            latest: versions.length === 0,
            live: nextDir === liveDir,
            dir: nextDir,
        });
    }

    writeFileSync(join(cache, 'versions.json'), `${JSON.stringify(versions, null, 4)}\n`);
    console.log(`docs: ${versions.map((version) => `${version.id} from ${version.ref}`).join(', ')}.`);
}

main();
