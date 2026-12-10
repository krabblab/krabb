import { poses, type Mouth, type Pose, type PoseName } from './poses.ts';

const coral = '#FF6F2C';
const coralDeep = '#B8480B';
const slate = '#1E2327';
const ivory = '#F4F1EC';
const peach = '#FFD2B5';
const grey = '#3A4249';

const mouths: Record<Exclude<Mouth, 'open'>, string> = {
    smirk: 'M95 106 Q104 110 113 101',
    flat: 'M95 106 Q104 104 112 106',
    o: 'M100 106 Q104 101 108 106 Q104 111 100 106',
    wavy: 'M92 106 Q97 101 102 106 Q107 111 112 106',
    small: 'M98 106 Q103 109 108 106',
    firm: 'M94 106 Q103 109 112 105',
};

// Space Grotesk Bold outlines at 1000 units, so the marks render without the web font.
const glyphs = {
    '?': {
        advance: 578,
        d: 'M341-230L209-230L209-254Q209-305 230-338Q250-371 296-393L313-401Q358-422 382-446Q406-470 406-510Q406-539 392-560Q377-580 351-591Q325-602 290-602Q254-602 226-590Q197-578 181-554Q164-530 164-494L164-472L34-472L34-492Q34-561 68-611Q102-661 160-688Q218-714 290-714Q361-714 417-688Q472-662 504-616Q536-570 536-510Q536-450 514-412Q492-373 459-350Q425-326 390-309L373-301Q355-293 348-282Q341-270 341-248L341-230ZM279 14Q239 14 212-13Q184-39 184-81Q184-123 212-150Q239-176 279-176Q320-176 347-150Q374-123 374-81Q374-39 347-13Q320 14 279 14Z',
    },
    z: {
        advance: 518,
        d: 'M470 0L52 0L52-150L324-376L324-392L62-392L62-496L462-496L462-346L190-120L190-104L470-104L470 0Z',
    },
} as const;

interface GlyphOptions {
    centre?: boolean;
    className?: string;
    style?: string;
}

function glyph(char: keyof typeof glyphs, x: number, y: number, size: number, fill: string, options: GlyphOptions = {}): string {
    const scale = size / 1000;
    const left = options.centre ? x - (glyphs[char].advance * scale) / 2 : x;
    const cls = options.className ? ` class="${options.className}"` : '';
    const style = options.style ? ` style="${options.style}"` : '';

    return `<g${cls}${style}><path d="${glyphs[char].d}" fill="${fill}" transform="translate(${left} ${y}) scale(${scale})"/></g>`;
}

/**
 * Each motion's first keyframe as an SVG transform. CSS animations override it on the page;
 * static renders, exports, and reduced motion keep it.
 */
const rest: Record<string, string> = {
    'pn-wave': 'rotate(-6 152 112)',
    'pn-cheer-l': 'rotate(6 48 112)',
    'pn-cheer-r': 'rotate(-6 152 112)',
    'pn-tilt': 'rotate(-6 100 170)',
};

const round = (value: number): number => Math.round(value * 10) / 10;

const body = 'M36 128 Q36 72 100 72 Q164 72 164 128 Q164 154 100 154 Q36 154 36 128 Z';

// The board clips an ellipse to the body; this is that intersection's exact outline, so any
// number of Pinches can share a page without clashing clip path ids.
const belly = 'M44.28 143.34 A62 38 0 0 1 155.72 143.34 Q140.98 154 100 154 Q59.02 154 44.28 143.34 Z';

const kMark = (fill: string): string => `<rect x="40" y="28" width="30" height="144" rx="15" fill="${fill}"/>`
    + `<path d="M78 100 L136 42 L160 70" fill="none" stroke="${fill}" stroke-width="26" stroke-linecap="round" stroke-linejoin="round"/>`
    + `<path d="M78 100 L136 158 L160 130" fill="none" stroke="${fill}" stroke-width="26" stroke-linecap="round" stroke-linejoin="round"/>`;

