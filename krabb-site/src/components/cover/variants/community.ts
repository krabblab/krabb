import { coral, ivory, line, ogLayer } from '../art.ts';
import type { Variant } from '../types.ts';

const center = [55, 57] as const;
const ring = [[22, 28], [48, 12], [80, 22], [90, 64], [70, 96], [30, 88], [14, 60]] as const;
const order = [0, 1, 2, 3, 4, 5, 6] as const;

const nodes = [
    { at: 1, r: 2.2, fill: ivory },
    { at: 0, r: 3.2, fill: '#2A3237', stroke: true },
    { at: 2, r: 3.2, fill: coral, pulse: 'p-dot' },
    { at: 3, r: 2.6, fill: '#2A3237', stroke: true },
    { at: 4, r: 3.4, fill: ivory },
    { at: 5, r: 2.6, fill: coral, pulse: 'p-dot p-dot2' },
    { at: 6, r: 2.2, fill: '#2A3237', stroke: true },
];

/** A small network around the mark: people and projects joined to Krabb. */
function network(animated: boolean): string {
    const spokes = [0, 2, 3, 4, 5, 6]
        .map((index) => `<line x1="${center[0]}" y1="${center[1]}" x2="${ring[index]![0]}" y2="${ring[index]![1]}"/>`);

    const edges = order.map((index) => {
        const a = ring[index]!;
        const b = ring[(index + 1) % ring.length]!;

        return `<line x1="${a[0]}" y1="${a[1]}" x2="${b[0]}" y2="${b[1]}"/>`;
    });

    const dots = nodes.map((node) => {
        const [cx, cy] = ring[node.at]!;
        const stroke = node.stroke ? ` stroke="${coral}" stroke-width=".6"` : '';
        const pulse = animated && node.pulse ? ` class="${node.pulse}"` : '';

        return `<circle${pulse} cx="${cx}" cy="${cy}" r="${node.r}" fill="${node.fill}"${stroke}/>`;
    });

    const lines = animated
        ? [...spokes, ...edges].join('')
        : `<g stroke="${line}" stroke-width=".25">${[...spokes, ...edges].join('')}</g>`;

    return lines
        + dots.join('')
        + `<circle cx="55" cy="57" r="9" fill="#232A2F" stroke="${coral}" stroke-width=".8"/>`
        + `<path d="M51.5 51.5 L51.5 62.5 M54 57 L57.5 53 L59 55 M54 57 L57.5 61 L59 59" fill="none" stroke="${coral}" stroke-width="1.6" stroke-linecap="round" stroke-linejoin="round"/>`;
}

export const community: Variant = {
    kicker: 'COMMUNITY',
    pinch: 'hello',

    art: () => `<svg class="net" viewBox="0 0 100 114" aria-hidden="true">${network(true)}</svg>`,

    // The live network sits at 50cqw and spans 40cqw by the full height.
    og: () => [ogLayer(`<svg x="600" y="0" width="480" height="630" viewBox="0 0 100 114">${network(false)}</svg>`)],
};
