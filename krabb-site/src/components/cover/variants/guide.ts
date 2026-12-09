import { coral, muted, ogLine, ogTerminal } from '../art.ts';
import type { Variant } from '../types.ts';

/** The first-run terminal: a guide gets the reader from nothing to a working Krabb. */
export const guide: Variant = {
    kicker: 'GUIDE',
    pinch: 'reading',

    art: () => '<div class="cover-term" aria-hidden="true">'
        + '<div class="bar"><span></span><span></span><span></span></div>'
        + '<div class="body">'
        + `<div class="type t1" style="color:${muted}">$ krabb init</div>`
        + `<div class="type t2" style="color:${coral};font-weight:600">▌ Intelligence (2/6)</div>`
        + '<div class="type t3">Which provider should your Krabb think with?</div>'
        + `<div class="type t4"><span style="color:${coral};font-weight:600">›</span> OpenAI</div>`
        + `<div class="type t5 caret" style="color:${coral};font-weight:600">✓ Installed openai provider.</div>`
        + '</div></div>',

    og: () => [ogTerminal([
        ogLine('$ krabb init', { color: muted }),
        ogLine('▌ Intelligence (2/6)', { color: coral, fontWeight: 600 }),
        ogLine('Which provider should your Krabb think with?'),
        ogLine('› OpenAI'),
        ogLine('✓ Installed openai provider.', { color: coral, fontWeight: 600 }),
    ])],
};
