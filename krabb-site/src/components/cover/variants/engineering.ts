import { coral, faint, ivory, liveMark, ogLayer, ogMark } from '../art.ts';
import { h } from '../../../lib/og/node.ts';
import { cq, type Variant } from '../types.ts';

const chips = [
    { label: 'Ollama', x: -17, y: -15 },
    { label: 'Telegram', x: 13, y: -18 },
    { label: 'MCP', x: 20, y: 4 },
    { label: 'A2A', x: -21, y: 9 },
    { label: 'SQLite', x: 2, y: 19 },
];

/** Plugins orbiting a small core. */
export const engineering: Variant = {
    kicker: 'ENGINEERING',
    pinch: 'working',

    art: () => '<div class="cover-art" aria-hidden="true">'
        + '<span class="orbit" style="width:46cqw;height:46cqw"><i></i></span>'
        + '<span class="orbit rev" style="width:28cqw;height:28cqw"><i></i></span>'
        + liveMark()
        + chips.map((chip, index) =>
            `<span class="chip" style="left:${chip.x}cqw;top:${chip.y}cqw;animation-delay:${-index}s">${chip.label}</span>`,
        ).join('')
        + '</div>',

    og: () => {
        const cx = 73 * cq;
        const cy = 315;

        const orbit = (size: number): string => {
            const r = (size * cq) / 2;

            return `<circle cx="${cx}" cy="${cy}" r="${r}" fill="none" stroke="${faint}" stroke-width="${0.15 * cq}" stroke-dasharray="8 8"/>`
                + `<circle cx="${cx}" cy="${cy - r}" r="${0.7 * cq}" fill="${coral}"/>`;
        };

        const labels = chips.map((chip) => h('div', {
            position: 'absolute',
            left: cx + chip.x * cq,
            top: cy + chip.y * cq,
            transform: 'translate(-50%, -50%)',
            display: 'flex',
            padding: `${0.7 * cq}px ${1.3 * cq}px`,
            border: `1.5px solid #3A4249`,
            borderRadius: 99,
            background: '#232A2F',
            fontFamily: 'JetBrains Mono',
            fontSize: 1.3 * cq,
            color: ivory,
        }, chip.label));

        return [ogLayer(orbit(46) + orbit(28)), ogMark(cx, cy), ...labels];
    },
};
