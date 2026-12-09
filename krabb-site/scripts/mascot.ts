import { mkdirSync, writeFileSync } from 'node:fs';
import { resolve } from 'node:path';

import { optimize } from 'svgo';

import { drawPinch } from '../src/components/pinch/draw.ts';
import { poseNames } from '../src/components/pinch/poses.ts';

/** Writes every mood as a static, optimized SVG for stickers and social use. */
const target = resolve(import.meta.dirname, '..', '..', 'krabb-assets', 'mascot');

mkdirSync(target, { recursive: true });

// Resting is the official still, so it gets the plain name.
const exports = poseNames.map((pose) => ({
    name: pose === 'resting' ? 'pinch.svg' : `pinch-${pose}.svg`,
    svg: drawPinch(pose),
}));

for (const { name, svg } of exports) {
    // Static files drop the animation classes; each pose keeps its resting transform.
    const plain = svg.replace(/ class="[^"]*"/g, '');
    const { data } = optimize(plain, { multipass: true });

    writeFileSync(resolve(target, name), `${data}\n`);
}

console.log(`mascot: wrote ${exports.length} SVGs to krabb-assets/mascot/.`);
