import { createHash } from 'node:crypto';
import { existsSync, mkdirSync, readdirSync, readFileSync, writeFileSync } from 'node:fs';
import { createRequire } from 'node:module';
import { join, resolve } from 'node:path';

import { Resvg } from '@resvg/resvg-js';
import satori from 'satori';

import { coral, ivory, markPaths, muted, ogPinch } from '../../components/cover/art.ts';
import { cq, type CoverText } from '../../components/cover/types.ts';
import { pinchAspect } from '../../components/pinch/draw.ts';
import { variants, type VariantName } from '../../components/cover/variants.ts';
import { brandTree } from './brand.ts';
import { h, svgImage, type OgNode } from './node.ts';

const width = 1200;
const height = 630;
const cache = resolve(process.cwd(), '.cache', 'og');
const require = createRequire(import.meta.url);

// Satori reads WOFF but not WOFF2, so the renders use the same Fontsource families as WOFF.
const fontFiles = [
    { name: 'Space Grotesk', weight: 500, file: '@fontsource/space-grotesk/files/space-grotesk-latin-500-normal.woff' },
    { name: 'Space Grotesk', weight: 700, file: '@fontsource/space-grotesk/files/space-grotesk-latin-700-normal.woff' },
    { name: 'Inter', weight: 400, file: '@fontsource/inter/files/inter-latin-400-normal.woff' },
    { name: 'JetBrains Mono', weight: 400, file: '@fontsource/jetbrains-mono/files/jetbrains-mono-latin-400-normal.woff' },
    { name: 'JetBrains Mono', weight: 600, file: '@fontsource/jetbrains-mono/files/jetbrains-mono-latin-600-normal.woff' },
] as const;

let fonts: { name: string; weight: 400 | 500 | 600 | 700; data: Buffer; style: 'normal' }[] | undefined;

function loadFonts() {
    fonts ??= fontFiles.map((font) => ({
        name: font.name,
        weight: font.weight,
        style: 'normal' as const,
        data: readFileSync(require.resolve(font.file)),
    }));

    return fonts;
}

/** The dot grid that fades in from the left, as in the live cover. */
function dots(): OgNode {
    const step = 2.2 * cq;
    const svg = `<svg xmlns="http://www.w3.org/2000/svg" width="${width}" height="${height}">`
        + '<defs>'
        + `<pattern id="d" width="${step}" height="${step}" patternUnits="userSpaceOnUse">`
        + `<circle cx="${step / 2}" cy="${step / 2}" r="1.3" fill="#323A40"/></pattern>`
        + '<linearGradient id="f"><stop offset=".15" stop-color="#fff" stop-opacity="0"/>'
        + '<stop offset=".7" stop-color="#fff"/></linearGradient>'
        + `<mask id="m"><rect width="${width}" height="${height}" fill="url(#f)"/></mask>`
        + '</defs>'
        + `<rect width="${width}" height="${height}" fill="url(#d)" mask="url(#m)"/></svg>`;

    return svgImage(svg, { position: 'absolute', left: 0, top: 0 }, width, height);
}

/** Long titles shrink so they still fit the column; the live cover keeps one size. */
function titleSize(title: string, base: number): number {
    const longest = Math.max(...title.split(/\s+/).map((word) => word.length));
    const fitted = Math.min(base, (base * 11) / Math.max(longest, title.length / 2.2));

    return Math.round(Math.max(base * 0.55, fitted));
}

function foot(text: CoverText): OgNode {
    const mark = `<svg xmlns="http://www.w3.org/2000/svg" viewBox="20 8 170 184" width="22" height="24">${markPaths}</svg>`;

    return h('div', {
        display: 'flex',
        alignItems: 'center',
        gap: 1.2 * cq,
        fontFamily: 'JetBrains Mono',
        fontSize: 1.4 * cq,
        color: muted,
    }, [svgImage(mark, {}, 22, 24), h('div', { display: 'flex' }, text.foot)]);
}

function kicker(text: CoverText): OgNode {
    return h('div', {
        display: 'flex',
        fontFamily: 'JetBrains Mono',
        fontWeight: 600,
        fontSize: 1.55 * cq,
        letterSpacing: '0.12em',
        color: coral,
    }, text.kicker);
}

