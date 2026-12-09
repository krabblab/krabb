import { cosmosSvg } from '../lib/cosmos.ts';

import type { APIRoute } from 'astro';

export const GET: APIRoute = () => new Response(cosmosSvg(), { headers: { 'Content-Type': 'image/svg+xml' } });
