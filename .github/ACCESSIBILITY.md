# Accessibility

Krabb should be usable by everyone who runs it, including people who use screen
readers, magnification, high contrast, keyboard-only input, or other assistive
technology. This statement describes what works today, what does not yet, and how
to tell us about a barrier.

Krabb has not had a formal accessibility evaluation, so it claims no conformance
with a standard such as WCAG.

## Goals

- Every task works from the keyboard and from plain text, without relying on
  color, animation, or layout alone.
- Output stays readable with `NO_COLOR`, monochrome terminals, narrow windows,
  and redirected output.
- Documentation uses plain language, descriptive links, and text alternatives
  for images.

## Supported Environments

- **Command line:** `krabb` builds for Linux, macOS, and Windows; see
  [Compatibility](../COMPATIBILITY.md) for the platforms verified so far. `--json`
  gives structured output for tools and scripts.
- **Terminal interface:** `krabb tui` is keyboard-driven. `krabb tui --once
  "prompt"` prints one reply as plain text without the full-screen interface.
- **Chat channels:** Telegram, WhatsApp, Discord, Slack, Signal, and LINE let you use
  Krabb from the apps and assistive technology you already have.

## What Works Today

- `NO_COLOR` turns off color in the command line and the terminal interface.
  Set `theme = false` under `[clients.tui]` to use your terminal's own colors.
- `/animation off` in the terminal interface shows replies at once instead of
  typing them out.
- Redirected output has no color, animation, or banner, and `--json` prints one document.
- Everything a click does in the terminal interface also has a typed command or a key, except
  selecting text to copy.
- Messages, file names, and searches work in any script, and the `mention` name that wakes
  Krabb in a group is recognized in any script and either case. Saved timestamps are in UTC,
  whatever the system's language or time zone.
- Most errors name the problem and the next step in text, not only in color.

## Known Limitations

- The full-screen terminal interface has not been tested with screen readers,
  and redrawn regions may be announced poorly. Use `krabb tui --once`, the
  command line, or a chat channel instead.
- Copying from the terminal interface needs a mouse. From the keyboard, print the
  conversation with `krabb session show <id>` and copy it with your terminal.
- In a terminal, help output starts with a decorative text banner. Some lists use box-drawing
  characters, which screen readers may read aloud.
- Krabb can transcribe voice notes, but replies are text only for now.

Planned work is tracked in
[Verify Unicode, Timezones, and Accessibility](https://github.com/krabblab/krabb/issues/147)
and
[Client Accessibility, Localization, and Safe Transfer](https://github.com/krabblab/krabb/issues/201).

## Report a Barrier

[Open an accessibility issue](https://github.com/krabblab/krabb/issues/new?template=accessibility.yml).
Describe what you were trying to do and what got in the way. You do not need to
share any disability, screenshots, or recordings.

The maintainer aims to acknowledge reports within 14 days, on a best-effort basis,
and prioritizes barriers that block core use: installing, setting up, chatting,
and recovering.

## Contributing

When you change the command line, the terminal interface, or documentation, keep
it usable without color or animation, operable from the keyboard, and readable
as plain text. Give images a text alternative. These expectations apply equally
to changes prepared with coding agents.

## Keeping This Current

The maintainer reviews this statement with each release. To suggest a change,
open an issue or a pull request.
