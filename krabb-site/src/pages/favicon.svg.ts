import { faviconSvg } from '../lib/icons.ts';

import type { APIRoute } from 'astro';

export const GET: APIRoute = () => new Response(faviconSvg(), {
    headers: { 'Content-Type': 'image/svg+xml' },
});
