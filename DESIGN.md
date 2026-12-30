# Design

How Krabb and Krabblab look. Follow these rules for any design work in this repository,
whether by a person or an agent. This file will grow into the design system; today it
covers the brand.

## Logo

- The mark is a hooked K: a straight stem with arms whose tips bend inward like a claw.
- One mark serves both names, and the wordmark says which: `krabblab` is the organization,
  `krabb` is the product.
- The wordmark is Space Grotesk Bold, lowercase, with letter-spacing `-0.03em`. The SVGs
  hold it as outlines, so no font is needed to render them.
- Keep clear space around the logo at least equal to the stem width (about a fifth of the
  mark's height). The mark needs room to read as a K.

## Colors

| Name | Hex | Use |
| --- | --- | --- |
| Coral | `#FF6F2C` (255, 111, 44) | Brand color: the logo on any background, accents and text on dark, large fills in either mode. |
| Coral Deep | `#B8480B` | Only small text, links, icons, and thin lines on light backgrounds. Never on dark. On Pinch, only for its K scar. |
| Slate | `#1E2327` | Ink and dark backgrounds, instead of pure black. |
| Ivory | `#F4F1EC` | Light backgrounds and text on dark. |
| Pinch Peach | `#FFD2B5` | Reserved for Pinch, the mascot: its belly and the props it holds. Never in the UI. |

- Coral Deep exists because Coral is too light for small text on light backgrounds.
- Slate replaces black because pure black is harsher and off-brand next to Coral.

## Contrast

Text must reach 4.5:1 against its background.

| Pair | Ratio | Verdict |
| --- | --- | --- |
| Coral on Slate | 5.7:1 | Text allowed. |
| Ivory on Slate | 14.1:1 | Text allowed. |
| Coral Deep on white | 5.3:1 | Text allowed. |
| Coral Deep on Ivory | 4.7:1 | Text allowed. |
| Coral on white | 2.8:1 | Logo and large fills only. |
| Coral on Ivory | 2.5:1 | Logo and large fills only. |
| Coral Deep on Slate | 3.0:1 | Never; use Coral on dark. |

## Assets

Brand files live in `krabb-assets/brand/`. SVGs in `svg/` are the sources; PNGs in `png/`
are exports for places that need raster images. Each PNG has the SVG's name plus its size.
The README demos live in `krabb-assets/readme/`: animated SVGs added as they are, never
optimized, since optimizers can break their animations and embedded fonts.

| Asset | Files | Use |
| --- | --- | --- |
| Krabb logo, dark | `krabb-logo-on-dark.svg`, `krabb-logo-on-dark-512.png` | Product logo on Slate or other dark backgrounds. |
| Krabb logo, light | `krabb-logo-on-light.svg`, `krabb-logo-on-light-512.png` | Product logo on Ivory, white, or other light backgrounds. |
| Krabblab logo, dark | `krabblab-logo-on-dark.svg`, `krabblab-logo-on-dark-512.png` | Organization logo on dark backgrounds. |
| Krabblab logo, light | `krabblab-logo-on-light.svg`, `krabblab-logo-on-light-512.png` | Organization logo on light backgrounds. |
| Mark, coral | `krabb-mark-coral.svg`, `krabb-mark-coral-512.png` | The default mark alone, on any background. |
| Mark, slate | `krabb-mark-slate.svg`, `krabb-mark-slate-512.png` | Single-color mark on light or Coral backgrounds. |
| Mark, white | `krabb-mark-white.svg`, `krabb-mark-white-512.png` | Single-color mark on dark backgrounds or photos. |
| App icon | `krabb-app-icon.svg`, `krabb-app-icon-512.png` | Slate mark on a rounded Coral square, for application icons. |
| GitHub avatar | `krabblab-avatar-coral.svg`, `krabblab-avatar-coral-512.png` | Organization avatar. |
| GitHub avatar, slate | `krabblab-avatar-dark.svg`, `krabblab-avatar-dark-512.png` | Alternative avatar where Coral clashes. |
| Social preview, coral | `krabb-social-preview-coral.svg`, `krabb-social-preview-coral-1280x640.png` | Repository social preview and the README cover. |
| Social preview, dark | `krabb-social-preview-dark.svg`, `krabb-social-preview-dark-1280x640.png` | Alternative cover for dark contexts. |
| README demos | `readme/krabb-telegram.svg`, `readme/krabb-install.svg`, `readme/krabb-init.svg` | README demos. |

Logo PNGs are 512 pixels tall and as wide as the wordmark needs. Recompress new PNG
exports losslessly before adding them.

## Mascot

Pinch is Krabb's sidekick: a wide, steady crab, curious, careful, and a little cheeky. Its
one rule is **"Ask first. Snap after."**, which mirrors Krabb's approvals; use it as Pinch's
line wherever a tagline fits. The site's Pinch component is the source, and
`krabb-assets/mascot/` holds a static SVG of every mood.

### Look

- Flat vector: no shading, gloss, gradients, or black outlines. Edges stay Coral.
- A wide, low Coral dome.
- Two big Ivory eyes that peek out over the top of the shell, with no stalks or antennae,
  each with a thin Coral rim so they hold up on white. They follow the pointer.
- A sly smile pushed to one side with a small dimple.
- A K-shaped scar on the cheek to the viewer's left: the logo's K in Coral Deep, slightly
  rotated. It is part of the character: never move, mirror, or remove it.
- A wide Pinch Peach belly that fills the lower shell, flush to the bottom edge and never
  touching the mouth.
- Two front claws resting on the belly, round pincers with a clear notch, so they always
  sit on peach and never merge with the shell. A raised claw lifts off the belly.
- Three short, bent Coral legs on each side.
- Props are held, not floating: the laptop, book, and shield are held in front between the
  claws, and the magnifier sits in the raised right claw. They use the same flat palette:
  Slate grey `#3A4249`, Ivory, and Pinch Peach with a Coral rim.

### Moods

| Mood | Change | Use for |
| --- | --- | --- |
| Resting | Still: sly smile, eyes forward, claws on the belly, no motion. | The official still image: avatars, stickers, social cards, Open Graph, print. |
| Hello | The right claw raised and waving. | Home, docs home, and welcome screens. |
| Happy | Closed smiling eyes, open mouth, claws snapping, sparkles. | Finished setups and success messages. |
| Celebrating | Both claws up, confetti, a hop. | Releases and milestones. |
| Thinking | Eyes up, thought dots. | Loading and long-running tasks. |
| Working | Eyes down, a laptop held in front, claws tapping. | Engineering posts and the terminal demo. |
| Reading | Eyes down, an open book held in front. | Docs covers and guides. |
| Searching | A magnifier in the raised right claw, sweeping. | Search loading and no-results states. |
| Asking | Round mouth, a question bubble. | Approvals: it waits for your answer. |
| Guarding | Firm mouth, a Peach shield with the Coral K held in front. | Security posts and safety pages. |
| Lost | Pupils apart, wavy mouth, question marks, a tilt. | The 404 page. |
| Idle | Eyes closed, a floating z. | Empty states: near-zero CPU, fast asleep. |

### Size

Pinch reads from 32 px up. Never use it smaller.

### Outfits

On blog covers Pinch dresses for the topic, in the same flat palette. Headwear sits behind
the eyes, on the shell, and eyewear sits in front of them.

| Outfit | Look |
| --- | --- |
| Party | An Ivory cone with Coral stripes and a Coral pom. |
| Hard Hat | An Ivory dome with a brim. |
| Shades | Two dark lenses over the eyes. |
| Scholar | A Slate grey mortarboard with a Coral tassel, and round glasses. |
| Explorer | A Slate grey pith helmet with a Coral band. |
| Beanie | A Slate beanie with a Coral pom. |

### Blog Covers

Each blog tag has a scene, 1200 × 630, which is also the post's social preview. A cover
holds a tag chip, a title of four words at most, and the blog's name, so it reads in a feed.

| Scene | Ground | Pinch |
| --- | --- | --- |
| Release | Coral with dots | Celebrating, Party |
| Engineering | Slate blueprint grid | Working, Hard Hat |
| Security | Deep slate with stripes and a Coral glow | Guarding, Shades |
| Guide | Ivory ruled paper | Reading, Scholar |
| Roadmap | Slate with a dotted route | Searching, Explorer |
| Community | Coral Deep with rings | Hello, Beanie |

A post picks its scene and may set a shorter cover title, another mood, or another outfit.
Docs pages share the coral brand card instead, after the GitHub social preview.

### Do

- Put Pinch on covers, empty states, stickers, and release posts.
- Pick the mood that matches the moment.
- Keep it flat: no shading, gloss, or gradients.
- Use Resting wherever Pinch cannot move.

### Don't

- Use Pinch in place of the logo.
- Recolor it or use Pinch Peach anywhere else.
- Move or remove the K scar.
- Outline it in black. Edges stay Coral.
- Put it next to error text. Errors stay plain.

## Terminal

- The TUI accent is `ACCENT_COLOR = Color::Rgb(255, 111, 44)`, the Coral value, in
  `krabb-plugins/clients/tui/src/ui.rs`. It marks headers, borders, prompts, and inline
  code.
- CLI help and guided commands use bold Coral for headers, usage, and prompts, from
  `krabb-runtime/src/style.rs`.
- A terminal gets exact Coral only when `COLORTERM` says that it knows all colors, or on
  Windows. Every other one gets the nearest of the 256 standard colors, number 202
  (`#FF5F00`), because an older terminal may misread the exact one. The TUI does the same
  for each of its colors.
- Coral looks right on dark and light terminals alike, so nothing detects the theme.
  Body text, including code, keeps the terminal's own foreground, which is light on dark
  themes and dark on light ones. Never set text to white, black, or a light gray.
- Animated glows stay in the Coral range: vary green within about 111 to 150 and blue
  within about 44 to 90. They must never drift toward yellow-orange, which reads as a
  warning rather than the brand.
- Use the terminal's own grays for secondary text; they follow the user's theme.

## Writing

How text reads, including how terminal messages are laid out, is in
[COPYWRITING.md](COPYWRITING.md#terminal-text).

## Docs

The site renders guides and handbook pages from their Markdown, so the structure in
[COPYWRITING.md](COPYWRITING.md#docs) is also the visual design:

- Tables, numbered steps, and lists are the default shapes. Prose stays in short paragraphs.
- GitHub alerts render as callouts, colored by kind.
- A `sh` block followed by a `powershell` block renders as platform tabs, opened on the
  reader's OS.
- The Table Of Contents is left out on the site, which shows its own outline beside the
  page.

## Tool Names

These rules cover every tool name a model sees. [Tools](krabb-docs/tools.md) lists them.

- Name each tool `radix_action` in snake case, such as `browser_open` or `task_pause`.
- The radix names the area or plugin, and the action is a verb.
- Give each action its own tool rather than an `action` argument.
- Renaming a tool follows the [deprecation policy](DEPRECATIONS.md).

## Don't

- Don't recolor, stretch, rotate, or outline the mark; it is recognized by its exact shape.
- Don't use pure black; use Slate.
- Don't use Coral for small text on light backgrounds; use Coral Deep.
- Don't put the Slate K on Coral outside the app icon, the avatars, and the coral social
  preview. Elsewhere, Coral is the mark's color, not its background.
- Don't crowd the logo; keep clear space equal to the stem width.
- Don't use Pinch Peach outside Pinch.

## Known Gaps

- The TUI and CLI always use Coral, which is below 4.5:1 for small text on light terminal
  themes, so they set it in bold.
- The social previews use tints outside the palette for their large background K:
  `#F2621F` on Coral and `#262D32` on Slate. Keep these tints to the covers.
