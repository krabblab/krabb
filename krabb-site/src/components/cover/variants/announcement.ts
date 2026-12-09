import { ogPinch } from '../art.ts';
import { drawPinch } from '../../pinch/draw.ts';
import { cq, type Variant } from '../types.ts';

/** A big Pinch whose speech bubble carries the headline; the cover places the bubble. */
export const announcement: Variant = {
    kicker: 'NEWS',
    pinch: 'hello',
    copy: 'bubble',

    art: (text) => {
        const pose = text.pinch === 'none' ? 'hello' : text.pinch;

        return `<div class="cover-pinch cover-pinch-lead pinch" data-animate>${drawPinch(pose)}</div>`;
    },

    og: (text) => [ogPinch(text.pinch === 'none' ? 'hello' : text.pinch, 58 * cq, 16 * cq, 38 * cq)],
};
