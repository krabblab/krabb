import { site } from '../../site.config.ts';

import type { APIRoute } from 'astro';

export const GET: APIRoute = () => new Response(JSON.stringify({
    name: site.name,
    short_name: site.name,
    description: site.description,
    start_url: '/',
    display: 'standalone',
    background_color: '#1E2327',
    theme_color: '#FF6F2C',
    icons: [
        { src: '/icon-512.png', sizes: '512x512', type: 'image/png' },
        { src: '/icon-maskable.png', sizes: '512x512', type: 'image/png', purpose: 'maskable' },
    ],
}, null, 4), { headers: { 'Content-Type': 'application/manifest+json' } });
