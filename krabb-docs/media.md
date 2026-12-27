# Media

What Krabb can receive and send on each channel and client. Krabb normalizes every input
the same way, so a row reads the same across columns.

## Table Of Contents

- [Input](#input)
- [What Each Input Needs](#what-each-input-needs)
- [Size Limits](#size-limits)
- [Output](#output)
- [Planned](#planned)

## Input

| Mark | Meaning |
| --- | --- |
| ✅ | Krabb reads it. |
| 📝 | Krabb skips it, and is told what was skipped and why. |
| n/a | The platform does not offer it. |

| Input | Telegram | WhatsApp | Discord | Slack | Signal | LINE | TUI |
| --- | --- | --- | --- | --- | --- | --- | --- |
| Text | ✅ | ✅ | ✅ | ✅ | ✅ | ✅ | ✅ |
| Photo or image | ✅ | ✅ | ✅ | ✅ | ✅ | ✅ | ✅ Ctrl+V, Alt+V, or file |
| Image sent as a file | ✅ | ✅ | ✅ | ✅ | ✅ | ✅ | ✅ file |
| GIF | ✅ first frame | 📝 sent as video | ✅ upload or GIF picker | ✅ upload or GIPHY | 📝 sent as video | ✅ first frame | ✅ file |
| Sticker | ✅ | ✅ | ✅ (Lottie 📝) | n/a | ✅ | 📝 keywords | n/a |
| Voice note | ✅ | ✅ | ✅ | ✅ | ✅ | ✅ | n/a |
| Audio file | ✅ | ✅ | ✅ | ✅ | ✅ | 📝 sent as a file | ✅ file |
| PDF | ✅ | ✅ | ✅ | ✅ | ✅ | ✅ | ✅ file |
| Text or code file | ✅ | ✅ | ✅ | ✅ | ✅ | ✅ | ✅ file |
| Video | 📝 | 📝 | 📝 | 📝 | 📝 | 📝 | 📝 |
| Other files (office, archives) | 📝 | 📝 | 📝 | 📝 | 📝 | 📝 | 📝 |

## What Each Input Needs

| Input | Needs |
| --- | --- |
| Images, GIFs, and stickers | A model that accepts images. Animated images and WebP are sent as a PNG of their first frame, which every provider reads. Telegram MP4 GIFs and animated stickers use Telegram's preview frame. |
| Voice notes and audio files | The [Whisper](../krabb-plugins/whisper/README.md) speech plugin. Without it, Krabb is told transcription is unavailable. |
| PDFs | A text layer. Scanned pages without text are reported. |
| Signal stickers | `signal-cli` 0.13 or newer. |

### TUI Attachments

Attach a file in any of these ways:

- Run `/attach <path>`.
- Paste or drag an absolute file path into the prompt.
- Press Ctrl+V to attach a clipboard image, or Alt+V on Windows, whose terminals keep
  Ctrl+V for text.

Each attachment appears in the message as a placeholder such as `[Image #1]`, numbered
within the session, so the text can refer to it. Backspace removes the placeholder with its
attachment.

> [!NOTE]
> Clipboard images need a local display. Over SSH, use `/attach` instead.

## Size Limits

| Limit | Value |
| --- | --- |
| Each file | Up to 4 MiB, or `limits.attachment_mebibytes`. |
| Text from a PDF or text file | Cut off after 64 KiB. |
| Images sent to the model | 4 MiB per turn, newest first. An image that does not fit is shrunk, unless it has more than about 16 megapixels, and older images that still do not fit are left out. |

[Plugins](../krabb-handbook/plugins.md) explains how files are read and bounded.

## Output

Krabb replies with text on every channel and client.

| Output | Telegram | WhatsApp | Discord | Slack | Signal | LINE | TUI |
| --- | --- | --- | --- | --- | --- | --- | --- |
| Text | ✅ | ✅ | ✅ | ✅ | ✅ | ✅ | ✅ |
| Files and images | v0.3 | v0.3 | v0.3 | v0.3 | v0.3 | v0.3 | v0.3 |
| Voice replies | v0.3 | v0.3 | v0.3 | v0.3 | v0.3 | v0.3 | v0.3 |
| Generated images or video | v0.3 | v0.3 | v0.3 | v0.3 | v0.3 | v0.3 | v0.3 |

## Planned

Video, office documents, file and voice replies, and media generation are planned for the
[v0.3 | Keen Eyestalk](../ROADMAP.md#v03--keen-eyestalk) milestone.
