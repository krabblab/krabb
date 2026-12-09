import { guides } from '../../lib/docs.ts';
import { prefix, version as versionOf } from '../../lib/versions.ts';

import type { APIRoute, GetStaticPaths } from 'astro';

/** Every guide also builds as its original Markdown, next to its page. */
export const getStaticPaths = (async () => {
    return (await guides()).map((guide) => {
        const version = versionOf(guide.data.version);
        const base = prefix(version).replace(/^\/docs\/?/, '');

        return { params: { path: `${base}${guide.data.slug}` }, props: { body: guide.body ?? '' } };
    });
}) satisfies GetStaticPaths;

export const GET: APIRoute = ({ props }) => new Response(String(props['body']), {
    headers: { 'Content-Type': 'text/markdown; charset=utf-8' },
});
