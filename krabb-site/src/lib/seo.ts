import { origin, site } from '../../site.config.ts';

export interface Article {
    published: Date;
    modified?: Date;
    author: string;
    tags: string[];
}

export interface Seo {
    title: string;
    description: string;
    /** Site path of this page, with its trailing slash. */
    path: string;
    /** Site path of its 1200 × 630 Open Graph image; pages without one share the home card. */
    image?: string;
    imageAlt?: string;
    type?: 'website' | 'article';
    canonical?: string;
    noindex?: boolean;
    /** Site path of the page's Markdown twin, which language models read more cheaply. */
    markdown?: string;
    article?: Article;
    jsonLd?: Record<string, unknown>[];
}

export function absolute(path: string): string {
    return new URL(path, `${origin}/`).href;
}

/** The brand leads every title, once: "Krabb | Workflows", and as is when it already does. */
export function pageTitle(title: string): string {
    return title.startsWith(site.name) ? title : `${site.name} | ${title}`;
}

/** Meta descriptions stay under 160 characters, cut at a word with an ellipsis. */
export function fitDescription(text: string, limit = 159): string {
    const plain = text.replace(/\s+/g, ' ').trim();

    if (plain.length <= limit) {
        return plain;
    }

    const cut = plain.slice(0, limit - 1);

    return `${cut.slice(0, cut.lastIndexOf(' ')).replace(/[,.;:]$/, '')}…`;
}
