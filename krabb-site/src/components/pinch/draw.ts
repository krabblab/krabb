import { poses, type Mouth, type Pose, type PoseName } from './poses.ts';

const coral = '#FF6F2C';
const slate = '#1E2327';
const ivory = '#F4F1EC';
const peach = '#FFD2B5';
const grey = '#3A4249';

const mouths: Record<Exclude<Mouth, 'open'>, string> = {
    smile: 'M89 106 Q100 115 111 106',
    flat: 'M92 109 Q101 106 110 108',
    o: 'M96 108 Q100 103 104 108 Q100 113 96 108',
    wavy: 'M88 108 Q94 103 100 108 Q106 113 112 108',
    small: 'M95 108 Q100 111 105 108',
    firm: 'M90 107 Q100 112 110 107',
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
 * static renders, exports, and reduced motion keep it, so a raised pincer stays raised.
 */
const rest: Record<string, string> = {
    'pn-wave': 'rotate(6 56 108)',
    'pn-cheer-l': 'rotate(-6 56 108)',
    'pn-cheer-r': 'rotate(-62 144 116)',
    'pn-lift-r': 'rotate(-24 144 116)',
    'pn-tilt': 'rotate(-6 100 170)',
};

const round = (value: number): number => Math.round(value * 10) / 10;

function eyes(pose: Pose): string {
    const kind = pose.eyes ?? 'open';

    if (kind === 'happy') {
        return `<path d="M71 47 Q80 37 89 47 M111 45 Q120 35 129 45" fill="none" stroke="${slate}" stroke-width="3.5" stroke-linecap="round"/>`;
    }

    if (kind === 'sleep') {
        return `<path d="M71 44 Q80 50 89 44 M111 42 Q120 48 129 42" fill="none" stroke="${slate}" stroke-width="3.5" stroke-linecap="round"/>`;
    }

    const base = pose.look ?? [0, 0];
    const left = pose.lookApart?.left ?? base;
    const right = pose.lookApart?.right ?? base;
    const radius = pose.pupil ?? 8;

    // Only free-looking eyes follow the pointer; a set gaze stays where the mood puts it.
    const follows = pose.look === undefined && pose.lookApart === undefined;

    const pupils = `<circle cx="${round(85 + left[0])}" cy="${round(46 + left[1])}" r="${radius}" fill="${slate}"/>`
        + `<circle cx="${round(125 + right[0])}" cy="${round(44 + right[1])}" r="${radius}" fill="${slate}"/>`
        + `<circle cx="${round(87.5 + left[0])}" cy="${round(42.5 + left[1])}" r="3" fill="#FFFFFF"/>`
        + `<circle cx="${round(127.5 + right[0])}" cy="${round(40.5 + right[1])}" r="3" fill="#FFFFFF"/>`;

    return `<g class="pn-blink">${follows ? `<g class="pn-look">${pupils}</g>` : pupils}</g>`;
}

function mouth(kind: Mouth): string {
    if (kind === 'open') {
        return `<path d="M90 103 Q100 120 110 103 Z" fill="${slate}" stroke="${slate}" stroke-width="2.5" stroke-linejoin="round"/>`
            + `<ellipse cx="100" cy="111" rx="4.5" ry="2.6" fill="${coral}"/>`;
    }

    return `<path d="${mouths[kind]}" fill="none" stroke="${slate}" stroke-width="4.5" stroke-linecap="round" stroke-linejoin="round"/>`;
}

// Props sit in a pincer's notch, in the flat palette: Slate grey, Ivory and Pinch Peach.
const magnifier = `<path d="M31 80 L22 63" stroke="${grey}" stroke-width="5" stroke-linecap="round"/>`
    + `<circle cx="16" cy="52" r="12" fill="${grey}"/>`
    + `<circle cx="16" cy="52" r="8" fill="${ivory}"/>`
    + '<path d="M11.5 49 Q13 45.5 17 45" fill="none" stroke="#FFFFFF" stroke-width="2" stroke-linecap="round"/>';

const book = '<g transform="translate(21 60) scale(1.25) rotate(-28) translate(-21 -60) translate(1 -4)">'
    + `<rect x="4" y="50" width="34" height="22" rx="3" fill="${grey}"/>`
    + `<path d="M21 52 Q13 49 6 51 L6 69 Q13 67 21 70 Z" fill="${ivory}"/>`
    + `<path d="M21 52 Q29 49 36 51 L36 69 Q29 67 21 70 Z" fill="${peach}"/>`
    + '<path d="M10 56 L17 56.5 M10 60 L17 60.5 M25 56.5 L32 56 M25 60.5 L32 60" stroke="#CDC4B6" stroke-width="1.4" stroke-linecap="round"/>'
    + '</g>';

const shield = `<path d="M186 66 Q193 70 200 70 Q200 90 186 99 Q172 90 172 70 Q179 70 186 66 Z" fill="${peach}" stroke="${coral}" stroke-width="2.6" stroke-linejoin="round"/>`
    + '<g transform="translate(186 82) scale(0.09) translate(-105 -100)">'
    + `<rect x="40" y="28" width="30" height="144" rx="15" fill="${coral}"/>`
    + `<path d="M78 100 L136 42 L160 70" fill="none" stroke="${coral}" stroke-width="26" stroke-linecap="round" stroke-linejoin="round"/>`
    + `<path d="M78 100 L136 158 L160 130" fill="none" stroke="${coral}" stroke-width="26" stroke-linecap="round" stroke-linejoin="round"/>`
    + '</g>';

const laptop = `<path d="M70 150 L130 150 L136 160 L64 160 Z" fill="${grey}"/>`
    + `<rect x="74" y="124" width="52" height="28" rx="4" fill="${slate}"/>`
    + `<path d="M81 132 L86 136 L81 140" fill="none" stroke="${coral}" stroke-width="2.5" stroke-linecap="round" stroke-linejoin="round"/>`
    + `<rect class="pn-cur" x="90" y="138" width="8" height="2.6" rx="1" fill="${ivory}"/>`;

const confetti: [number, number, number, number, number, string, number][] = [
    [40, 24, 7, 4, 1, coral, 0],
    [66, 16, 6, 6, 3, peach, -0.6],
    [150, 20, 7, 4, 1, coral, -1.2],
    [104, 12, 5, 5, 1, ivory, -1.8],
    [132, 26, 6, 4, 1, peach, -0.3],
    [176, 16, 5, 5, 2.5, coral, -1.5],
];

function extra(pose: Pose): string {
    switch (pose.extra) {
        case 'think':
            return `<circle class="p-dot" cx="148" cy="30" r="4" fill="${coral}"/>`
                + `<circle class="p-dot p-dot2" cx="160" cy="20" r="5.5" fill="${coral}"/>`
                + `<circle class="p-dot p-dot3" cx="175" cy="12" r="7" fill="${coral}"/>`;
        case 'ask':
            return '<g class="pn-pop">'
                + `<circle cx="160" cy="26" r="15" fill="${ivory}" stroke="${coral}" stroke-width="3"/>`
                + glyph('?', 160, 33.5, 20, slate, { centre: true })
                + '</g>';
        case 'lost':
            return glyph('?', 146, 34, 24, coral, { className: 'pn-pop' })
                + glyph('?', 44, 30, 17, coral, { className: 'pn-pop', style: 'animation-delay:-1s' });
        case 'sleep':
            return glyph('z', 142, 36, 20, coral, { className: 'pn-z' })
                + glyph('z', 158, 22, 15, coral, { className: 'pn-z pn-z2' });
        case 'sparkles':
            return `<path class="pn-pop" d="M156 22 l3 8 l8 3 l-8 3 l-3 8 l-3 -8 l-8 -3 l8 -3 Z" fill="${coral}"/>`
                + `<path class="pn-pop" d="M46 22 l2 5 l5 2 l-5 2 l-2 5 l-2 -5 l-5 -2 l5 -2 Z" fill="${coral}" style="animation-delay:-1s"/>`;
        case 'confetti':
            return confetti.map(([x, y, width, height, radius, fill, delay]) => {
                const style = delay === 0 ? '' : ` style="animation-delay:${delay}s"`;

                return `<rect class="pn-conf" x="${x}" y="${y}" width="${width}" height="${height}" rx="${radius}" fill="${fill}"${style}/>`;
            }).join('');
        default:
            return '';
    }
}

/**
 * Draws Pinch as SVG markup, part for part as on the Pinch board. The same markup renders
 * live (pinch.css animates the classes), in Open Graph images, and in the static exports.
 * The belly is its exact outline rather than a clip path, so any number of Pinches can
 * share a page without clashing ids.
 */
export function drawPinch(name: PoseName): string {
    const pose: Pose = poses[name];
    // A motion group sits inside a resting group that holds its first keyframe for static
    // renders; on pages, pinch.css neutralises the resting group and the motion takes over.
    const open = (value: string | undefined): string => {
        if (!value) {
            return '<g><g>';
        }

        const resting = rest[value] ? ` class="pn-rest" transform="${rest[value]}"` : '';

        return `<g${resting}><g class="${value}">`;
    };

    const leftProp = pose.prop === 'magnifier' ? magnifier : pose.prop === 'book' ? book : '';
    const rightProp = pose.prop === 'shield' ? shield : '';

    return '<svg viewBox="0 8 210 172" xmlns="http://www.w3.org/2000/svg">'
        + '<ellipse class="pn-shadow" cx="100" cy="173" rx="58" ry="5" fill="#000000" opacity=".15"/>'
        + open(pose.whole)
        + `<g${pose.whole ? '' : ' class="pn-bob"'}>`
        + `<g stroke="${coral}" stroke-width="9.5" stroke-linecap="round" stroke-linejoin="round" fill="none">`
        + '<path d="M66 146 L54 156 L52 165"/><path d="M82 154 L77 164 L77 171"/>'
        + '<path d="M134 146 L146 156 L148 165"/><path d="M118 154 L123 164 L123 171"/>'
        + '</g>'
        + `<g stroke="${coral}" stroke-width="7" stroke-linecap="round" fill="none"><path d="M88 80 L82 54"/><path d="M112 78 L118 52"/></g>`
        + `<circle cx="80" cy="44" r="16" fill="${ivory}" stroke="${coral}" stroke-width="2.6"/>`
        + `<circle cx="120" cy="42" r="16" fill="${ivory}" stroke="${coral}" stroke-width="2.6"/>`
        + eyes(pose)
        + open(pose.left)
        + `<path d="M56 108 L40 94" stroke="${coral}" stroke-width="12" stroke-linecap="round"/>`
        + leftProp
        + `<path d="M31.0 80.3 L32.5 69.0 A15.0 15.0 0 1 1 20.9 75.2 Z" fill="${coral}" stroke="${coral}" stroke-width="3" stroke-linejoin="round"/>`
        + '</g></g>'
        + open(pose.right)
        + `<path d="M144 116 L162 110" stroke="${coral}" stroke-width="12" stroke-linecap="round"/>`
        + rightProp
        + `<path d="M174.4 100.9 L184.6 97.9 A14.0 14.0 0 1 1 174.9 90.3 Z" fill="${coral}" stroke="${coral}" stroke-width="3" stroke-linejoin="round"/>`
        + '</g></g>'
        + `<ellipse cx="100" cy="116" rx="58" ry="45" fill="${coral}"/>`
        + `<path d="M61.82 149.87 A40 34 0 0 1 138.18 149.87 A58 45 0 0 1 61.82 149.87 Z" fill="${peach}"/>`
        + `<ellipse cx="66" cy="104" rx="8" ry="4.5" fill="${ivory}" opacity=".35"/>`
        + `<ellipse cx="134" cy="104" rx="8" ry="4.5" fill="${ivory}" opacity=".35"/>`
        + mouth(pose.mouth)
        + (pose.prop === 'laptop' ? laptop : '')
        + '</g></g></g>'
        + extra(pose)
        + '</svg>';
}

/** Pinch's drawing is 210 × 172 units; layouts size its box from this. */
export const pinchAspect = 172 / 210;
