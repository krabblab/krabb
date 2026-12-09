import { coral, ogPinch } from '../art.ts';
import { drawPinch } from '../../pinch/draw.ts';
import { escape } from '../../../lib/html.ts';
import { h } from '../../../lib/og/node.ts';
import { cq, type CoverText, type Variant } from '../types.ts';

/** The version from the kicker, such as `v0.2` from `MILESTONE · v0.2.0`. */
function number(text: CoverText): string {
    const match = /v\d+(\.\d+)?/i.exec(text.kicker) ?? /v\d+(\.\d+)?/i.exec(text.title);

    return match ? match[0].toLowerCase() : 'v1.0';
}

/** Pinch standing on top of a big version number. */
export const milestone: Variant = {
    kicker: 'MILESTONE',
    pinch: 'celebrating',

    art: (text) => {
        const pose = text.pinch === 'none' ? 'celebrating' : text.pinch;

        return `<div class="cover-pinch cover-pinch-top pinch" data-animate>${drawPinch(pose)}</div>`
            + `<p class="cover-number" aria-hidden="true">${escape(number(text))}</p>`;
    },

    og: (text) => [
        ogPinch(text.pinch === 'none' ? 'celebrating' : text.pinch, 63 * cq, 3 * cq, 24 * cq),
        h('div', {
            position: 'absolute',
            left: 56 * cq,
            top: 23 * cq,
            width: 38 * cq,
            display: 'flex',
            justifyContent: 'center',
            fontFamily: 'Space Grotesk',
            fontWeight: 700,
            fontSize: 20 * cq,
            letterSpacing: '-0.06em',
            lineHeight: 1,
            color: coral,
        }, number(text)),
    ],
};
