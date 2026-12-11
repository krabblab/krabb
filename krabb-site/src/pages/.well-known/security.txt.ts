import { absolute } from '../../lib/seo.ts';

import type { APIRoute } from 'astro';

// RFC 9116 asks for an expiry under a year away; every deploy moves it, and the site deploys
// far more often than that.
const expires = new Date(Date.now() + 360 * 24 * 60 * 60 * 1000);

export const GET: APIRoute = () => new Response([
    'Contact: mailto:francesco@airscript.it',
    `Expires: ${expires.toISOString().replace(/\.\d{3}Z$/, 'Z')}`,
    'Policy: https://github.com/krabblab/krabb/blob/main/SECURITY.md',
    'Preferred-Languages: en',
    `Canonical: ${absolute('/.well-known/security.txt')}`,
    '',
].join('\n'), { headers: { 'Content-Type': 'text/plain; charset=utf-8' } });
