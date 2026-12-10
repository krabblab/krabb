import { dirname, posix, relative, resolve, sep } from 'node:path';

import { toString } from 'mdast-util-to-string';
import { visit } from 'unist-util-visit';

import { site } from '../../site.config.ts';
import { guideUrl, latest, rawUrl, versions, type Version } from './versions.ts';

import type { Heading, Root, RootContent } from 'mdast';
import type { VFile } from 'vfile';

interface Frontmatter {
    title?: string;
    description?: string;
}

/** Finds the docs version a file belongs to, from the folder it was read from. */
function owner(path: string): Version | undefined {
    return versions().find((entry) => path.startsWith(entry.dir + sep));
}

function frontmatter(file: VFile): Frontmatter {
    const data = file.data as { astro?: { frontmatter?: Frontmatter } };

    data.astro ??= {};
    data.astro.frontmatter ??= {};

    return data.astro.frontmatter;
}

function takeTitle(tree: Root, matter: Frontmatter): void {
    const index = tree.children.findIndex(
        (node) => node.type === 'heading' && node.depth === 1);

    if (index === -1) {
        return;
    }

    matter.title = toString(tree.children[index]);
    tree.children.splice(index, 1);
}

function takeDescription(tree: Root, matter: Frontmatter): void {
    const paragraph = tree.children.find((node) => node.type === 'paragraph');

    if (paragraph) {
        matter.description = toString(paragraph).replace(/\s+/g, ' ').trim();
    }
}

/** The page actions sit right after the lead paragraph, as on the docs board. */
function addActions(tree: Root, entry: Version, from: string, slug: string): void {
    const lead = tree.children.findIndex((node) => node.type === 'paragraph');
    // Fixes to released docs land on the default branch, and Next's changes on its own branch.
    const edit = `${site.repo}/edit/${entry.status === 'next' ? site.next : site.branch}/${from}`;

    const html = '<div class="doc-actions">'
        + `<button type="button" class="btn btn-ghost js-only" data-copy data-copy-url="${rawUrl(entry, slug)}" `
        + 'data-copied="Copied" data-fallback="Copy failed. Open the Markdown and copy it from there.">Copy Markdown</button>'
        + `<a href="${edit}" class="btn btn-ghost">Edit on GitHub</a>`
        + '</div>';

    tree.children.splice(lead + 1, 0, { type: 'html', value: html });
}

/** The page renders its own contents list, so the hand-written one goes. */
function dropContents(tree: Root): void {
    const start = tree.children.findIndex((node) =>
        node.type === 'heading'
        && node.depth === 2
        && toString(node).trim().toLowerCase() === 'table of contents');

    if (start === -1) {
        return;
    }

    let end = start + 1;

    while (end < tree.children.length) {
        const node: RootContent | undefined = tree.children[end];

        if (node?.type === 'heading' && (node as Heading).depth <= 2) {
            break;
        }

        end += 1;
    }

    tree.children.splice(start, end - start);
}

/** Maps a guide-relative link to the site, or to GitHub at the version's ref. */
function rewrite(url: string, entry: Version, from: string): string {
    if (/^[a-z][a-z0-9+.-]*:/i.test(url) || url.startsWith('#') || url.startsWith('/')) {
        return url;
    }

    const [path = '', hash] = url.split('#', 2);
    const anchor = hash === undefined ? '' : `#${hash}`;
    const target = posix.normalize(posix.join(posix.dirname(from), path));

    if (target.startsWith('krabb-docs/') && !target.slice(11).includes('/')) {
        const name = target.slice(11);

        if (name === 'README.md') {
            return `${guideUrl(entry, 'index')}${anchor}`;
        }

        if (name.endsWith('.md')) {
            return `${guideUrl(entry, name.slice(0, -3))}${anchor}`;
        }
    }

    const kind = path.endsWith('/') ? 'tree' : 'blob';

    return `${site.repo}/${kind}/${entry.ref}/${target}${anchor}`;
}

/** The repository root, where the site's root documents, such as PRIVACY.md, live. */
const repository = resolve(process.cwd(), '..');

function relink(tree: Root, entry: Version, from: string): void {
    visit(tree, ['link', 'definition', 'image'], (node) => {
        if ('url' in node && typeof node.url === 'string') {
            node.url = rewrite(node.url, entry, from);
        }
    });
}

/**
 * Turns a GitHub guide into a site page: the title and description move to frontmatter,
 * the hand-written contents list goes, and links point at the same version on the site.
 * Root documents, such as the changelog, keep their content and get only the links, which
 * point at the current release's docs.
 */
export default function remarkGuide() {
    return (tree: Root, file: VFile): void => {
        if (file.path && dirname(file.path) === repository) {
            relink(tree, latest(), posix.basename(file.path));

            return;
        }

        const entry = file.path ? owner(file.path) : undefined;

        if (!entry || !file.path) {
            return;
        }

        const matter = frontmatter(file);
        const from = posix.join('krabb-docs', relative(entry.dir, file.path).split(sep).join('/'));

        const name = from.slice('krabb-docs/'.length);
        const slug = name === 'README.md' ? 'index' : name.replace(/\.md$/, '');

        takeTitle(tree, matter);
        takeDescription(tree, matter);
        dropContents(tree);
        addActions(tree, entry, from, slug);

        relink(tree, entry, from);
    };
}
