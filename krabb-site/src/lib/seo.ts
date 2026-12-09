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
    /** Site path of its 1200 × 630 Open Graph image. */
    image: string;
    imageAlt: string;
    type?: 'website' | 'article';
    canonical?: string;
    noindex?: boolean;
    article?: Article;
    jsonLd?: Record<string, unknown>[];
}

export function absolute(path: string): string {
    return new URL(path, `${origin}/`).href;
}

/** Page titles end with the site name, unless they are the site name. */
export function pageTitle(title: string): string {
    return title === site.title ? title : `${title} · ${site.name}`;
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