const scar = `<g transform="translate(64 108) rotate(-12) scale(0.085) translate(-105 -100)">${kMark(coralDeep)}</g>`;

function eyes(pose: Pose): string {
    const whites = `<circle cx="80" cy="70" r="16" fill="${ivory}" stroke="${coral}" stroke-width="2.6"/>`
        + `<circle cx="120" cy="70" r="16" fill="${ivory}" stroke="${coral}" stroke-width="2.6"/>`;
    const kind = pose.eyes ?? 'open';

    if (kind === 'happy') {
        return whites + `<path d="M70 73 Q80 63 90 73 M110 73 Q120 63 130 73" fill="none" stroke="${slate}" stroke-width="3.5" stroke-linecap="round"/>`;
    }

    if (kind === 'sleep') {
        return whites + `<path d="M70 70 Q80 76 90 70 M110 70 Q120 76 130 70" fill="none" stroke="${slate}" stroke-width="3.5" stroke-linecap="round"/>`;
    }

    const base = pose.look ?? [0, 0];
    const left = pose.lookApart?.left ?? base;
    const right = pose.lookApart?.right ?? base;
    const radius = pose.pupil ?? 8;

    // Only free-looking eyes follow the pointer; a set gaze stays where the mood puts it.
    const follows = !pose.still && pose.look === undefined && pose.lookApart === undefined;

    const pupils = `<circle cx="${round(80 + left[0])}" cy="${round(71 + left[1])}" r="${radius}" fill="${slate}"/>`
        + `<circle cx="${round(120 + right[0])}" cy="${round(71 + right[1])}" r="${radius}" fill="${slate}"/>`
        + `<circle cx="${round(82.4 + left[0])}" cy="${round(67.6 + left[1])}" r="2.8" fill="#FFFFFF"/>`
        + `<circle cx="${round(122.4 + right[0])}" cy="${round(67.6 + right[1])}" r="2.8" fill="#FFFFFF"/>`;
    const looking = follows ? `<g class="pn-look">${pupils}</g>` : pupils;

    return whites + (pose.still ? looking : `<g class="pn-blink">${looking}</g>`);
}

function mouth(pose: Pose): string {
    if (pose.mouth === 'open') {
        return `<path d="M93 101 Q102 117 111 101 Z" fill="${slate}" stroke="${slate}" stroke-width="2.5" stroke-linejoin="round"/>`
            + `<ellipse cx="102" cy="109" rx="4.5" ry="2.6" fill="${coral}"/>`;
    }

    const dimple = pose.dimple
        ? `<path d="M112.5 98.5 Q115.5 100 115 103" fill="none" stroke="${slate}" stroke-width="3" stroke-linecap="round"/>`
        : '';

    return `<path d="${mouths[pose.mouth]}" fill="none" stroke="${slate}" stroke-width="4.5" stroke-linecap="round" stroke-linejoin="round"/>${dimple}`;
}

// Props are held in the flat palette: Slate grey, Ivory, and Pinch Peach with a Coral rim.
const magnifier = `<path d="M183 77 L190 64" stroke="${grey}" stroke-width="5" stroke-linecap="round"/>`
    + `<circle cx="194" cy="54" r="12" fill="${grey}"/>`
    + `<circle cx="194" cy="54" r="8" fill="${ivory}"/>`
    + '<path d="M189.5 51 Q191 47.5 195 47" fill="none" stroke="#FFFFFF" stroke-width="2" stroke-linecap="round"/>';

const laptop = `<path d="M70 150 L130 150 L136 158 L64 158 Z" fill="${grey}"/>`
    + `<rect x="76" y="124" width="48" height="28" rx="4" fill="${slate}"/>`
    + `<path d="M83 132 L88 136 L83 140" fill="none" stroke="${coral}" stroke-width="2.5" stroke-linecap="round" stroke-linejoin="round"/>`
    + `<rect class="pn-cur" x="92" y="138" width="8" height="2.6" rx="1" fill="${ivory}"/>`;

