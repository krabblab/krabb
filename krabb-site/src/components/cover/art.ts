import { drawPinch, pinchAspect } from '../pinch/draw.ts';
import { cq } from './types.ts';
import { h, svgImage, type OgNode } from '../../lib/og/node.ts';

import type { PoseName } from '../pinch/poses.ts';

export const coral = '#FF6F2C';
export const slate = '#1E2327';
export const ivory = '#F4F1EC';
export const card = '#232A2F';
export const line = '#3A4249';
export const faint = '#4A535A';
export const muted = '#9A958E';

/** The hooked K as the covers draw it: a stroked stem and two hooked arms. */
export const markPaths = `<path d="M55 43 L55 157" fill="none" stroke="${coral}" stroke-width="30" stroke-linecap="round"/>`
    + `<path d="M78 100 L136 42 L160 70" fill="none" stroke="${coral}" stroke-width="26" stroke-linecap="round" stroke-linejoin="round"/>`
    + `<path d="M78 100 L136 158 L160 130" fill="none" stroke="${coral}" stroke-width="26" stroke-linecap="round" stroke-linejoin="round"/>`;

/** The live mark at the centre of an art group, with the design's glow. */
export function liveMark(width = 10): string {
    return `<svg class="cover-k glow" viewBox="20 8 170 184" style="width:${width}cqw" aria-hidden="true">${markPaths}</svg>`;
}

/** The static mark, centred on a point of the 1200 × 630 canvas. */
export function ogMark(cx: number, cy: number, width = 10): OgNode {
    const w = width * cq;
    const hgt = (w * 184) / 170;
    const svg = `<svg xmlns="http://www.w3.org/2000/svg" viewBox="20 8 170 184" width="${w}" height="${hgt}">${markPaths}</svg>`;

    return svgImage(svg, { position: 'absolute', left: cx - w / 2, top: cy - hgt / 2 }, w, hgt);
}

/** Pinch as a static image for Open Graph renders. */
export function ogPinch(pose: PoseName, left: number, top: number, width: number): OgNode {
    const height = width * pinchAspect;

    return svgImage(drawPinch(pose), { position: 'absolute', left, top }, width, height);
}

/** A full-canvas SVG layer, for shapes such as rings and lines. */
export function ogLayer(body: string): OgNode {
    const svg = `<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 1200 630" width="1200" height="630">${body}</svg>`;

    return svgImage(svg, { position: 'absolute', left: 0, top: 0 }, 1200, 630);
}

/** A terminal window like the design's cover terminal, tilted three degrees. */
export function ogTerminal(lines: OgNode[], top = 12): OgNode {
    return h('div', {
        position: 'absolute',
        left: 55 * cq,
        top: top * cq,
        width: 39 * cq,
        display: 'flex',
        flexDirection: 'column',
        borderRadius: 1.4 * cq,
        background: '#171B1E',
        border: `1.5px solid #343B41`,
        transform: 'rotate(-3deg)',
        fontFamily: 'JetBrains Mono',
        fontSize: 1.5 * cq,
        lineHeight: 1.85,
        color: ivory,
        overflow: 'hidden',
    }, [
        h('div', {
            display: 'flex',
            gap: 0.7 * cq,
            padding: `${1.2 * cq}px ${1.6 * cq}px`,
            borderBottom: '1.5px solid #2C3338',
        }, [0, 1, 2].map(() => h('div', { width: cq, height: cq, borderRadius: cq, background: line }))),
        h('div', { display: 'flex', flexDirection: 'column', padding: `${1.6 * cq}px ${2 * cq}px` }, lines),
    ]);
}

/** The bar and check that open terminal lines, drawn because the font subset lacks them. */
function glyph(kind: 'bar' | 'check', color: string): OgNode {
    const shape = kind === 'bar'
        ? `<rect x="1" y="2" width="6" height="16" fill="${color}"/>`
        : `<path d="M2 10 L7 15 L16 4" fill="none" stroke="${color}" stroke-width="2.6" stroke-linecap="round" stroke-linejoin="round"/>`;

    const svg = `<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 18 20" width="18" height="20">${shape}</svg>`;

    return svgImage(svg, { marginRight: 8 }, 18, 20);
}

export function ogLine(text: string, style: Record<string, string | number> = {}): OgNode {
    const color = typeof style['color'] === 'string' ? style['color'] : ivory;

    for (const [mark, kind] of [['▌ ', 'bar'], ['✓ ', 'check']] as const) {
        if (text.startsWith(mark)) {
            return h('div', { display: 'flex', alignItems: 'center', whiteSpace: 'pre', ...style }, [
                glyph(kind, color),
                text.slice(mark.length),
            ]);
        }
    }

    return h('div', { display: 'flex', whiteSpace: 'pre', ...style }, text);
}
