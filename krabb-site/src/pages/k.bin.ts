import { buildModel } from '../lib/k-model.ts';

import type { APIRoute } from 'astro';

export const GET: APIRoute = () => new Response(new Uint8Array(buildModel()), {
    headers: { 'Content-Type': 'application/octet-stream' },
});
