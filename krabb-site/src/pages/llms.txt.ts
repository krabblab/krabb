import { readFileSync } from 'node:fs';
import { resolve } from 'node:path';

import { site } from '../../site.config.ts';
import { guidesOf } from '../lib/docs.ts';
import { absolute } from '../lib/seo.ts';
import { guideUrl, latest, versions } from '../lib/versions.ts';

import type { APIRoute } from 'astro';

/** The repository's llms.txt, with guide links pointing at the site. */
export const GET: APIRoute = async () => {
    const source = readFileSync(resolve(process.cwd(), '..', 'llms.txt'), 'utf8');
    const docs = `${site.repo}/blob/${site.branch}/krabb-docs/`;
    const stable = new Set((await guidesOf(latest())).map((guide) => guide.data.slug));
    const main = versions().find((entry) => entry.status === 'main') ?? latest();

    // A guide only on main has no latest-stable page yet, so it links to main.
    const page = (slug: string): string => absolute(guideUrl(stable.has(slug) ? latest() : main, slug));

    const text = source
        .replaceAll(`${site.repo}/blob/${site.branch}/README.md`, absolute('/'))
        .replace(new RegExp(`${docs.replaceAll('.', '\\.')}([a-z0-9-]+)\\.md`, 'g'), (_match, slug: string) => page(slug));

    return new Response(text, { headers: { 'Content-Type': 'text/plain; charset=utf-8' } });
};
