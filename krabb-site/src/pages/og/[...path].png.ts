import { ogImages, type OgImage } from '../../lib/og/covers.ts';
import { renderCard } from '../../lib/og/render.ts';

import type { APIRoute, GetStaticPaths } from 'astro';

export const getStaticPaths = (async () => {
    return (await ogImages()).map((image) => ({ params: { path: image.path }, props: { image } }));
}) satisfies GetStaticPaths;

export const GET: APIRoute = async ({ props }) => {
    const { card } = props['image'] as OgImage;
    const png = await renderCard(card);

    return new Response(new Uint8Array(png), { headers: { 'Content-Type': 'image/png' } });
};
