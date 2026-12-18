# Krabb Daemon

This package is empty. The `krabb-daemon` and `krabb-launcher` binaries are built by the
[`krabb`](../krabb) package, so `cargo install krabb` installs them with the CLI.

Krabb 0.1 builds its `main` and `next` channels with `cargo build -p krabb -p krabb-daemon`,
so this package keeps that command working until Krabb 0.3 removes it, as
[DEPRECATIONS.md](../DEPRECATIONS.md) records.