const book = `<path d="M72 128 L128 128 L130 154 L70 154 Z" fill="${grey}"/>`
    + `<path d="M100 130 Q88 126 75 129 L74 151 Q88 149 100 153 Z" fill="${ivory}"/>`
    + `<path d="M100 130 Q112 126 125 129 L126 151 Q112 149 100 153 Z" fill="${peach}"/>`
    + '<path d="M80 135 L94 136 M80 140 L94 141 M80 145 L91 146 M106 136 L120 135 M106 141 L120 140 M106 146 L117 145" stroke="#CDC4B6" stroke-width="1.6" stroke-linecap="round"/>';

const shield = `<path d="M100 114 Q110 120 122 120 Q122 146 100 158 Q78 146 78 120 Q90 120 100 114 Z" fill="${peach}" stroke="${coral}" stroke-width="2.6" stroke-linejoin="round"/>`
    + `<g transform="translate(100 137) scale(0.13) translate(-105 -100)">${kMark(coral)}</g>`;

// The magnifier sits in the raised right claw; the others are held between the front claws.
const held: Partial<Record<NonNullable<Pose['prop']>, string>> = { laptop, book, shield };

const confetti: [number, number, number, number, number, string, number][] = [
    [44, 40, 7, 4, 1, coral, 0],
    [66, 34, 6, 6, 3, peach, -0.6],
    [146, 38, 7, 4, 1, coral, -1.2],
    [102, 30, 5, 5, 1, ivory, -1.8],
    [128, 44, 6, 4, 1, peach, -0.3],
    [84, 46, 5, 5, 2.5, coral, -1.5],
];

function extra(pose: Pose): string {
    switch (pose.extra) {
        case 'think':
            return `<circle class="p-dot" cx="146" cy="52" r="3.5" fill="${coral}"/>`
                + `<circle class="p-dot p-dot2" cx="157" cy="43" r="5" fill="${coral}"/>`
                + `<circle class="p-dot p-dot3" cx="171" cy="36" r="6.5" fill="${coral}"/>`;
        case 'ask':
            return '<g class="pn-pop">'
                + `<circle cx="158" cy="46" r="14" fill="${ivory}" stroke="${coral}" stroke-width="3"/>`
                + glyph('?', 158, 53, 19, slate, { centre: true })
                + '</g>';
        case 'lost':
            return glyph('?', 146, 54, 22, coral, { className: 'pn-pop' })
                + glyph('?', 44, 56, 16, coral, { className: 'pn-pop', style: 'animation-delay:-1s' });
        case 'sleep':
            return glyph('z', 140, 58, 19, coral, { className: 'pn-z' })
                + glyph('z', 155, 44, 14, coral, { className: 'pn-z pn-z2' });
        case 'sparkles':
            return `<path class="pn-pop" d="M150 40 l3 8 l8 3 l-8 3 l-3 8 l-3 -8 l-8 -3 l8 -3 Z" fill="${coral}"/>`
                + `<path class="pn-pop" d="M48 44 l2 5 l5 2 l-5 2 l-2 5 l-2 -5 l-5 -2 l5 -2 Z" fill="${coral}" style="animation-delay:-1s"/>`;
        case 'confetti':
            return confetti.map(([x, y, width, height, radius, fill, delay]) => {
                const style = delay === 0 ? '' : ` style="animation-delay:${delay}s"`;

                return `<rect class="pn-conf" x="${x}" y="${y}" width="${width}" height="${height}" rx="${radius}" fill="${fill}"${style}/>`;
            }).join('');
        default:
            return '';
    }
}

