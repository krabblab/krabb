import sitemap from '@astrojs/sitemap';
import { unified } from '@astrojs/markdown-remark';
import { createCssVariablesTheme } from 'shiki';
import { defineConfig } from 'astro/config';

import { origin } from './site.config.ts';
import rehypeBlocks from './src/lib/rehype-blocks.ts';
import remarkGuide from './src/lib/remark-guide.ts';

// Code sits on the always-dark terminal surface; its colours are tokens in tokens.css.
const codeTheme = createCssVariablesTheme({ name: 'krabb', variablePrefix: '--shiki-', fontStyle: true });

export default defineConfig({
    site: origin,
    output: 'static',
    trailingSlash: 'always',
    compressHTML: true,

    build: {
        format: 'directory',
        // Each page's CSS is about 7 KB compressed, so inlining it all removes every
        // render-blocking request, which beats caching shared sheets for first paint.
        inlineStylesheets: 'always',
    },

    markdown: {
        shikiConfig: { theme: codeTheme },
        processor: unified({
            remarkPlugins: [remarkGuide],
            rehypePlugins: [rehypeBlocks],
            smartypants: false,
        }),
    },

    integrations: [
        sitemap({
            // Next is kept out of search: robots.txt disallows it and its pages say noindex.
            filter: (page) => !page.includes('/docs/next/')
                && !page.includes('/docs/edge/')
                && !page.includes('/mascot/')
                && !page.includes('/covers/')
                && !page.endsWith('/cloud/')
                && !/\/docs\/v\d/.test(page),
        }),
    ],

    vite: {
        build: {
            assetsInlineLimit: 0,
        },
    },
});
