import { ivory, ogPinch, slate } from '../art.ts';
import { drawPinch } from '../../pinch/draw.ts';
import { h } from '../../../lib/og/node.ts';
import { cq, type Variant } from '../types.ts';

/** Pinch alone, saying hello. */
export const mascot: Variant = {
    kicker: 'HELLO',
    pinch: 'hello',

    art: (text) => {
        const pose = text.pinch === 'none' ? 'hello' : text.pinch;

        // The greeting belongs to the hello pose; other moods speak for themselves.
        const bubble = pose === 'hello' ? '<div class="cover-bubble" aria-hidden="true">Hi, I\'m Pinch.</div>' : '';

        return `<div class="cover-pinch pinch" data-animate>${drawPinch(pose)}</div>${bubble}`;
    },

    og: (text) => [
        // A still image can't wave, so the static render of the greeting is Pinch resting.
        ogPinch(text.pinch === 'none' || text.pinch === 'hello' ? 'resting' : text.pinch, 54 * cq, 11 * cq, 40 * cq),
        ...(text.pinch !== 'none' && text.pinch !== 'hello' ? [] : [h('div', {
            position: 'absolute',
            left: 74 * cq,
            top: 4 * cq,
            display: 'flex',
            padding: `${cq}px ${1.8 * cq}px`,
            borderRadius: `${2 * cq}px ${2 * cq}px ${2 * cq}px ${0.4 * cq}px`,
            background: ivory,
            color: slate,
            fontFamily: 'Space Grotesk',
            fontWeight: 700,
            fontSize: 2.2 * cq,
        }, 'Hi, I\'m Pinch.')]),
    ],
};
