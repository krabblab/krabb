import { announcement } from './variants/announcement.ts';
import { community } from './variants/community.ts';
import { engineering } from './variants/engineering.ts';
import { guide } from './variants/guide.ts';
import { mascot } from './variants/mascot.ts';
import { milestone } from './variants/milestone.ts';
import { release } from './variants/release.ts';
import { roadmap } from './variants/roadmap.ts';
import { security } from './variants/security.ts';

import type { Variant } from './types.ts';

/** Every cover variant: a new one is one file in `variants/` and one line here. */
export const variants = {
    release,
    engineering,
    guide,
    roadmap,
    security,
    community,
    mascot,
    announcement,
    milestone,
} satisfies Record<string, Variant>;

export type VariantName = keyof typeof variants;

export const variantNames = Object.keys(variants) as [VariantName, ...VariantName[]];
