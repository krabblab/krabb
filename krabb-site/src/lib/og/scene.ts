import { coverMark, sceneArt, scenes, titleSize, type SceneName } from '../../components/cover/scenes.ts';
import { h, svgImage, type OgNode } from './node.ts';

import type { OutfitName } from '../../components/pinch/outfits.ts';
import type { PoseName } from '../../components/pinch/poses.ts';

/** What a cover says: a chip, a short title, and the line by the mark. */
export interface SceneText {
    kicker: string;
    title: string;
    /** The line by the mark: the blog, or Krabb itself on pages outside it. */
    foot: string;
    pinch?: PoseName | undefined;
    outfit?: OutfitName | undefined;
}

/** A blog cover as Satori nodes: the scene's art, with the copy laid over it as on the page. */
export function sceneTree(name: SceneName, text: SceneText): OgNode {
    const scene = scenes[name];

    return h('div', {
        width: 1200,
        height: 630,
        position: 'relative',
        display: 'flex',
        color: scene.ink,
    }, [
        svgImage(sceneArt(name, text.pinch, text.outfit), { position: 'absolute', left: 0, top: 0 }, 1200, 630),
        h('div', {
            position: 'absolute',
            left: 72,
            top: 72,
            bottom: 72,
            width: 540,
            display: 'flex',
            flexDirection: 'column',
            justifyContent: 'space-between',
            alignItems: 'flex-start',
        }, [
            h('div', {
                display: 'flex',
                padding: '10px 20px',
                border: `2.5px solid ${scene.chip}`,
                borderRadius: 999,
                color: scene.chipInk,
                fontFamily: 'JetBrains Mono',
                fontWeight: 600,
                fontSize: 22,
                letterSpacing: '0.14em',
            }, text.kicker),
            h('div', {
                display: 'flex',
                fontFamily: 'Space Grotesk',
                fontWeight: 700,
                fontSize: titleSize(text.title),
                lineHeight: 0.93,
                letterSpacing: '-0.045em',
            }, text.title),
            h('div', {
                display: 'flex',
                alignItems: 'center',
                gap: 14,
                fontFamily: 'Space Grotesk',
                fontWeight: 700,
                fontSize: 28,
            }, [svgImage(coverMark(scene.chip), {}, 30, 33), h('div', { display: 'flex' }, text.foot)]),
        ]),
    ]);
}
