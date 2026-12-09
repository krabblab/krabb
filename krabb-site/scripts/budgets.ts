import { existsSync, readdirSync, readFileSync, statSync } from 'node:fs';
import { join, relative, resolve } from 'node:path';
import { gzipSync } from 'node:zlib';

/**
 * Checks the built site against budgets.json: compressed JavaScript, CSS and HTML per page,
 * the fonts preloaded before first paint, and the 3D hero's model and renderer.
 */
interface Budgets {
    pages: { home: string; audited: string[] };
    javascript: { home: number; other: number };
    css: number;
    html: { home: number };
    fonts: { files: number; bytes: number };
    model: number;
    renderer: number;
}

const site = resolve(import.meta.dirname, '..');
const dist = resolve(site, 'dist');
const budgets = JSON.parse(readFileSync(resolve(site, 'budgets.json'), 'utf8')) as Budgets;
const failures: string[] = [];

function gzipped(text: string | Buffer): number {
    return gzipSync(text, { level: 9 }).length;
}

function* pages(dir: string): Generator<string> {
    for (const name of readdirSync(dir)) {
        const path = join(dir, name);

        if (statSync(path).isDirectory()) {
            if (name !== 'pagefind' && name !== '_astro') {
                yield* pages(path);
            }
        } else if (name.endsWith('.html')) {
            yield path;
        }
    }
}

function file(url: string): string {
    return join(dist, decodeURI(url.split(/[?#]/)[0] ?? ''));
}

/** A module and the chunks it imports statically; dynamic imports load later, on demand. */
function moduleGraph(url: string, seen: Set<string>): void {
    if (seen.has(url) || !existsSync(file(url))) {
        return;
    }

    seen.add(url);

    const code = readFileSync(file(url), 'utf8');

    // Static imports only: `from "./x.js"` and bare `import "./x.js"`, not `import("./x.js")`.
    for (const match of code.matchAll(/(?:\bfrom\s*|\bimport\s*)["']([^"']+)["']/g)) {
        const target = new URL(match[1]!, `https://site${url}`).pathname;

        moduleGraph(target, seen);
    }
}

function javascript(html: string): number {
    const modules = new Set<string>();
    let inline = 0;

    for (const match of html.matchAll(/<script\b([^>]*)>([\s\S]*?)<\/script>/g)) {
        const attributes = match[1] ?? '';
        const src = /src="([^"]+)"/.exec(attributes)?.[1];

        if (/type="(application\/ld\+json|speculationrules)"/.test(attributes)) {
            continue;
        }

        if (src) {
            moduleGraph(src, modules);
        } else {
            inline += gzipped(match[2] ?? '');
        }
    }

    const external = [...modules].reduce((sum, url) => sum + gzipped(readFileSync(file(url))), 0);

    return external + inline;
}

function css(html: string): number {
    const inline = [...html.matchAll(/<style[^>]*>([\s\S]*?)<\/style>/g)].map((match) => match[1] ?? '').join('');

    const linked = [...html.matchAll(/<link[^>]+rel="stylesheet"[^>]*>/g)]
        .map((match) => /href="([^"]+)"/.exec(match[0])?.[1])
        .filter((href): href is string => href !== undefined)
        .map((href) => readFileSync(file(href), 'utf8'))
        .join('');

    return gzipped(inline + linked);
}

function fonts(html: string): { files: number; bytes: number } {
    const preloads = [...html.matchAll(/<link[^>]+rel="preload"[^>]+as="font"[^>]*>/g)]
        .map((match) => /href="([^"]+)"/.exec(match[0])?.[1])
        .filter((href): href is string => href !== undefined);

    return { files: preloads.length, bytes: preloads.reduce((sum, href) => sum + statSync(file(href)).size, 0) };
}

function check(label: string, value: number, limit: number): void {
    if (value > limit) {
        failures.push(`${label}: ${value} B is over ${limit} B`);
    }
}

const rows: string[] = [];

for (const path of pages(dist)) {
    const html = readFileSync(path, 'utf8');

    // Redirect stubs are not pages a reader stays on.
    if (html.includes('http-equiv="refresh"')) {
        continue;
    }

    const url = `/${relative(dist, path).replace(/index\.html$/, '')}`;
    const home = url === budgets.pages.home;
    const js = javascript(html);
    const style = css(html);
    const font = fonts(html);
    const size = gzipped(html);

    check(`${url} JavaScript`, js, home ? budgets.javascript.home : budgets.javascript.other);
    check(`${url} CSS`, style, budgets.css);
    check(`${url} font bytes before first paint`, font.bytes, budgets.fonts.bytes);

    if (font.files > budgets.fonts.files) {
        failures.push(`${url}: ${font.files} fonts preloaded, over ${budgets.fonts.files}`);
    }

    if (home) {
        check(`${url} HTML`, size, budgets.html.home);
    }

    if (budgets.pages.audited.includes(url)) {
        rows.push(`${url.padEnd(22)} js ${String(js).padStart(6)}  css ${String(style).padStart(6)}  html ${String(size).padStart(6)}  fonts ${font.files}/${font.bytes}`);
    }
}

check('3D model', statSync(join(dist, 'k.bin')).size, budgets.model);

const renderer = readdirSync(join(dist, '_astro')).find((name) => name.startsWith('k3d') && name.endsWith('.js'));

if (!renderer) {
    failures.push('3D renderer chunk not found in _astro/');
} else {
    check('3D renderer', gzipped(readFileSync(join(dist, '_astro', renderer))), budgets.renderer);
}

console.log('budgets: audited pages, gzipped bytes');
console.log(rows.map((row) => `  ${row}`).join('\n'));

if (failures.length > 0) {
    console.error(`budgets: ${failures.length} over budget:\n  ${failures.join('\n  ')}`);
    process.exit(1);
}

console.log('budgets: every page is within budget.');
