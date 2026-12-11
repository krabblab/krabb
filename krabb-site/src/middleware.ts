import { defineMiddleware } from 'astro:middleware';

import { origin } from '../site.config.ts';
import { openExternalLinks } from './lib/external.ts';

/** Every built page opens links to other sites in a new tab; see lib/external.ts. */
export const onRequest = defineMiddleware(async (_context, next) => {
    const response = await next();

    if (!response.headers.get('content-type')?.includes('text/html')) {
        return response;
    }

    const html = openExternalLinks(await response.text(), origin);

    return new Response(html, { status: response.status, headers: response.headers });
});
