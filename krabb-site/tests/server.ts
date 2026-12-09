import { createReadStream, existsSync, statSync } from 'node:fs';
import { createServer } from 'node:http';
import { extname, join, resolve, sep } from 'node:path';

/** Serves dist/ the way a static host does: directory index pages and the 404 page. */
const dist = resolve(import.meta.dirname, '..', 'dist');
const port = Number(process.argv[2] ?? 4322);

const types: Record<string, string> = {
    '.html': 'text/html; charset=utf-8',
    '.css': 'text/css',
    '.js': 'text/javascript',
    '.json': 'application/json',
    '.svg': 'image/svg+xml',
    '.png': 'image/png',
    '.woff2': 'font/woff2',
    '.xml': 'application/xml',
    '.txt': 'text/plain; charset=utf-8',
    '.md': 'text/markdown; charset=utf-8',
    '.webmanifest': 'application/manifest+json',
    '.bin': 'application/octet-stream',
    '.pf_meta': 'application/octet-stream',
};

function find(pathname: string): string | undefined {
    let decoded: string;

    try {
        decoded = decodeURIComponent(pathname);
    } catch {
        return undefined;
    }

    const path = join(dist, decoded);

    if (path !== dist && !path.startsWith(dist + sep)) {
        return undefined;
    }

    for (const candidate of [path, join(path, 'index.html')]) {
        if (existsSync(candidate) && statSync(candidate).isFile()) {
            return candidate;
        }
    }

    return undefined;
}

createServer((request, response) => {
    const url = new URL(request.url ?? '/', 'http://localhost');

    if (!url.pathname.endsWith('/') && !extname(url.pathname) && find(`${url.pathname}/`)) {
        response.writeHead(301, { Location: `${url.pathname}/${url.search}` }).end();
        return;
    }

    const file = find(url.pathname);
    const status = file ? 200 : 404;
    const body = file ?? join(dist, '404.html');

    response.writeHead(status, { 'Content-Type': types[extname(body)] ?? 'application/octet-stream' });
    createReadStream(body).pipe(response);
}).listen(port, '127.0.0.1', () => console.log(`serving dist/ on http://localhost:${port}/`));
