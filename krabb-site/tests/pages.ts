/** One page of each type, as the acceptance criteria list them. */
export const pageTypes = {
    home: '/',
    blog: '/blog/',
    post: '/blog/welcome-krabb/',
    docsHome: '/docs/',
    docs: '/docs/workflows/',
    docsNext: '/docs/next/workflows/',
    notFound: '/missing-page/',
    mascot: '/mascot/',
    covers: '/covers/',
    compatibility: '/compatibility/',
    cloud: '/cloud/',
} as const;

export const widths = [320, 390, 768, 1024, 1440] as const;
export const themes = ['light', 'dark'] as const;
