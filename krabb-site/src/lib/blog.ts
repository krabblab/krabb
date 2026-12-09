import { getCollection, type CollectionEntry } from 'astro:content';

export type Post = CollectionEntry<'blog'> & { slug: string };

const folderPattern = /^(\d{4}-\d{2}-\d{2})-([a-z0-9]+(?:-[a-z0-9]+)*)$/;
const wordsPerMinute = 220;

/** Drafts build in pull request previews and in development, never in production. */
function showDrafts(): boolean {
    return import.meta.env.DEV || process.env['KRABB_DRAFTS'] === '1';
}

/** Checks the folder rule: `<date>-<slug>`, with the date matching the frontmatter. */
function slugOf(entry: CollectionEntry<'blog'>): string {
    const match = folderPattern.exec(entry.id);

    if (!match) {
        throw new Error(`blog: ${entry.id} must be named <yyyy-mm-dd>-<slug>.`);
    }

    // An all-digit slug would take the URL of a blog index page.
    if (/^\d+$/.test(match[2]!)) {
        throw new Error(`blog: ${entry.id} needs a slug with letters, not only digits.`);
    }

    const date = entry.data.date.toISOString().slice(0, 10);

    if (date !== match[1]) {
        throw new Error(`blog: ${entry.id} has date ${date}, but its folder says ${match[1]}.`);
    }

    return match[2]!;
}

export async function posts(): Promise<Post[]> {
    const entries = await getCollection('blog', (entry) => showDrafts() || !entry.data.draft);

    return entries
        .map((entry) => ({ ...entry, slug: slugOf(entry) }))
        .sort((a, b) => b.data.date.getTime() - a.data.date.getTime());
}

export function readingTime(body: string | undefined): number {
    const words = (body ?? '').split(/\s+/).filter(Boolean).length;

    return Math.max(1, Math.round(words / wordsPerMinute));
}

export function formatDate(date: Date): string {
    return date.toLocaleDateString('en-US', { year: 'numeric', month: 'long', day: 'numeric', timeZone: 'UTC' });
}

/** Display titles end with a period, as on the boards, unless they already end in one. */
export function headline(title: string): string {
    return /[.!?]$/.test(title) ? title : `${title}.`;
}
