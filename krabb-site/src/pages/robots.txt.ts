import { absolute } from '../lib/seo.ts';

import type { APIRoute } from 'astro';

export const GET: APIRoute = () => new Response([
    'User-agent: *',
    'Allow: /',
    'Disallow: /docs/main/',
    '',
    `Sitemap: ${absolute('/sitemap-index.xml')}`,
    '',
].join('\n'), { headers: { 'Content-Type': 'text/plain; charset=utf-8' } });
