# Krabb Site

The Krabb website: the home page, the blog, and versioned docs, built with Astro as a static
site. Guides are read from `krabb-docs/` at every release tag and at `main`, and posts from
`krabb-blog/`, so nothing is copied here. Node and its packages live only in this folder;
Rust contributors never need them.

## Table Of Contents

- [Develop](#develop)
- [Build And Check](#build-and-check)
- [How It Fits Together](#how-it-fits-together)
- [Extension Points](#extension-points)
- [Budgets](#budgets)
- [Deploy](#deploy)

## Develop

You need the Node version in `.nvmrc` and Corepack, which ships with Node.

```sh
cd krabb-site
corepack enable
pnpm install
pnpm dev
```

`pnpm dev` extracts the tagged docs once, then serves the site with hot reload. Editing a
guide in `krabb-docs/` refreshes its `main` page. Drafts show in development.

## Build And Check

| Command | What it does |
| --- | --- |
| `pnpm build` | Extracts docs versions, builds `dist/`, indexes search, writes `CNAME`, and precompresses files. |
| `pnpm check` | Type-checks every `.ts` and `.astro` file with `astro check` and `tsc`. |
| `pnpm budgets` | Checks `dist/` against `budgets.json`. |
| `pnpm links` | Fails on any internal link or `#anchor` in `dist/` that points at nothing. |
| `pnpm validate` | Validates the HTML in `dist/`. |
| `pnpm test` | Runs the Playwright and axe tests against `dist/`, Chromium only. |
| `pnpm lighthouse` | Runs Lighthouse CI on the audited pages and asserts 100 in every category. |
| `pnpm mascot` | Writes every Pinch pose as a static SVG to `krabb-assets/mascot/`. |
| `pnpm preview` | Serves `dist/` on port 4321. |

Set `KRABB_DRAFTS=1` to build drafts, as pull request previews do. Set
`ASTRO_TELEMETRY_DISABLED=1` to keep Astro from collecting usage data. To test with a
Chromium you already have, set `CHROME_PATH` to its binary.

## How It Fits Together

- `site.config.ts` holds the name, URL, navigation, footer, authors, tags, and flags.
- `docs.nav.ts` groups the guides; their labels come from each guide's title.
- `scripts/docs-versions.ts` extracts `krabb-docs/` at each release tag into `.cache/docs/`
  and writes `versions.json`, which everything else reads.
- `src/lib/` holds the docs loader, the remark and rehype plugins, and the Open Graph
  renderer. `src/scripts/` holds one small module per behaviour, such as the theme switch,
  copy buttons, or search.
- The latest stable guides live at `/docs/<slug>/`, older releases at
  `/docs/<version>/<slug>/`, and `main` at `/docs/main/<slug>/`, which is not indexed. Every
  guide is also served as its original Markdown at its `.md` URL.
- Pinch is one SVG drawn from `src/components/pinch/poses.ts`; covers are drawn from
  `src/components/cover/variants/`. Both render live on pages and as static 1200 × 630
  social images, cached by input in `.cache/og/`.

## Extension Points

| To add | Change |
| --- | --- |
| A page | One `.astro` file in `src/pages/` using the `Page` layout. Add a link to `header` or `footer` in `site.config.ts` if it belongs there. |
| A blog post | One folder in `krabb-blog/`; see its [README](../krabb-blog/README.md). |
| A docs guide | One `.md` in `krabb-docs/` plus its slug in `docs.nav.ts`. The build fails and names the file if `main` has a guide the nav does not list. |
| A docs version | Push a `v*` tag; nothing else. `site.config.ts` decides whether pre-releases count and whether only the newest patch of each minor stays. |
| A cover variant | One file in `src/components/cover/variants/` plus one line in `src/components/cover/variants.ts`. Each variant exports its live art and its static social image art. |
| A mascot pose | One entry in `src/components/pinch/poses.ts`: eyes, mouth, claws, props, and motion. |
| A content type | A collection in `src/content.config.ts` and one page. `CHANGELOG.md` and `ROADMAP.md` already load as pages behind `features` in `site.config.ts`, set to off. |
| A language | Astro i18n routing is off. User-facing strings live in components and content, never in scripts, so turning it on needs no rewrite. |
| Another host | Change only the Deploy job in `.github/workflows/site.yml`; `dist/` is plain static files. |

## Budgets

`budgets.json` holds every limit in one place: compressed JavaScript per page (8 KB on the
home page, 6 KB elsewhere before search opens), CSS per page, home page HTML, the fonts
preloaded before first paint, the 3D model and renderer, and the Lighthouse thresholds.
`pnpm budgets` checks the build against it, and `lighthouserc.json` asserts the Lighthouse
numbers. Tighten a limit there and CI enforces it.

## Deploy

`.github/workflows/site.yml` builds, tests, and audits the site on every change to the site,
the blog, the docs, the brand files, or `llms.txt`, and on every tag. It deploys to GitHub
Pages from `main`, tags, and manual runs. Before the first deploy:

1. Set `url` in `site.config.ts` to the real domain. Until then the build uses a reserved
   `.invalid` host, writes no `CNAME`, and the Deploy job stops.
2. Turn on GitHub Pages in the repository settings, with GitHub Actions as the source.