function column(text: CoverText): OgNode {
    return h('div', {
        position: 'absolute',
        left: 6 * cq,
        top: 6.5 * cq,
        bottom: 6.5 * cq,
        width: 50 * cq,
        display: 'flex',
        flexDirection: 'column',
        justifyContent: 'space-between',
    }, [
        h('div', { display: 'flex', flexDirection: 'column' }, [
            kicker(text),
            h('div', {
                display: 'flex',
                marginTop: 1.6 * cq,
                fontFamily: 'Space Grotesk',
                fontWeight: 700,
                fontSize: titleSize(text.title, 8.6 * cq),
                lineHeight: 0.92,
                letterSpacing: '-0.045em',
                color: ivory,
            }, text.title),
            h('div', {
                display: 'flex',
                marginTop: 1.8 * cq,
                maxWidth: 40 * cq,
                fontFamily: 'Inter',
                fontSize: 1.9 * cq,
                lineHeight: 1.45,
                color: '#C9C4BC',
            }, text.summary),
        ]),
        foot(text),
    ]);
}

/** The announcement layout: the headline sits in Pinch's speech bubble. */
function bubble(text: CoverText): OgNode[] {
    return [
        h('div', {
            position: 'absolute',
            left: 6 * cq,
            top: 6.5 * cq,
            bottom: 6.5 * cq,
            display: 'flex',
            flexDirection: 'column',
            justifyContent: 'space-between',
        }, [kicker(text), foot(text)]),
        h('div', {
            position: 'absolute',
            left: 6 * cq,
            top: 13 * cq,
            width: 54 * cq,
            display: 'flex',
            padding: `${2.4 * cq}px ${3 * cq}px`,
            borderRadius: `${3 * cq}px ${3 * cq}px ${0.6 * cq}px ${3 * cq}px`,
            background: ivory,
            color: '#1E2327',
            fontFamily: 'Space Grotesk',
            fontWeight: 700,
            fontSize: titleSize(text.title, 6 * cq),
            lineHeight: 0.98,
            letterSpacing: '-0.04em',
        }, text.title),
    ];
}

/** Pinch in the cover's fixed slot, bottom right, beside the variant's art. */
function slot(text: CoverText): OgNode[] {
    if (text.pinch === 'none') {
        return [];
    }

    const size = 15 * cq;
    const left = width - 2.5 * cq - size;
    const top = height - 2.5 * cq - size * pinchAspect;

    return [ogPinch(text.pinch, left, top, size)];
}

export function tree(name: VariantName, text: CoverText): OgNode {
    const variant = variants[name];
    const lead = name === 'mascot' || name === 'announcement' || name === 'milestone';
    const copy = variant.copy === 'bubble' ? bubble(text) : [column(text)];

    return h('div', {
        width,
        height,
        position: 'relative',
        display: 'flex',
        background: '#1E2327',
        color: ivory,
    }, [
        dots(),
        ...variant.og(text),
        ...(lead ? [] : slot(text)),
        ...copy,
    ]);
}

/** A digest of the drawing code, so a changed variant or pose renders again. */
function sourceDigest(): string {
    const hash = createHash('sha256');
    const folders = ['src/components/cover', 'src/components/cover/variants', 'src/components/pinch', 'src/lib/og'];

    for (const folder of folders) {
        const dir = resolve(process.cwd(), folder);

        for (const name of readdirSync(dir).filter((entry) => entry.endsWith('.ts')).sort()) {
            hash.update(readFileSync(join(dir, name)));
        }
    }

    // The lockfile pins the fonts, Satori and resvg, so an upgrade renders again.
    hash.update(readFileSync(resolve(process.cwd(), 'pnpm-lock.yaml')));

    return hash.digest('hex');
}

let digest: string | undefined;

/** A cover variant, or the coral brand card that docs pages share. */
export type CardName = VariantName | 'brand';

/** Renders a cover to PNG once per distinct input; unchanged covers come from the cache. */
export async function renderCover(name: CardName, text: CoverText): Promise<Buffer> {
    const key = createHash('sha256')
        .update(JSON.stringify({ name, text }))
        .update(digest ??= sourceDigest())
        .digest('hex')
        .slice(0, 24);

    const file = join(cache, `${key}.png`);

    if (existsSync(file)) {
        return readFileSync(file);
    }

    const layout = name === 'brand' ? brandTree(text) : tree(name, text);
    const svg = await satori(layout as unknown as Parameters<typeof satori>[0], {
        width,
        height,
        fonts: loadFonts(),
    });

    const png = new Resvg(svg, { fitTo: { mode: 'width', value: width } }).render().asPng();

    mkdirSync(cache, { recursive: true });
    writeFileSync(file, png);

    return png;
}
