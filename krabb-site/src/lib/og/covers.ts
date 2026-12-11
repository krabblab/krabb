import { domainSet, origin, site } from '../../../site.config.ts';
import { sceneNames, scenes, type SceneName } from '../../components/cover/scenes.ts';
import { posts } from '../blog.ts';
import { documents } from '../document-loader.ts';
import { groupOf, guides } from '../docs.ts';
import { version as versionOf } from '../versions.ts';

import type { OgCard } from './render.ts';
import type { SceneText } from './scene.ts';

export interface OgImage {
    /** Path below /og/, without the .png extension. */
    path: string;
    card: OgCard;
}

/** Where a page lives, as a card shows it: the site address once the domain is set. */
function address(page: string): string {
    return domainSet ? `${origin.replace(/^https?:\/\//, '')}${page}` : site.repo.replace(/^https:\/\//, '');
}

/** The coral brand card, as on the GitHub preview, filled in with one page. */
function brand(path: string, kicker: string, title: string, summary: string, page: string): OgImage {
    return { path, card: { kind: 'brand', text: { kicker, title, summary, foot: address(page) } } };
}

/** The GitHub preview's own line, so the site and the repository share one card. */
const tagline = 'Self-hostable, open-source agent OS and runtime.';

/** A blog cover scene with its chip and short title. */
interface CoverExtra {
    kicker?: string | undefined;
    foot?: string | undefined;
    pinch?: SceneText['pinch'];
    outfit?: SceneText['outfit'];
}

function cover(path: string, scene: SceneName, title: string, extra: CoverExtra = {}): OgImage {
    const text: SceneText = { kicker: extra.kicker ?? scenes[scene].kicker, title, foot: extra.foot ?? 'Krabb Blog', pinch: extra.pinch, outfit: extra.outfit };

    return { path, card: { kind: 'scene', scene, text } };
}

/** Every Open Graph image the site links to, one per shareable page. */
export async function ogImages(): Promise<OgImage[]> {
    const images: OgImage[] = [];

    images.push({ path: 'home', card: { kind: 'brand', text: { tagline, foot: address('/').replace(/\/$/, '') } } });
    images.push(cover('blog', 'engineering', 'Notes From the Lab', { kicker: 'BLOG' }));
    images.push(cover('404', 'community', 'Page Not Found', { kicker: 'NOT FOUND', foot: 'Krabb', pinch: 'lost', outfit: 'none' }));
    images.push(cover('mascot', 'community', 'Meet Pinch', { kicker: 'HELLO', foot: 'Krabb' }));
    images.push(cover('covers', 'release', 'Blog Covers', { kicker: 'STYLE GUIDE' }));

    const all = await posts();

    for (const post of all) {
        const { data } = post;

        images.push(cover(`blog/${post.slug}`, data.cover.variant, data.cover.title ?? data.title, {
            kicker: data.cover.kicker,
            pinch: data.cover.pinch,
            outfit: data.cover.outfit,
        }));
    }

    for (const tag of new Set(all.flatMap((post) => post.data.tags ?? []))) {
        const label = tag.charAt(0).toUpperCase() + tag.slice(1);

        const scene = sceneNames.find((known) => known === tag) ?? 'community';

        images.push(cover(`blog/tags/${tag}`, scene, `${label} Posts`, { kicker: 'BLOG' }));
    }

    for (const guide of await guides()) {
        const version = versionOf(guide.data.version);
        const group = await groupOf(version, guide.data.slug);
        const home = guide.data.slug === 'index';
        const title = home ? 'Documentation' : guide.data.title;

        // Next cards say so, since a shared link to unreleased docs should not pass for stable.
        const kicker = ['DOCS', version.latest ? undefined : version.label, group ?? (version.latest ? version.label : undefined)]
            .filter(Boolean)
            .join(' · ')
            .toUpperCase();
        const path = `docs/${version.latest ? '' : `${version.id}/`}${guide.data.slug}`;
        const page = `/${path.replace(/\/?index$/, '')}/`;

        images.push(brand(path, kicker, title, guide.data.description, page));
    }

    // The same list the pages come from, so every root document page has its card.
    for (const document of documents.filter((entry) => entry.enabled)) {
        images.push(brand(document.id, 'KRABB', document.title, document.description, `/${document.id}/`));
    }

    return images;
}
