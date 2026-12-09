import { coral, faint, ivory, line, muted, slate } from '../art.ts';
import { escape } from '../../../lib/html.ts';
import { h } from '../../../lib/og/node.ts';
import { cq, type Variant } from '../types.ts';

const milestones = [
    ['v0.1', 'Soft Shell'],
    ['v0.2', 'Steady Claw'],
    ['v0.3', 'Keen Eyestalk'],
    ['v0.4', 'Tiny Pincer'],
    ['v0.5', 'Many Legs'],
    ['v0.6', 'Wide Carapace'],
    ['v0.7', 'Final Molt'],
    ['v1.0', 'Hard Shell'],
] as const;

/** Every release on one line, the shipped one lit. */
export const roadmap: Variant = {
    kicker: 'ROADMAP',
    pinch: 'thinking',

    art: () => '<div class="tl" aria-hidden="true">'
        + milestones.map(([version, name], index) =>
            `<div class="tl-row${index === 0 ? ' on' : ''}"><span>${escape(version)}</span><span>${escape(name)}</span></div>`,
        ).join('')
        + '</div>',

    og: () => [h('div', {
        position: 'absolute',
        left: 57 * cq,
        top: 6.5 * cq,
        bottom: 6.5 * cq,
        width: 22 * cq,
        display: 'flex',
        flexDirection: 'column',
        justifyContent: 'space-between',
        borderLeft: `2px solid ${line}`,
        paddingLeft: 3 * cq,
    }, milestones.map(([version, name], index) => h('div', {
        position: 'relative',
        display: 'flex',
        justifyContent: 'space-between',
        fontFamily: 'JetBrains Mono',
        fontSize: 1.45 * cq,
        fontWeight: index === 0 ? 600 : 400,
        color: index === 0 ? ivory : muted,
    }, [
        h('div', {
            position: 'absolute',
            left: -3.75 * cq,
            top: 2,
            width: 1.3 * cq,
            height: 1.3 * cq,
            borderRadius: cq,
            background: index === 0 ? coral : slate,
            border: `2px solid ${index === 0 ? coral : faint}`,
        }),
        h('div', { display: 'flex' }, version),
        h('div', { display: 'flex' }, name),
    ])))],
};
