import { ico } from '../lib/icons.ts';

import type { APIRoute } from 'astro';

export const GET: APIRoute = () => new Response(new Uint8Array(ico([16, 32, 48])), {
    headers: { 'Content-Type': 'image/x-icon' },
});
