import { card, coral, liveMark, ogLayer, ogMark } from '../art.ts';
import { cq, type Variant } from '../types.ts';

const rings = [
    { size: 58, opacity: 0.14, delay: -2.4 },
    { size: 47, opacity: 0.26, delay: -1.8 },
    { size: 36, opacity: 0.42, delay: -1.2 },
    { size: 26, opacity: 0.7, delay: -0.6 },
    { size: 17, opacity: 1, delay: 0 },
];

/** Concentric molting shells around the mark: a new version grew out of the last. */
export const release: Variant = {
    kicker: 'RELEASE',
    pinch: 'celebrating',

    art: () => '<div class="cover-art" aria-hidden="true">'
        + rings.map((ring, index) => {
            const fill = index === rings.length - 1 ? `background:${card};` : '';

            return `<span class="ring" style="width:${ring.size}cqw;height:${ring.size}cqw;`
                + `opacity:${ring.opacity};animation-delay:${ring.delay}s;${fill}"></span>`;
        }).join('')
        + liveMark()
        + '</div>',

    og: () => {
        const cx = 73 * cq;
        const cy = 315;

        const shapes = rings.map((ring, index) => {
            const size = ring.size * cq;
            const fill = index === rings.length - 1 ? card : 'none';

            return `<rect x="${cx - size / 2}" y="${cy - size / 2}" width="${size}" height="${size}" `
                + `rx="${size * 0.24}" fill="${fill}" stroke="${coral}" stroke-width="${0.18 * cq}" `
                + `opacity="${ring.opacity}"/>`;
        }).join('');

        return [ogLayer(shapes), ogMark(cx, cy)];
    },
};
