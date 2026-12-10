import { dressedPinch, type OutfitName } from '../pinch/outfits.ts';

import type { PoseName } from '../pinch/poses.ts';

/*
 * Blog covers: one scene per tag. A scene is a ground with a quiet pattern, a round porthole
 * on the right, and Pinch inside it in a mood and outfit that say what the post is about. The
 * art is one 1200 × 630 SVG that both the page and the Open Graph render draw, so they match.
 */
export interface Scene {
    /** The chip text when a post sets none. */
    kicker: string;
    pose: PoseName;
    outfit: OutfitName;
    ground: string;
    /** SVG drawn over the ground, under the porthole. */
    pattern: string;
    porthole: string;
    /** SVG drawn around the porthole, such as a ring or a glow. */
    halo: string;
    ink: string;
    chip: string;
    chipInk: string;
}

const coral = '#FF6F2C';
const slate = '#1E2327';
const ivory = '#F4F1EC';

// The porthole's circle, shared by every scene.
const cx = 889;
const cy = 315;
const r = 275;

function tile(id: string, width: number, height: number, body: string, extra = ''): string {
    return `<defs><pattern id="${id}" width="${width}" height="${height}" patternUnits="userSpaceOnUse"${extra}>${body}</pattern></defs>`
        + `<rect width="1200" height="630" fill="url(#${id})"/>`;
}

export const scenes = {
    release: {
        kicker: 'RELEASE',
        pose: 'celebrating',
        outfit: 'party',
        ground: coral,
        pattern: tile('cover-dots', 48, 48, `<circle cx="24" cy="24" r="3" fill="${slate}" fill-opacity=".14"/>`),
        porthole: slate,
        halo: '',
        ink: slate,
        chip: slate,
        chipInk: slate,
    },
    engineering: {
        kicker: 'ENGINEERING',
        pose: 'working',
        outfit: 'hardhat',
        ground: slate,
        pattern: tile('cover-grid', 42, 42, `<path d="M0 .75H42M.75 0V42" stroke="${ivory}" stroke-opacity=".06" stroke-width="1.5"/>`),
        porthole: '#2B3339',
        halo: `<circle cx="${cx}" cy="${cy}" r="${r - 1.5}" fill="none" stroke="${coral}" stroke-opacity=".35" stroke-width="3"/>`,
        ink: ivory,
        chip: coral,
        chipInk: '#FF8A52',
    },
    security: {
        kicker: 'SECURITY',
        pose: 'guarding',
        outfit: 'shades',
        ground: '#12161A',
        pattern: tile('cover-stripes', 28, 28, `<rect width="2" height="28" fill="${coral}" fill-opacity=".07"/>`, ' patternTransform="rotate(45)"'),
        porthole: '#232A2F',
        halo: `<defs><radialGradient id="cover-glow"><stop offset=".8" stop-color="${coral}" stop-opacity=".25"/><stop offset="1" stop-color="${coral}" stop-opacity="0"/></radialGradient></defs>`
            + `<circle cx="${cx}" cy="${cy}" r="${r + 60}" fill="url(#cover-glow)"/>`
            + `<circle cx="${cx}" cy="${cy}" r="${r + 1.5}" fill="none" stroke="${coral}" stroke-width="3"/>`,
        ink: ivory,
        chip: coral,
        chipInk: '#FF8A52',
    },
    guide: {
        kicker: 'GUIDE',
        pose: 'reading',
        outfit: 'scholar',
        ground: ivory,
        pattern: tile('cover-ruled', 1200, 44, `<rect width="1200" height="1.5" fill="${slate}" fill-opacity=".07"/>`),
        porthole: slate,
        halo: '',
        ink: slate,
        chip: slate,
        chipInk: slate,
    },
    roadmap: {
        kicker: 'ROADMAP',
        pose: 'searching',
        outfit: 'explorer',
        ground: slate,
        pattern: `<path d="M-20 560 C 180 520, 260 420, 420 450 S 640 560, 760 430 S 980 160, 1220 120" fill="none" stroke="${coral}" stroke-opacity=".28" stroke-width="4" stroke-dasharray="2 18" stroke-linecap="round"/>`
            + `<circle cx="420" cy="450" r="9" fill="none" stroke="${coral}" stroke-opacity=".45" stroke-width="3"/>`,
        porthole: ivory,
        halo: '',
        ink: ivory,
        chip: coral,
        chipInk: '#FF8A52',
    },
    community: {
        kicker: 'COMMUNITY',
        pose: 'hello',
        outfit: 'beanie',
        ground: '#B8480B',
        pattern: tile('cover-rings', 96, 96, `<circle cx="48" cy="48" r="20" fill="none" stroke="${ivory}" stroke-opacity=".1" stroke-width="2.5"/>`),
        porthole: ivory,
        halo: '',
        ink: ivory,
        chip: ivory,
        chipInk: ivory,
    },
} satisfies Record<string, Scene>;

export type SceneName = keyof typeof scenes;

export const sceneNames = Object.keys(scenes) as [SceneName, ...SceneName[]];

/** The whole art of a cover: ground, pattern, porthole, and Pinch dressed for the scene. */
export function sceneArt(name: SceneName, pose?: PoseName, outfit?: OutfitName): string {
    const scene: Scene = scenes[name];
    const pinch = dressedPinch(pose ?? scene.pose, outfit ?? scene.outfit);

    return '<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 1200 630" preserveAspectRatio="xMidYMid slice">'
        + `<rect width="1200" height="630" fill="${scene.ground}"/>`
        + scene.pattern
        + scene.halo
        + `<circle cx="${cx}" cy="${cy}" r="${r}" fill="${scene.porthole}"/>`
        + `<svg x="600" y="70" width="540" height="468" viewBox="0 0 210 182">${pinch}</svg>`
        + '</svg>';
}

/** Short titles run large. A long word or a long title steps down, so three lines still fit. */
export function titleSize(title: string): number {
    const longest = Math.max(...title.split(/\s+/).map((word) => word.length));

    return longest > 9 || title.length > 18 ? 96 : 112;
}

/** The K mark in a color, for the cover's foot. */
export function coverMark(color: string): string {
    const stroke = `fill="none" stroke="${color}" stroke-width="26" stroke-linecap="round" stroke-linejoin="round"`;

    return `<svg xmlns="http://www.w3.org/2000/svg" viewBox="40 28 133 144" width="30" height="33" aria-hidden="true">`
        + `<rect x="40" y="28" width="30" height="144" rx="15" fill="${color}"/>`
        + `<path d="M78 100 L136 42 L160 70" ${stroke}/><path d="M78 100 L136 158 L160 130" ${stroke}/></svg>`;
}
