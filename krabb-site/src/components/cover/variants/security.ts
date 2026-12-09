import { card, coral, ivory, muted, ogLine, ogTerminal } from '../art.ts';
import { h } from '../../../lib/og/node.ts';
import { cq, type Variant } from '../types.ts';

/** An approval waiting in the terminal: the model asks, the owner decides. */
export const security: Variant = {
    kicker: 'SECURITY',
    pinch: 'guarding',

    art: () => '<div class="cover-term" aria-hidden="true" style="top:10cqw">'
        + '<div class="bar"><span></span><span></span><span></span></div>'
        + '<div class="body">'
        + `<div style="color:${coral};font-weight:600">▌ Approval</div>`
        + '<div>Run a shell command?</div>'
        + `<div style="color:${ivory};background:${card};border-radius:.6cqw;padding:.2cqw .8cqw;margin:.4cqw 0">git push origin main</div>`
        + `<div style="color:${muted}">Reason: Publish the release branch.</div>`
        + `<div style="margin-top:.8cqw"><span style="color:${coral};font-weight:600">›</span> <strong>Allow once</strong></div>`
        + '<div>&#160; Always allow</div>'
        + '<div class="caret">&#160; Deny</div>'
        + '</div></div>',

    og: () => [ogTerminal([
        ogLine('▌ Approval', { color: coral, fontWeight: 600 }),
        ogLine('Run a shell command?'),
        h('div', {
            display: 'flex',
            color: ivory,
            background: card,
            borderRadius: 0.6 * cq,
            padding: `${0.2 * cq}px ${0.8 * cq}px`,
            margin: `${0.4 * cq}px 0`,
        }, 'git push origin main'),
        ogLine('Reason: Publish the release branch.', { color: muted }),
        ogLine('› Allow once', { marginTop: 0.8 * cq, fontWeight: 600 }),
        ogLine('  Always allow'),
        ogLine('  Deny'),
    ], 10)],
};
