import { createHash } from 'node:crypto';
import { existsSync, mkdirSync, readdirSync, readFileSync, writeFileSync } from 'node:fs';
import { createRequire } from 'node:module';
import { join, resolve } from 'node:path';

import { Resvg } from '@resvg/resvg-js';
import satori from 'satori';

import { brandTree, type BrandText } from './brand.ts';
import { sceneTree, type SceneText } from './scene.ts';

import type { SceneName } from '../../components/cover/scenes.ts';

const width = 1200;
const height = 630;
const cache = resolve(process.cwd(), '.cache', 'og');
const require = createRequire(import.meta.url);

// Satori reads WOFF but not WOFF2, so the renders use the same Fontsource families as WOFF.
const fontFiles = [
    { name: 'Space Grotesk', weight: 500, file: '@fontsource/space-grotesk/files/space-grotesk-latin-500-normal.woff' },
    { name: 'Space Grotesk', weight: 700, file: '@fontsource/space-grotesk/files/space-grotesk-latin-700-normal.woff' },
    { name: 'Inter', weight: 400, file: '@fontsource/inter/files/inter-latin-400-normal.woff' },
    { name: 'JetBrains Mono', weight: 400, file: '@fontsource/jetbrains-mono/files/jetbrains-mono-latin-400-normal.woff' },
    { name: 'JetBrains Mono', weight: 600, file: '@fontsource/jetbrains-mono/files/jetbrains-mono-latin-600-normal.woff' },
] as const;

let fonts: { name: string; weight: 400 | 500 | 600 | 700; data: Buffer; style: 'normal' }[] | undefined;

function loadFonts() {
    fonts ??= fontFiles.map((font) => ({
        name: font.name,
        weight: font.weight,
        style: 'normal' as const,
        data: readFileSync(require.resolve(font.file)),
    }));

    return fonts;
}

/** A digest of the drawing code, so a changed variant or pose renders again. */
function sourceDigest(): string {
    const hash = createHash('sha256');
    const folders = ['src/components/cover', 'src/components/pinch', 'src/lib/og'];

    for (const folder of folders) {
        const dir = resolve(process.cwd(), folder);

        for (const name of readdirSync(dir).filter((entry) => entry.endsWith('.ts')).sort()) {
            hash.update(readFileSync(join(dir, name)));
        }
    }

    // The lockfile pins the fonts, Satori and resvg, so an upgrade renders again.
    hash.update(readFileSync(resolve(process.cwd(), 'pnpm-lock.yaml')));

    return hash.digest('hex');
}

let digest: string | undefined;

/** A share image: the coral brand card, or a blog cover scene. */
export type OgCard =
    | { kind: 'brand'; text: BrandText }
    | { kind: 'scene'; scene: SceneName; text: SceneText };

/** Renders a share image to PNG once per distinct input; unchanged ones come from the cache. */
export async function renderCard(card: OgCard): Promise<Buffer> {
    const key = createHash('sha256')
        .update(JSON.stringify(card))
        .update(digest ??= sourceDigest())
        .digest('hex')
        .slice(0, 24);

    const file = join(cache, `${key}.png`);

    if (existsSync(file)) {
        return readFileSync(file);
    }

    const layout = card.kind === 'brand' ? brandTree(card.text) : sceneTree(card.scene, card.text);
    const svg = await satori(layout as unknown as Parameters<typeof satori>[0], {
        width,
        height,
        fonts: loadFonts(),
    });

    const png = new Resvg(svg, { fitTo: { mode: 'width', value: width } }).render().asPng();

    mkdirSync(cache, { recursive: true });
    writeFileSync(file, png);

    return png;
}
