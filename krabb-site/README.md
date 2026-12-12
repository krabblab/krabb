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
- [Styling](#styling)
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
| `pnpm build` | Extracts docs versions, builds `dist/`, indexes search, versions social image addresses, and precompresses files. |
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
  and writes `versions.json`, which everything else reads. The latest minor's guides follow the
  `main` checkout and Next's follow the `next` branch. `DOCS_DIR` and `DOCS_NEXT_DIR` point either
  at another `krabb-docs/` folder, such as a docs pull request's worktree, for a preview.
- `src/lib/` holds the docs loader, the remark and rehype plugins, and the Open Graph
  renderer. `src/scripts/` holds one small module per behaviour, such as the theme switch,
  copy buttons, or search.
- The latest stable guides live at `/docs/<slug>/`, older releases at
  `/docs/<version>/<slug>/`, and `main` at `/docs/main/<slug>/`, which is not indexed. Every
  guide is also served as its original Markdown at its `.md` URL.
- Pinch is one SVG drawn from `src/components/pinch/poses.ts`, dressed by
  `src/components/pinch/outfits.ts`; covers are scenes in `src/components/cover/scenes.ts`.
  Both render live on pages and as static 1200 × 630
  social images, cached by input in `.cache/og/`. `scripts/cards.ts` adds each image's hash to
  its address (`?v=`), since chat apps and social sites keep an image by address and would
  otherwise show an old card.

## Extension Points

| To add | Change |
| --- | --- |
| A page | One `.astro` file in `src/pages/` using the `Page` layout. Add a link to `header` or `footer` in `site.config.ts` if it belongs there. |
| A blog post | One folder in `krabb-blog/`; see its [README](../krabb-blog/README.md). |
| A docs guide | One `.md` in `krabb-docs/` plus its slug in `docs.nav.ts`. The build fails and names the file if `main` has a guide the nav does not list. |
| A docs version | Push a `v*` tag; nothing else. `site.config.ts` decides whether pre-releases count and whether only the newest patch of each minor stays. |
| A cover scene | One entry in `src/components/cover/scenes.ts`: ground, pattern, porthole, and Pinch's default pose and outfit. One SVG serves the page and the social image. |
| An outfit | One entry in `src/components/pinch/outfits.ts`: what sits behind the eyes and what sits in front. |
| A mascot pose | One entry in `src/components/pinch/poses.ts`: eyes, mouth, claws, props, and motion. |
| A content type | A collection in `src/content.config.ts` and one page. `CHANGELOG.md` and `ROADMAP.md` already load as pages behind `features` in `site.config.ts`, set to off. |
| A language | Astro i18n routing is off. User-facing strings live in components and content, never in scripts, so turning it on needs no rewrite. |
| Another host | Change only the Deploy job in `.github/workflows/site.yml`; `dist/` is plain static files. |

## Styling

Styles are plain CSS: global sheets in `src/styles/` and scoped `<style>` blocks in components.

- **Tokens.** `tokens.css` holds the palette and fluid scales: type steps `--step--2` to
  `--step-6`, spacing `--space-3xs` to `--space-section`, radii `--radius-*`, `--tap` (the
  smallest target), `--wrap`, and `--gutter`. Steps grow with the viewport through `clamp()`,
  so sizes need no breakpoints. Reach for a token before a raw value.
- **Units.** Sizes are in `rem`, so they follow the reader's font size. Only hairlines (1 to
  2 px), shadows, and `999px` pill radii stay in `px`; Pinch's `pinch.css` uses SVG units.
  Breakpoints are in `rem` too: `30rem` (480 px), `45rem` (720 px), `48rem` (768 px), `64rem`
  (1024 px), `75rem` (1200 px).
- **Ultra-wide.** From `120rem` (1920 px) the root size grows to 18 px, and to 20 px from
  `160rem` (2560 px), so the whole page scales with it.
- **Layout.** `.wrap` centres a page-wide column. `.grid-4` (four, two, or one across) and
  `.grid-3` (three or one) keep grids in whole rows; set `--grid-gap` for their gap.
- **Names.** Global utilities are short and generic (`.wrap`, `.display`, `.eyebrow`,
  `.mono`, `.sr-only`, `.js-only`, `.hide-sm`). Shared components use a block name with
  hyphenated variants and parts (`.btn`, `.btn-primary`, `.nav-link`, `.tab-list`). Scoped
  classes name the part inside their block (`.hero-title`, `.cover-chip`). Motion utilities
  say what moves: `.enter` with `.enter-1` to `.enter-5` for staggered entrances, `.reveal`
  and `.grow` once a block is reached, `.lift`, `.float`, `.glow`. State lives in attributes
  (`aria-*`, `data-*`), not in classes.

## Budgets

`budgets.json` holds every limit in one place: compressed JavaScript per page (8 KB on the
home page, 6 KB elsewhere before search opens), CSS per page, home page HTML, the fonts
preloaded before first paint, the 3D renderer, and the Lighthouse thresholds.
`pnpm budgets` checks the build against it, and `lighthouserc.json` asserts the Lighthouse
numbers. Tighten a limit there and CI enforces it.

## Deploy

`.github/workflows/site.yml` builds, tests, and audits the site on every change to the site,
the blog, the docs, the brand files, the root documents it shows, or `llms.txt`, and on every
tag. It deploys to the Cloudflare Pages project `krabb` from `main`, tags, and manual runs;
pull requests are checked but get no preview deployment. The job needs two repository
secrets: `CLOUDFLARE_API_TOKEN`, a token that may edit Cloudflare Pages, and
`CLOUDFLARE_ACCOUNT_ID`. The project serves `krabb.sh`, the `url` in `site.config.ts`.
