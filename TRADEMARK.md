# Trademark Policy

Krabb's code is open source under the [Apache License 2.0](LICENSE). Its names and brand assets
are not: the license covers the code, and this policy covers the brand. It keeps the
project open while making sure that anything called Krabb really is Krabb.

## Table Of Contents

- [The Marks](#the-marks)
- [Why A Policy](#why-a-policy)
- [Uses That Need No Permission](#uses-that-need-no-permission)
- [Uses That Need Permission](#uses-that-need-permission)
- [Forks And Modified Versions](#forks-and-modified-versions)
- [Official Sources](#official-sources)
- [Asking For Permission](#asking-for-permission)

## The Marks

This policy covers these, together called the marks:

- **The names** Krabb and Krabblab, and the names of the products and services Krabblab
  creates now or later.
- **The brand assets:** everything that identifies Krabb or Krabblab, now or later. This
  includes, but is not limited to, every file in [`krabb-assets`](krabb-assets), such as
  the hooked-K mark, the `krabb` and `krabblab` wordmarks, logos, app icons, avatars, and
  social images, their look as [DESIGN.md](DESIGN.md) describes it, and any copy of them in
  another size, color, or format.

The marks belong to Francesco Sardone, known as Airscript. Apache-2.0 grants no rights to
them (section 6), so permission to copy and change the code is not permission to use the
names or brand assets.

## Why A Policy

People who download something called Krabb should get Krabb: the code its maintainers
released, with its security fixes, its safety rules, and its support. A different product
under the same name, or one that looks like it comes from the project, would put their
data and trust at risk. This policy prevents that without limiting what anyone may do
with the code.

## Uses That Need No Permission

- Referring to Krabb truthfully, in articles, talks, videos, books, and courses.
- Saying that a product works with, integrates with, or is built on Krabb, as long as it
  is accurate and does not suggest that Krabblab made or endorses it.
- Naming a plugin, script, or tool "`<name>` for Krabb", or a package `krabb-<name>` or
  `<name>-krabb`, as long as its description says that Krabblab did not make it.
- Redistributing official releases under their own name, with Krabb's license and notices
  kept as the [license guide](krabb-docs/license.md#what-apache-20-asks-of-a-copy) explains,
  including in an operating system's packages with only the changes needed to build,
  install, or fit that system, such as paths, dependencies, or security fixes, that do not
  change what Krabb does.
- Using the brand assets, unchanged and following [DESIGN.md](DESIGN.md), to link to the official
  project, to show that a product works with Krabb, or in screenshots, articles, and talks
  about Krabb.

## Uses That Need Permission

- Naming a product, service, company, domain, package, app, or account Krabb or Krabblab,
  or something confusingly similar, such as other spellings, translations, or the name
  with a word added, other than the plugin and package names allowed above.
- Offering a hosted Krabb service under any of the marks.
- Selling merchandise with the marks. Making a few items for yourself or a community
  event, not for sale, needs no permission.
- Changing a brand asset, combining it with another mark, or using it as part of another
  logo, icon, or design.
- Anything that suggests that Krabblab made, endorses, or supports something it did not.

## Forks And Modified Versions

Forking is welcome: that is what the license is for. A fork, a modified version, or a
redistribution with changes must:

- Use a name of its own that is not confusingly similar to Krabb, in its project,
  binaries, packages, domains, and user-visible text, and remove the brand assets.
- Keep Krabb's license text and the notices in its `NOTICE` file, as Apache-2.0 requires
  and the [license guide](krabb-docs/license.md#what-apache-20-asks-of-a-copy) explains,
  so that its origin stays visible. It may say truthfully that it is based on Krabb.
- Not present itself as the official project, a new version of it, or its successor.

Renaming every occurrence of Krabb is not needed for changes kept private, for builds you
make only for yourself, or for a fork on a code host used to develop or contribute changes,
which may keep the name until it publishes releases or binaries of its own.

## Official Sources

Official Krabb comes only from:

- The repository at [github.com/krabblab/krabb](https://github.com/krabblab/krabb) and its
  GitHub Releases.
- The installers `install.sh` and `install.ps1` from that repository, and the plugin index
  they read.
- The container image `ghcr.io/krabblab/krabb`, its copy `krabblab/krabb` on Docker Hub,
  and the Helm chart published beside the image.
- The package manager files in that repository: its Homebrew tap and Scoop bucket, the
  winget package `Krabblab.Krabb`, the AUR packages `krabb` and `krabb-bin`, and its Nix
  flake.
- The crates on crates.io that Krabblab owns: `krabb`, and the crates it builds from, each
  named after its folder in the repository with the suffix `-zmmzf54v`, such as
  `krabb-runtime-zmmzf54v`.

A package elsewhere, such as an operating system's, may carry Krabb as described above,
but it does not come from the project. Anything changed beyond that is not Krabb and must
not use its name. Report confusing or misleading uses to the address below.

## Asking For Permission

Write to [francesco@airscript.it](mailto:francesco@airscript.it) with what you want to
name or show, and where. Permission is given in writing, case by case, and can be
withdrawn. This policy may change; the version on the repository's `main` branch applies.
