# Krabb Blog

Posts for the Krabb website. Each post is plain Markdown in its own folder, read from `main`
when the site builds, so publishing a post is one commit. The site lives in
[`krabb-site/`](../krabb-site/README.md).

## Table Of Contents

- [Folders](#folders)
- [Frontmatter](#frontmatter)
- [Example](#example)
- [Rules](#rules)

## Folders

Name each folder `<date>-<slug>`. The post is `index.md` inside it, and its images sit
beside it. The URL is `/blog/<slug>/`.

```text
krabb-blog/2026-12-17-welcome-krabb/
  index.md        the post
  diagram.webp    optional images, referenced as ./diagram.webp
```

## Frontmatter

| Field | Type | Rule |
| --- | --- | --- |
| `title` | string | Required, Title Case. |
| `date` | date | Required; must match the folder date. |
| `summary` | string | Required, under 200 characters; used for cards, RSS and the meta description. |
| `author` | string | Required; a key of `authors` in `krabb-site/site.config.ts`. |
| `tags` | string[] | Optional; lowercase, from `tags` in `krabb-site/site.config.ts`. |
| `cover.variant` | enum | Required: the scene, `release`, `engineering`, `guide`, `roadmap`, `security`, or `community`. |
| `cover.title` | string | Optional: a shorter title for the cover, at most 24 characters. Defaults to the post's title. |
| `cover.kicker` | string | Optional: the chip text. Defaults from the scene, for example `RELEASE`. |
| `cover.pinch` | enum | Optional: another Pinch pose. Each scene has a default. |
| `cover.outfit` | enum | Optional: another outfit, `party`, `hardhat`, `shades`, `scholar`, `explorer`, `beanie`, or `none`. |
| `draft` | boolean | Optional; drafts build in pull request previews and `pnpm dev`, never in production. |

The cover doubles as the post's 1200 × 630 social preview image, so keep its title to four
words or so. The `/covers/` page of a local build shows every scene.

## Example

```markdown
---
title: How Approvals Hold in Code
date: 2027-01-10
summary: Why an approval applies to exactly what was shown, and how the host enforces it.
author: airscripts
tags: [security]
cover:
  variant: security
  title: Approvals, Held in Code
---

Krabb never runs an action that needs approval until someone with the right to decide
answers it.

## What the Owner Sees

![The approval prompt in the TUI.](./approval.webp)
```

## Rules

- Follow [COPYWRITING.md](../COPYWRITING.md): plain and exact, Title Case headings, no emoji.
- Keep posts portable: standard frontmatter, images beside the post, and no site components
  inside the Markdown.
- Describe what ships. Plans belong in the [roadmap](../ROADMAP.md).
- The build fails on an invalid field, a folder date that differs from `date`, or an unknown
  author, tag, or cover variant, and names the post.
