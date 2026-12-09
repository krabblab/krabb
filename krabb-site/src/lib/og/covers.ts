import { codename, site } from '../../../site.config.ts';
import { variants, type VariantName } from '../../components/cover/variants.ts';
import { posts } from '../blog.ts';
import { groupOf, guides } from '../docs.ts';
import { releaseLabel, version as versionOf } from '../versions.ts';

import type { CoverText } from '../../components/cover/types.ts';
import type { PoseName } from '../../components/pinch/poses.ts';

export interface OgImage {
    /** Path below /og/, without the .png extension. */
    path: string;
    variant: VariantName;
    text: CoverText;
}

function cover(
    path: string,
    variant: VariantName,
    title: string,
    summary: string,
    kicker?: string,
    pinch?: PoseName | 'none',
): OgImage {
    return {
        path,
        variant,
        text: {
            kicker: kicker ?? variants[variant].kicker,
            title,
            summary,
            foot: 'krabblab/krabb',
            pinch: pinch ?? variants[variant].pinch,
        },
    };
}

/** Every Open Graph image the site links to, one per shareable page. */
export async function ogImages(): Promise<OgImage[]> {
    const release = releaseLabel();
    const name = codename(release) ?? 'Krabb';
    const images: OgImage[] = [];

    images.push(cover('home', 'release', `${name}.`, 'The first public release of a light agent runtime you own.', `RELEASE · ${release}`));
    images.push(cover('blog', 'engineering', 'Notes From the Lab.', 'Releases, design decisions, and what we learn building a light agent runtime in the open.', 'BLOG'));
    images.push(cover('404', 'mascot', 'Page Not Found.', 'The page you asked for is not here.', 'NOT FOUND', 'lost'));
    images.push(cover('mascot', 'mascot', 'Meet Pinch.', 'Krabb\'s curious little sidekick. Ask first, snap after.', 'HELLO'));
    images.push(cover('covers', 'release', 'Covers.', 'One cover system, every variant.', 'STYLE GUIDE'));

    const all = await posts();

    for (const post of all) {
        const { data } = post;

        images.push(cover(`blog/${post.slug}`, data.cover.variant, data.title, data.summary, data.cover.kicker, data.cover.pinch));
    }

    for (const tag of new Set(all.flatMap((post) => post.data.tags ?? []))) {
        const label = tag.charAt(0).toUpperCase() + tag.slice(1);

        images.push(cover(`blog/tags/${tag}`, 'community', `${label} Posts.`, `Krabb blog posts tagged ${tag}.`, 'BLOG'));
    }

    for (const guide of await guides()) {
        const version = versionOf(guide.data.version);
        const group = await groupOf(version, guide.data.slug);
        const home = guide.data.slug === 'index';
        const title = home ? 'Documentation.' : guide.data.title;
        const kicker = `DOCS · ${(group ?? version.label).toUpperCase()}`;
        const path = `docs/${version.latest ? '' : `${version.id}/`}${guide.data.slug}`;

        images.push(cover(path, 'guide', title, guide.data.description, kicker));
    }

    for (const page of ['changelog', 'roadmap'] as const) {
        if (site.features[page]) {
            const title = page === 'changelog' ? 'Changelog.' : 'Roadmap.';

            images.push(cover(page, page === 'roadmap' ? 'roadmap' : 'release', title, `The Krabb ${page}.`));
        }
    }

    return images;
}
