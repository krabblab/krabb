import { readFileSync } from 'node:fs';
import { resolve } from 'node:path';

import { Resvg } from '@resvg/resvg-js';

const brand = resolve(process.cwd(), '..', 'krabb-assets', 'brand', 'svg');

export function brandSvg(name: string): string {
    return readFileSync(resolve(brand, `${name}.svg`), 'utf8');
}

/** The box the wordmark's path fills in the logo file, measured with getBBox. */
export const wordmarkBox = '216.2 42.4 415.94 115.2';

/**
 * The wordmark alone, as the logo file draws it, painted with currentColor. A drawn shape
 * rather than text: it is the brand name as a picture, which text contrast rules leave be.
 */
export function wordmarkPath(): string {
    const path = /<path transform="[^"]+" d="[^"]+"[^>]*\/>/.exec(brandSvg('krabb-logo-on-light'))?.[0];

    if (!path) {
        throw new Error('icons: the logo file has no wordmark path.');
    }

    return path.replace(/fill="[^"]*"/, 'fill="currentColor"');
}

/** The mark's own shapes, read from the brand file so the icons never drift from it. */
function markShapes(): string {
    const svg = brandSvg('krabb-mark-coral');

    return svg.slice(svg.indexOf('>') + 1, svg.lastIndexOf('</svg>'));
}

/** The app icon on light pages; the coral mark alone on dark ones. */
export function faviconSvg(): string {
    const shapes = markShapes().replaceAll('#FF6F2C', 'currentColor');

    return '<svg xmlns="http://www.w3.org/2000/svg" viewBox="-9.5 -16 232 232">'
        + '<style>.k{color:#1E2327}.tile{fill:#FF6F2C}'
        + '@media (prefers-color-scheme:dark){.k{color:#FF6F2C}.tile{fill:none}}</style>'
        + '<rect class="tile" x="-9.5" y="-16" width="232" height="232" rx="52"/>'
        + `<g class="k">${shapes}</g></svg>`;
}

export function png(svg: string, width: number): Buffer {
    return new Resvg(svg, { fitTo: { mode: 'width', value: width } }).render().asPng();
}

/**
 * A Windows icon file holding the app icon at each SIZE as PNG, which every reader since
 * Windows Vista accepts. Browsers, feed readers, and shortcuts still ask for /favicon.ico.
 */
export function ico(sizes: number[]): Buffer {
    const images = sizes.map((size) => png(brandSvg('krabb-app-icon'), size));
    const header = Buffer.alloc(6 + 16 * images.length);

    header.writeUInt16LE(0, 0);
    header.writeUInt16LE(1, 2);
    header.writeUInt16LE(images.length, 4);

    let offset = header.length;

    images.forEach((image, index) => {
        const entry = 6 + 16 * index;
        const size = sizes[index] ?? 0;

        // A width or height of 256 is written as 0, as the format asks.
        header.writeUInt8(size >= 256 ? 0 : size, entry);
        header.writeUInt8(size >= 256 ? 0 : size, entry + 1);
        header.writeUInt16LE(1, entry + 4);
        header.writeUInt16LE(32, entry + 6);
        header.writeUInt32LE(image.length, entry + 8);
        header.writeUInt32LE(offset, entry + 12);

        offset += image.length;
    });

    return Buffer.concat([header, ...images]);
}

/** A maskable icon keeps the mark inside the central safe zone on a full Coral square. */
export function maskableSvg(): string {
    return '<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 512 512">'
        + '<rect width="512" height="512" fill="#FF6F2C"/>'
        + `<g transform="translate(256 256) scale(1.35) translate(-106.5 -100)">${markShapes().replaceAll('#FF6F2C', '#1E2327')}</g>`
        + '</svg>';
}
