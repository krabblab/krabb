# License

Krabb uses the Apache License 2.0: permissively open source, with an express patent grant,
clear redistribution terms, and explicit protection for contributors.

## Table Of Contents

- [Why Apache-2.0](#why-apache-20)
- [What Apache-2.0 Asks Of A Copy](#what-apache-20-asks-of-a-copy)
- [Names And Brand Assets](#names-and-brand-assets)

## Why Apache-2.0

Krabb is a Rust runtime meant to be embedded, extended with plugins, and shipped by
individuals and organizations alike. Apache-2.0 fits that best.

| License | Why not, or why |
| --- | --- |
| MIT | Permits broad reuse too, but has no express patent license. |
| Copyleft | Requires stronger reciprocity downstream and makes proprietary integrations impractical. |
| Apache-2.0 | Permissive, with a patent grant: the better default for interoperability. |

The repository includes:

- The full [LICENSE](../LICENSE) and a [NOTICE](../NOTICE) file
- SPDX metadata in every Cargo manifest
- No CLA or DCO requirement

Contributions are accepted under the repository license unless a separate written agreement
says otherwise.

## What Apache-2.0 Asks Of A Copy

Anyone may use, change, and redistribute Krabb, in source or as binaries. Apache-2.0
(section 4) asks four things of every copy you give to others, changed or not:

- **The license text.** Include a copy of Apache-2.0, the [LICENSE](../LICENSE) file's
  text as it is. Renaming or moving the file is fine, but changing the text is not.
- **Krabb's notices.** Include the attribution notices in Krabb's [NOTICE](../NOTICE) file,
  readable, in a `NOTICE` file you ship, in your documentation, or where your product shows
  third-party notices. You may add your own notices next to them, but not remove or change
  Krabb's.
- **The source's notices.** In source you redistribute, keep the copyright, patent,
  trademark, and attribution notices already in Krabb's files.
- **Your changes, marked.** Files you changed say so prominently.

> [!NOTE]
> Apache-2.0 is permissive, not copyleft. You do not have to publish your source or your
> changes, and what you build may use any license, open or closed. Krabb's own code in it
> stays under Apache-2.0.

## Names And Brand Assets

Apache-2.0 covers the code and grants no trademark rights. It does not cover:

- The Krabb and Krabblab names, or the names of what Krabblab creates
- The brand assets that identify them, such as every file in `krabb-assets`

The [trademark policy](../TRADEMARK.md) says how they may be used.

| You may | You must |
| --- | --- |
| Fork Krabb and change it. | Give the fork a name of its own. |
| Ship a modified version. | Keep Krabb's license text and notices, so its origin stays visible. |

Official Krabb comes only from the krabblab/krabb repository, its releases, and its
installers.
