import { getCollection, type CollectionEntry } from 'astro:content';

import nav from '../../docs.nav.ts';
import { site } from '../../site.config.ts';
import { guideUrl, latest, versions, type Version } from './versions.ts';

export type Guide = CollectionEntry<'docs'>;

export interface NavItem {
    slug: string;
    label: string;
    href: string;
}

export interface NavGroup {
    group: string;
    items: NavItem[];
}

const warned = new Set<string>();

let all: Guide[] | undefined;

export async function guides(): Promise<Guide[]> {
    all ??= await getCollection('docs');

    return all;
}

export async function guidesOf(version: Version): Promise<Guide[]> {
    return (await guides()).filter((guide) => guide.data.version === version.id);
}

/**
 * The sidebar for one version, in docs.nav.ts order. Tagged versions put guides the file
 * does not list under Other, and skip listed slugs they do not have, so old releases build.
 */
export async function navFor(version: Version): Promise<NavGroup[]> {
    const present = new Map((await guidesOf(version)).map((guide) => [guide.data.slug, guide]));

    const item = (slug: string): NavItem | undefined => {
        const guide = present.get(slug);

        return guide && { slug, label: guide.data.title, href: guideUrl(version, slug) };
    };

    const groups = nav
        .map((group) => ({
            group: group.group,
            items: group.slugs.map(item).filter((entry): entry is NavItem => entry !== undefined),
        }))
        .filter((group) => group.items.length > 0);

    const listed = new Set(nav.flatMap((group) => group.slugs));
    const others = [...present.keys()].filter((slug) => slug !== 'index' && !listed.has(slug)).sort();

    if (others.length > 0) {
        if (!warned.has(version.id)) {
            warned.add(version.id);
            console.warn(`docs: ${version.id} has guides missing from docs.nav.ts: ${others.join(', ')}.`);
        }

        groups.push({
            group: 'Other',
            items: others.map(item).filter((entry): entry is NavItem => entry !== undefined),
        });
    }

    return groups;
}

/** Previous and next follow the sidebar order, starting from the docs home. */
export async function neighbours(
    version: Version,
    slug: string,
): Promise<{ prev: NavItem | undefined; next: NavItem | undefined }> {
    const home = (await guidesOf(version)).find((guide) => guide.data.slug === 'index');
    const order = (await navFor(version)).flatMap((group) => group.items);

    if (home) {
        order.unshift({ slug: 'index', label: home.data.title, href: guideUrl(version, 'index') });
    }

    const index = order.findIndex((entry) => entry.slug === slug);

    return { prev: order[index - 1], next: order[index + 1] };
}

export async function groupOf(version: Version, slug: string): Promise<string | undefined> {
    return (await navFor(version)).find((group) => group.items.some((entry) => entry.slug === slug))?.group;
}

export interface VersionOption {
    id: string;
    label: string;
    note: string;
    href: string;
    /** The guide does not exist there, so the link opens that version's home. */
    missing: boolean;
}

/** The version selector's entries: the same guide in each version when it exists. */
export async function versionOptions(slug: string): Promise<VersionOption[]> {
    const options: VersionOption[] = [];

    for (const version of versions()) {
        const has = (await guidesOf(version)).some((guide) => guide.data.slug === slug);
        const kind = version.status === 'next' ? 'Unreleased Changes' : 'Latest Stable';

        // Naming the branch says where the guides come from; a tag build needs no such note.
        const note = onBranch(version) ? `${kind} (${version.ref})` : kind;
        const home = guideUrl(version, 'index');

        options.push({
            id: version.id,
            label: version.label,
            note,
            href: has ? guideUrl(version, slug) : `${home}?missing=${encodeURIComponent(slug)}`,
            missing: !has,
        });
    }

    return options;
}

export function sourceUrl(version: Version, path: string): string {
    return `${site.repo}/blob/${version.ref}/${path}`;
}

/** Whether a version follows a branch, so its pages can be edited rather than only viewed. */
export function onBranch(version: Version): boolean {
    return version.ref === site.branch || version.ref === site.next;
}

export function editUrl(version: Version, path: string): string {
    return `${site.repo}/edit/${version.ref}/${path}`;
}

/** A docs URL as a rest parameter: the part below /docs/, without slashes at either end. */
export function routePath(url: string): string | undefined {
    const path = url.replace(/^\/docs\/?/, '').replace(/\/$/, '');

    return path === '' ? undefined : path;
}

export { latest };
