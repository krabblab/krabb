import { brandSvg, maskableSvg, png } from '../lib/icons.ts';

import type { APIRoute, GetStaticPaths } from 'astro';

const icons = {
    'favicon-32': () => png(brandSvg('krabb-app-icon'), 32),
    'apple-touch-icon': () => png(brandSvg('krabb-app-icon'), 180),
    'icon-192': () => png(brandSvg('krabb-app-icon'), 192),
    'icon-512': () => png(brandSvg('krabb-app-icon'), 512),
    'icon-maskable-192': () => png(maskableSvg(), 192),
    'icon-maskable': () => png(maskableSvg(), 512),
};

export const getStaticPaths = (() => {
    return Object.keys(icons).map((icon) => ({ params: { icon } }));
}) satisfies GetStaticPaths;

export const GET: APIRoute = ({ params }) => {
    const render = icons[params['icon'] as keyof typeof icons];

    return new Response(new Uint8Array(render()), { headers: { 'Content-Type': 'image/png' } });
};
