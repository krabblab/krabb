import { ogImages, type OgImage } from '../../lib/og/covers.ts';
import { renderCover } from '../../lib/og/render.ts';

import type { APIRoute, GetStaticPaths } from 'astro';

export const getStaticPaths = (async () => {
    return (await ogImages()).map((image) => ({ params: { path: image.path }, props: { image } }));
}) satisfies GetStaticPaths;

export const GET: APIRoute = async ({ props }) => {
    const { variant, text } = props['image'] as OgImage;
    const png = await renderCover(variant, text);

    return new Response(new Uint8Array(png), { headers: { 'Content-Type': 'image/png' } });
};
