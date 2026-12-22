# Reproducible Builds

A plan for letting anyone rebuild a release from its source and compare the bytes. Nothing
here is enforced yet: until it is, [provenance](release.md#provenance) shows which workflow
and commit built a file, which is a claim by GitHub rather than something you can check
yourself.

## Table Of Contents

- [What Already Holds](#what-already-holds)
- [What Differs Between Two Builds](#what-differs-between-two-builds)
- [Steps](#steps)
- [Checking A Release](#checking-a-release)
- [Limits](#limits)

## What Already Holds

| Input | How It Is Fixed |
| --- | --- |
| Source | The release's tag names one commit. |
| Rust dependencies | `Cargo.lock` pins every crate with its checksum, and releases build with `--locked`. |
| The Linux linker and C compiler | `cargo-zigbuild` and `ziglang` are pinned by hash in `package.yml`. |
| The glibc version | Linux builds link against 2.28, whatever the runner has. |
| The commit a build reports | `package.sh` sets `KRABB_COMMIT` from the same commit. Windows builds do not set it. |

No crate in the workspace has a build script of its own.

## What Differs Between Two Builds

| Source | Affects | Fix |
| --- | --- | --- |
| The build and Cargo home folders, which panic messages carry as absolute paths | Every binary | Remap both with `--remap-path-prefix`. |
| The Rust patch version: `1.100` takes the newest patch | Every binary | Name the full version, and record it with the release. |
| The plugins built in the same `cargo build`, since Cargo shares features between them | Every binary | Build Krabb on its own, before the plugins. |
| File times, owners, and order in `tar` archives, and the time in the gzip header | Linux and macOS archives | Set `--sort`, `--mtime`, `--owner`, and `--group` from the commit, and compress with `gzip -n`. |
| File times in `Compress-Archive` output | Windows archives | Write the archive with a script that sets each entry's time. |
| The time and debug ID that the Microsoft linker writes into each program | Windows binaries | Link with `/Brepro`. |
| The Xcode and Visual Studio versions on GitHub's runners | macOS and Windows binaries, and C code in crates | Record the runner image and compiler versions with each release. They cannot be pinned the way the Linux ones are. |
| C code in crates, which can record its own paths and times | Every binary with such a crate | Pass `-ffile-prefix-map` to the C compiler and set `SOURCE_DATE_EPOCH`. |

The first row is confirmed: a local debug build of `krabb-daemon` holds over a thousand paths
below the builder's home folder. The others come from reading the build scripts and each tool's
documentation, so step 1 measures them.

## Steps

1. **Measure.** Build one commit twice in CI on each target, in different folders, and
   compare the results with [diffoscope](https://diffoscope.org). Correct the table above with
   what it finds.
2. **Fix the archives.** Build them the same way on every platform with one script that sets
   times, owners, and order. This is safe on its own, and leaves only the binaries to compare.
3. **Fix the Linux binaries.** Name the full Rust version, remap paths, and build Krabb on its
   own. Linux comes first
   because its linker and C compiler are already pinned.
4. **Keep it that way.** Add a weekly job that builds the newest release twice and fails when
   the bytes differ. It stays out of pull requests, since it doubles the build.
5. **Publish the recipe.** Attach a file to each release with the Rust version, the compiler
   versions, and the exact command.
6. **Extend it to Windows, then macOS,** as far as their toolchains allow.

Each step is one pull request. Steps 2 and 3 change released files, so a Release
[dry run](release.md#dry-runs) must pass first.

## Checking A Release

Once step 5 is done, on a Linux machine of the same architecture:

1. Check out the release's tag.
2. Install the Rust, Zig, and `cargo-zigbuild` versions its recipe names.
3. Run `krabb-scripts/package.sh <target>` with `KRABB_GLIBC` set as in the recipe.
4. Compare the archive's SHA-256 with the line in the release's `SHA256SUMS`.
5. When they differ, run `diffoscope` on both archives and open an issue with its output.

## Limits

- A matching build shows that the binary comes from the source. It says nothing about whether
  the source or a dependency is safe.
- Plugins build from the same scripts, so they follow once Krabb itself is reproducible.
- Signed or notarized files, if Krabb ever has them, differ by their signature and need it
  removed before comparing.
