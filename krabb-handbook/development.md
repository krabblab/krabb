# Development

The checks to run while changing Krabb.
[Local Development](../krabb-docs/workflows.md#local-development) covers building and
linking Krabb and its plugins from source.

## Table Of Contents

- [Formatting](#formatting)
- [Builds And Coverage](#builds-and-coverage)
- [Fuzzing](#fuzzing)
- [Continuous Integration](#continuous-integration)
- [Repository Scripts](#repository-scripts)

## Formatting

`make fmt` checks Rust formatting and the repository's block spacing. Run it before opening
a pull request. To apply both formatters:

```sh
cargo fmt --all
make spacing
make fmt
```

`make spacing` separates control flow, multiline statements, and setup and assertion phases
in Rust and Python, and checks JavaScript block spacing.

- It keeps embedded strings and fixtures intact, and is idempotent.
- Keep the blank lines it inserts when you edit.

## Builds And Coverage

| Topic | Behavior |
| --- | --- |
| Parallel jobs | Make targets, Git hooks, and engineering loops build with two parallel jobs, to bound memory. Raise it on larger machines with `make gate JOBS=4` or `CARGO_BUILD_JOBS`. |
| Debug info | Dev builds keep only line tables, which keeps backtrace files and line numbers while cutting link memory and test binary size. |
| Coverage | `make coverage` tests the runner, then measures each package with fresh workspace coverage data. Dependency builds stay cached. Cleanup, test, and threshold failures fail the gate. |

## Fuzzing

`krabb-fuzz` feeds generated input to the code that reads what others wrote. The weekly Fuzz
workflow runs each target for ten minutes, and pull requests only replay the saved seeds.

| Target | What It Checks |
| --- | --- |
| `frames` | A line from a plugin or a client is refused, or what Krabb sends on matches what it received. |
| `settings` | A `config.toml` is refused with a reason, or reads the same once it is saved. |
| `krabbfile` | A Krabbfile is refused with a reason, or reads again once it is saved. |
| `migration` | A damaged home is migrated once, or refused with its `config.toml` unchanged or put back. |
| `proof` | A proof of origin that somebody made up or changed is refused, never accepted. |

To fuzz one target, install cargo-fuzz and name the target and the seconds:

```sh
cargo install cargo-fuzz --version 0.13.2 --locked
make fuzz FUZZ=settings FUZZ_SECONDS=300
```

`make fuzz` saves an input that finds a defect in `krabb-fuzz/artifacts/<target>/`. The
workflow only names the place that failed and the command that searches again from the same
seed, since its logs are public.

1. Check out the commit it names and run that command to get the input, for longer if your
   machine is slower.
2. If someone could exploit the defect, report it privately, as the
   [security policy](../SECURITY.md) describes, and continue there.
3. Copy the file to `krabb-fuzz/seeds/<target>/` with a name that says what it holds.
   `cargo test -p krabb-runtime-zmmzf54v fuzzing` then fails until the defect is fixed, and
   keeps checking it on every pull request.

## Continuous Integration

- CI also checks the `x86_64-pc-windows-gnu` target from Linux. The job installs MinGW for
  native dependencies before the locked workspace check. Release archives still use the
  supported MSVC targets.
- Pull requests test only what they can affect. `krabb-scripts/changes.py` maps the changed
  files to their workspace packages and every package that depends on them, and the crate
  tests, coverage, and plugin integrations run for those alone.
- Changes to only documentation or assets skip the Rust jobs.
- Shared files such as `Cargo.lock`, workflows, and scripts select every package.
- Pull requests run on Linux alone, because macOS and Windows runners can keep them waiting for
  hours. Pushes to `main` and `next` and manual runs test everything on all six targets, and a
  release waits for that run on `main`.
- Start the Main workflow on the branch of a change that depends on the platform, before it merges.
- Plugin integrations run for the plugins a change touches, and on every system after the merge.

### Testing Workflows Locally

Use `make ci` for new or changed GitHub Actions workflows, and to debug behavior that depends
on action ordering, inputs, runners, or artifacts. It runs `krabb-ci/ci.sh`, which does the
local preflight and then exercises the important Actions flow through `act`.

For ordinary source changes, use `make precommit`, `make test`, and `make build` without the
container workflow.

## Repository Scripts

Repository scripts keep their responsibilities separate, and each one has `--help`.

| Script | Use |
| --- | --- |
| `krabb-scripts/metrics.sh` | Rust, script, and test counts. |
| `krabb-scripts/check.sh ARCHIVE` | Validates a release archive without extracting it. |
| `krabb-scripts/links.py` | Reports every relative Markdown link whose file or heading anchor is missing. `make loops` runs it too. |
| `krabb-scripts/sandbox.sh target/debug/krabb-plugin-tools` | On Linux with Docker or Podman, verifies the networkless, read-only-root tools sandbox against a local image. It uses only an image already on the host, and never pulls one. |
