import { readFileSync } from 'node:fs';
import { resolve } from 'node:path';

import type { APIRoute } from 'astro';

/**
 * Serves one of the repository's install scripts as built from main, so
 * `curl -fsSL https://krabb.sh/install.sh | sh` runs the same installer as the copy on GitHub.
 */
export function script(name: string): APIRoute {
    const body = readFileSync(resolve(process.cwd(), '..', name), 'utf8');

    return () => new Response(body, { headers: { 'Content-Type': 'text/plain; charset=utf-8' } });
}
