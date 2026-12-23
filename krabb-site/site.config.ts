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
    /** The Krabblab organization on GitHub, where the open collective works in the open. */
    org: string;
    branch: string;
    /** The branch the coming minor release grows on; its docs show as Next. */
    next: string;
    header: HeaderLink[];
    footer: { title: string; links: Link[] }[];
    compactFooter: Link[];
    authors: Record<string, Author>;
    tags: string[];
    /** Release codenames by minor version, as the roadmap names them. */
    codenames: Record<string, string>;
    blog: { pageSize: number };
    features: { changelog: boolean; roadmap: boolean };
}

const repo = 'https://github.com/krabblab/krabb';

export const site = {
    name: 'Krabb',
    title: 'Krabb: Own Your Agents',
    description:
        'Krabb is a light agent runtime and OS written in Rust. Runs everywhere: from a single-board '
        + 'computer to a big server. Your models, your channels, your keys.',
    url: 'https://krabb.sh',
    locale: 'en_US',
    repo,
    org: 'https://github.com/krabblab',
    branch: 'main',
    next: 'next',

    header: [
        { label: 'Docs', href: '/docs/' },
        { label: 'Blog', href: '/blog/' },
        { label: 'Plugins', href: '/#capabilities', wide: true },
        { label: 'Roadmap', href: '/roadmap/', wide: true },
    ],

    footer: [
        {
            title: 'Product',
            links: [
                { label: 'Docs', href: '/docs/' },
                { label: 'Blog', href: '/blog/' },
                { label: 'Releases', href: `${repo}/releases` },
                { label: 'Roadmap', href: '/roadmap/' },
                { label: 'Compatibility', href: '/compatibility/' },
            ],
        },
        {
            title: 'Project',
            links: [
                { label: 'GitHub', href: repo },
                { label: 'Handbook', href: `${repo}/tree/main/krabb-handbook` },
                { label: 'Changelog', href: '/changelog/' },
                { label: 'Sponsor', href: 'https://github.com/sponsors/airscripts' },
                { label: 'Goals', href: `${repo}/blob/main/GOALS.md` },
            ],
        },
        {
            title: 'Legal',
            links: [
                { label: 'Privacy', href: '/privacy/' },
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
        airscripts: { name: 'Francesco Sardone aka Airscript', role: 'Creator and Maintainer', github: 'airscripts' },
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
    features: { changelog: true, roadmap: true },
} satisfies SiteConfig;

const placeholder = site.url.includes('[');

/**
 * The origin every absolute URL is built from. Until the owner sets the domain, builds use
 * a reserved `.invalid` host, so nothing points at a real site by accident.
 */
export const origin = placeholder ? 'https://domain.invalid' : site.url.replace(/\/$/, '');

export const domainSet = !placeholder;

/** The codename of a release, such as Soft Shell for v0.1. */
export function codename(version: string): string | undefined {
    const minor = /^v\d+\.\d+/.exec(version)?.[0];

    return minor ? (site.codenames as Record<string, string>)[minor] : undefined;
}