/** A motion group inside a resting group that holds its first keyframe for static renders. */
function motion(value: string | undefined): string {
    if (!value) {
        return '<g><g>';
    }

    const resting = rest[value] ? ` class="pn-rest" transform="${rest[value]}"` : '';

    return `<g${resting}><g class="${value}">`;
}

function frontClaw(side: 'left' | 'right', tap: boolean): string {
    const motionClass = tap ? ` class="pn-tap-${side === 'left' ? 'l' : 'r'}"` : '';
    const arm = side === 'left' ? 'M40 132 Q34 160 54 162' : 'M160 132 Q166 160 146 162';
    const jaw = side === 'left'
        ? 'M70.0 154.3 L80.4 149.6 A15.0 15.0 0 1 1 68.0 143.0 Z'
        : 'M130.0 154.3 L132.0 143.0 A15.0 15.0 0 1 1 119.6 149.6 Z';

    return `<g${motionClass}><path d="${arm}" fill="none" stroke="${coral}" stroke-width="11" stroke-linecap="round"/>`
        + `<path class="pn-jaw" d="${jaw}" fill="${coral}" stroke="${coral}" stroke-width="3" stroke-linejoin="round"/></g>`;
}

function raisedClaw(side: 'left' | 'right', pose: Pose): string {
    const arm = side === 'left' ? 'M48 112 L28 94' : 'M152 112 L172 94';
    const jaw = side === 'left'
        ? 'M18.0 78.3 L20.0 67.0 A15.0 15.0 0 1 1 7.6 73.6 Z'
        : 'M182.0 78.3 L192.4 73.6 A15.0 15.0 0 1 1 180.0 67.0 Z';
    const prop = side === 'right' && pose.prop === 'magnifier' ? magnifier : '';

    return motion(side === 'left' ? pose.left : pose.right)
        + `<path d="${arm}" stroke="${coral}" stroke-width="12" stroke-linecap="round"/>`
        + prop
        + `<path d="${jaw}" fill="${coral}" stroke="${coral}" stroke-width="3" stroke-linejoin="round"/>`
        + '</g></g>';
}

/**
 * Draws Pinch as SVG markup, part for part as on the Pinch board. The same markup renders
 * live (pinch.css animates the classes), in Open Graph images, and in the static exports.
 */
export function drawPinch(name: PoseName): string {
    const pose: Pose = poses[name];
    const state = pose.still ? ' class="pn-still"' : pose.snap ? ' class="pn-snap"' : '';
    const bob = pose.whole || pose.still ? '' : ' class="pn-bob"';
    const tap = pose.tap === true;

    return '<svg viewBox="0 28 210 154" xmlns="http://www.w3.org/2000/svg">'
        + `<g${state}>`
        + '<ellipse class="pn-shadow" cx="100" cy="176" rx="72" ry="5" fill="#000000" opacity=".15"/>'
        + motion(pose.whole)
        + `<g${bob}>`
        + `<g stroke="${coral}" stroke-width="9" stroke-linecap="round" stroke-linejoin="round" fill="none">`
        + '<path d="M46 120 L24 128 L14 142"/><path d="M44 134 L24 146 L18 160"/>'
        + '<path d="M154 120 L176 128 L186 142"/><path d="M156 134 L176 146 L182 160"/>'
        + '</g>'
        + (pose.left ? raisedClaw('left', pose) : '')
        + (pose.right ? raisedClaw('right', pose) : '')
        + `<path d="${body}" fill="${coral}"/>`
        + `<path d="${belly}" fill="${peach}"/>`
        + scar
        + eyes(pose)
        + mouth(pose)
        + (pose.prop ? held[pose.prop] ?? '' : '')
        + (pose.left ? '' : frontClaw('left', tap))
        + (pose.right ? '' : frontClaw('right', tap))
        + '</g></g></g>'
        + extra(pose)
        + '</g></svg>';
}

/** Pinch's drawing is 210 × 154 units; layouts size its box from this. */
export const pinchAspect = 154 / 210;
