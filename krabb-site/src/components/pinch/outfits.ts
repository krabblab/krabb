import { drawPinch } from './draw.ts';

import type { PoseName } from './poses.ts';

/*
 * Outfits Pinch wears on covers, drawn in Pinch's own 210-unit space and in its flat
 * palette. Headwear sits behind the eyes, so it rests on the shell, and eyewear in front.
 */
interface Outfit {
    behind: string;
    front: string;
}

export const outfits = {
    none: { behind: '', front: '' },
    party: {
        behind: '<g transform="rotate(-8 100 66)"><path d="M84 68 L100 16 L116 68 Z" fill="#F4F1EC"/>'
            + '<path d="M89 54 L111 54 M93 41 L107 41 M97 29 L103 29" stroke="#FF6F2C" stroke-width="4" stroke-linecap="round"/>'
            + '<circle cx="100" cy="14" r="6" fill="#FF6F2C"/></g>',
        front: '',
    },
    hardhat: {
        behind: '<path d="M66 64 Q66 28 100 28 Q134 28 134 64 Z" fill="#F4F1EC"/>'
            + '<path d="M100 30 L100 62" stroke="#CDC4B6" stroke-width="6" stroke-linecap="round"/>'
            + '<path d="M56 61 L144 61 Q147 69 139 69 L61 69 Q53 69 56 61 Z" fill="#F4F1EC"/>',
        front: '',
    },
    shades: {
        behind: '',
        front: '<rect x="61" y="61" width="37" height="21" rx="9" fill="#12161A"/>'
            + '<rect x="102" y="61" width="37" height="21" rx="9" fill="#12161A"/>'
            + '<path d="M96 66 L104 66" stroke="#12161A" stroke-width="4" stroke-linecap="round"/>'
            + '<path d="M68 67 L78 64 M109 67 L119 64" stroke="#F4F1EC" stroke-width="2.6" stroke-linecap="round" opacity=".55"/>',
    },
    scholar: {
        behind: '<path d="M82 48 L82 64 Q100 70 118 64 L118 48 Z" fill="#3A4249"/>'
            + '<path d="M64 44 L100 30 L136 44 L100 58 Z" fill="#4A535A"/>'
            + '<path d="M100 44 L128 48 L130 64" fill="none" stroke="#FF6F2C" stroke-width="2.6" stroke-linecap="round"/>'
            + '<circle cx="130" cy="67" r="3.4" fill="#FF6F2C"/>',
        front: '<circle cx="80" cy="72" r="18" fill="none" stroke="#1E2327" stroke-width="3.2"/>'
            + '<circle cx="120" cy="72" r="18" fill="none" stroke="#1E2327" stroke-width="3.2"/>'
            + '<path d="M97 70 Q100 66 103 70" fill="none" stroke="#1E2327" stroke-width="3.2" stroke-linecap="round"/>',
    },
    explorer: {
        behind: '<path d="M70 62 Q70 30 100 30 Q130 30 130 62 Z" fill="#3A4249"/>'
            + '<rect x="70" y="51" width="60" height="7" fill="#FF6F2C"/>'
            + '<path d="M52 61 Q100 52 148 61 Q148 69 100 67 Q52 69 52 61 Z" fill="#3A4249"/>',
        front: '',
    },
    beanie: {
        behind: '<path d="M72 64 Q72 28 100 28 Q128 28 128 64 Z" fill="#1E2327"/>'
            + '<rect x="69" y="53" width="62" height="12" rx="6" fill="#3A4249"/>'
            + '<circle cx="100" cy="25" r="8" fill="#FF6F2C"/>',
        front: '',
    },
} satisfies Record<string, Outfit>;

export type OutfitName = keyof typeof outfits;

export const outfitNames = Object.keys(outfits) as [OutfitName, ...OutfitName[]];

/**
 * Pinch in POSE wearing OUTFIT, as one still SVG body in a 210 × 182 box, with room above
 * the shell for a hat. Animation classes are dropped: a hat could not follow a hop.
 */
export function dressedPinch(pose: PoseName, outfit: OutfitName): string {
    const body = drawPinch(pose)
        .replace(/^<svg[^>]*>/, '')
        .replace(/<\/svg>$/, '')
        .replace(/ class="pn-[^"]*"/g, '')
        .replace(/ style="animation-delay:[^"]*"/g, '');

    const dress = outfits[outfit];

    return `${dress.behind}${body}${dress.front}`;
}
