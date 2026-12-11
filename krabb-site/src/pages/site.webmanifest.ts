import { site } from '../../site.config.ts';

import type { APIRoute } from 'astro';

/**
 * The installed app. Its launch colors match the dark pages, so opening it never flashes a
 * color the site does not show; once a page loads, its own theme-color takes over.
 */
export const GET: APIRoute = () => new Response(JSON.stringify({
    id: '/',
    name: site.name,
    short_name: site.name,
    description: site.description,
    lang: 'en',
    dir: 'ltr',
    start_url: '/',
    scope: '/',
    display: 'standalone',
    background_color: '#1E2327',
    theme_color: '#1E2327',
    categories: ['developer', 'productivity', 'utilities'],
    icons: [
        { src: '/favicon.svg', sizes: 'any', type: 'image/svg+xml' },
        { src: '/icon-192.png', sizes: '192x192', type: 'image/png' },
        { src: '/icon-512.png', sizes: '512x512', type: 'image/png' },
        { src: '/icon-maskable-192.png', sizes: '192x192', type: 'image/png', purpose: 'maskable' },
        { src: '/icon-maskable.png', sizes: '512x512', type: 'image/png', purpose: 'maskable' },
    ],
    shortcuts: [
        { name: 'Docs', url: '/docs/', icons: [{ src: '/icon-192.png', sizes: '192x192' }] },
        { name: 'Blog', url: '/blog/', icons: [{ src: '/icon-192.png', sizes: '192x192' }] },
        { name: 'Changelog', url: '/changelog/', icons: [{ src: '/icon-192.png', sizes: '192x192' }] },
    ],
    // Chrome shows these in a richer install dialog on desktop and phones.
    screenshots: [
        { src: '/screenshots/wide.png', sizes: '1280x720', type: 'image/png', form_factor: 'wide', label: 'The Krabb home page' },
        { src: '/screenshots/narrow.png', sizes: '412x915', type: 'image/png', form_factor: 'narrow', label: 'The Krabb home page on a phone' },
    ],
}, null, 4), { headers: { 'Content-Type': 'application/manifest+json' } });
