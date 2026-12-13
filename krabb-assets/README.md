# Krabb Assets

Brand assets for Krabb and Krabblab. `brand/svg/` holds the sources and `brand/png/` the
raster exports. `mascot/` holds Pinch, the Krabb mascot, in each of its twelve moods. See
[DESIGN.md](../DESIGN.md) for when to use each file and for the brand and mascot rules.

## README Demos

`readme/` holds the animated demos the README shows. Add them unchanged: optimizers such as
SVGO can break their animations and embedded fonts.

| Demo | File |
| --- | --- |
| Talking with Krabb on Telegram | `readme/krabb-telegram.svg` |
| Installing Krabb and its help | `readme/krabb-install.svg` |
| The six steps of `krabb init` | `readme/krabb-init.svg` |

## Mascot

The site's Pinch component draws these files; regenerate them with `pnpm mascot` in
`krabb-site/` after changing it, never by hand. [DESIGN.md](../DESIGN.md#mascot) says when
each mood fits; Resting, the official still, is `pinch.svg`.

| Mood | File |
| --- | --- |
| Resting | `mascot/pinch.svg` |
| Hello | `mascot/pinch-hello.svg` |
| Happy | `mascot/pinch-happy.svg` |
| Celebrating | `mascot/pinch-celebrating.svg` |
| Thinking | `mascot/pinch-thinking.svg` |
| Working | `mascot/pinch-working.svg` |
| Reading | `mascot/pinch-reading.svg` |
| Searching | `mascot/pinch-searching.svg` |
| Asking | `mascot/pinch-asking.svg` |
| Guarding | `mascot/pinch-guarding.svg` |
| Lost | `mascot/pinch-lost.svg` |
| Idle | `mascot/pinch-idle.svg` |

## License

Whatever license a copy of these files came with, every file here is a brand asset and a
trademark: use them only as the [trademark policy](../TRADEMARK.md) allows.
