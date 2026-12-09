export interface Link {
    label: string;
    href: string;
}

export interface HeaderLink extends Link {
    /** Hidden under 720 px, so the header stays one row on phones. */
    wide?: boolean;
}

export interface Author {
    name: string;
    role: string;
    github: string;
}

export interface SiteConfig {
    name: string;
    title: string;
    description: string;
    url: string;
    locale: string;
    repo: string;
    branch: string;
    header: HeaderLink[];
    footer: { title: string; links: Link[] }[];
    compactFooter: Link[];
    authors: Record<string, Author>;
    tags: string[];
    /** Release codenames by minor version, as the roadmap names them. */
    codenames: Record<string, string>;
    blog: { pageSize: number };
    docs: { prereleases: boolean; newestPatchOnly: boolean };
    features: { changelog: boolean; roadmap: boolean };
}

const repo = 'https://github.com/krabblab/krabb';

export const site = {
    name: 'Krabb',
    title: 'Krabb: the light agent runtime you own',
    description:
        'Krabb is a light agent runtime and agent OS, written in Rust. Self-host it anywhere, '
        + 'plug in the models and channels you choose, and keep every key at home.',
    url: 'https://[DOMAIN]',
    locale: 'en_US',
    repo,
    branch: 'main',

    header: [
        { label: 'Docs', href: '/docs/' },
        { label: 'Blog', href: '/blog/' },
        { label: 'Plugins', href: '/#capabilities', wide: true },
        { label: 'Roadmap', href: `${repo}/blob/main/ROADMAP.md`, wide: true },
    ],

    footer: [
        {
            title: 'Product',
            links: [
                { label: 'Docs', href: '/docs/' },
                { label: 'Blog', href: '/blog/' },
                { label: 'Releases', href: `${repo}/releases` },
                { label: 'Roadmap', href: `${repo}/blob/main/ROADMAP.md` },
            ],
        },
        {
            title: 'Project',
            links: [
                { label: 'GitHub', href: repo },
                { label: 'Handbook', href: `${repo}/tree/main/krabb-handbook` },
                { label: 'Changelog', href: `${repo}/blob/main/CHANGELOG.md` },
                { label: 'Sponsor', href: 'https://github.com/sponsors/airscripts' },
            ],
        },
        {
            title: 'Legal',
            links: [
                { label: 'License', href: `${repo}/blob/main/LICENSE` },
                { label: 'Trademark', href: `${repo}/blob/main/TRADEMARK.md` },
                { label: 'Security', href: `${repo}/blob/main/SECURITY.md` },
                { label: 'Code of Conduct', href: `${repo}/blob/main/CODE_OF_CONDUCT.md` },
            ],
        },
    ],

    compactFooter: [
        { label: 'Home', href: '/' },
        { label: 'Docs', href: '/docs/' },
        { label: 'Blog', href: '/blog/' },
        { label: 'GitHub', href: repo },
        { label: 'Sponsor', href: 'https://github.com/sponsors/airscripts' },
    ],

    authors: {
        airscripts: { name: 'airscripts', role: 'Creator and maintainer', github: 'airscripts' },
    },

    tags: ['release', 'engineering', 'guide', 'roadmap', 'security', 'community'],

    codenames: {
        'v0.1': 'Soft Shell',
        'v0.2': 'Steady Claw',
        'v0.3': 'Keen Eyestalk',
        'v0.4': 'Tiny Pincer',
        'v0.5': 'Many Legs',
        'v0.6': 'Wide Carapace',
        'v0.7': 'Final Molt',
        'v1.0': 'Hard Shell',
    },

    blog: { pageSize: 12 },
    docs: { prereleases: false, newestPatchOnly: true },
    features: { changelog: false, roadmap: false },
} satisfies SiteConfig;

const placeholder = site.url.includes('[');

/**
 * The origin every absolute URL is built from. Until the owner sets the domain, builds use
 * a reserved `.invalid` host, so nothing points at a real site by accident.
 */
export const origin = placeholder ? 'https://domain.invalid' : site.url.replace(/\/$/, '');

export const domainSet = !placeholder;

/** The codename of a release, such as Soft Shell for v0.1.0. */
export function codename(version: string): string | undefined {
    const minor = /^v\d+\.\d+/.exec(version)?.[0];

    return minor ? (site.codenames as Record<string, string>)[minor] : undefined;
}
