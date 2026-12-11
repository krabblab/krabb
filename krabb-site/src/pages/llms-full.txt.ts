import nav from '../../docs.nav.ts';
import { guidesOf } from '../lib/docs.ts';
import { absolute } from '../lib/seo.ts';
import { guideUrl, latest } from '../lib/versions.ts';

import type { APIRoute } from 'astro';

/** The latest stable guides in one file, in sidebar order, for agents that read everything. */
export const GET: APIRoute = async () => {
    const version = latest();
    const bySlug = new Map((await guidesOf(version)).map((guide) => [guide.data.slug, guide]));
    const order = ['index', ...nav.flatMap((group) => group.slugs)];

    const parts = order
        .map((slug) => bySlug.get(slug))
        .filter((guide) => guide !== undefined)
        .map((guide) => `<!-- ${absolute(guideUrl(version, guide.data.slug))} -->\n\n${(guide.body ?? '').trim()}\n`);

    const header = `# Krabb Documentation (${version.label})\n\n> Every Krabb guide for ${version.label}, in reading order.\n`;

    return new Response([header, ...parts].join('\n'), { headers: { 'Content-Type': 'text/plain; charset=utf-8' } });
};
