import rss from '@astrojs/rss';
import { render } from 'astro:content';
import { experimental_AstroContainer as AstroContainer } from 'astro/container';

import { posts } from '../lib/blog.ts';
import { absolute } from '../lib/seo.ts';

import type { APIRoute } from 'astro';

/** Relative links and images in post bodies must work from a feed reader. */
function absoluteLinks(html: string): string {
    return html.replace(/(href|src)="\/(?!\/)/g, (_match, attribute: string) => `${attribute}="${absolute('/')}`);
}

export const GET: APIRoute = async () => {
    const container = await AstroContainer.create();
    const items = [];

    for (const post of await posts()) {
        const { Content } = await render(post);
        const html = await container.renderToString(Content);

        items.push({
            title: post.data.title,
            description: post.data.summary,
            pubDate: post.data.date,
            link: `/blog/${post.slug}/`,
            content: absoluteLinks(html),
            categories: post.data.tags ?? [],
        });
    }

    return rss({
        title: 'Krabb Blog',
        description: 'Releases, design decisions, and what we learn building a light agent runtime and OS in the open.',
        site: absolute('/'),
        items,
        customData: '<language>en</language>',
    });
};
