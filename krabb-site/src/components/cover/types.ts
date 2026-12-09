import type { OgNode } from '../../lib/og/node.ts';
import type { PoseName } from '../pinch/poses.ts';

export interface CoverText {
    kicker: string;
    title: string;
    summary: string;
    foot: string;
    pinch: PoseName | 'none';
}

/**
 * One cover variant. `art` is the live markup the cover stylesheet animates, sized in
 * container units; `og` is the same scene as static Satori nodes at 1200 × 630.
 */
export interface Variant {
    kicker: string;
    pinch: PoseName | 'none';
    /** Where the copy goes: the left column, or a speech bubble over the art. */
    copy?: 'column' | 'bubble';
    art: (text: CoverText) => string;
    og: (text: CoverText) => OgNode[];
}

/** One container unit of a 1200-pixel-wide cover, for the static render. */
export const cq = 12;
