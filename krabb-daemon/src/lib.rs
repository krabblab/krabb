//! The daemon's binaries moved into the `krabb` package, so `cargo install krabb` installs them.
//! Krabb 0.1 builds `main` and `next` with `cargo build -p krabb -p krabb-daemon`, so this empty
//! package keeps that command working until 0.3, and `-p krabb` builds the daemon.

krabb_bridge::bridge!("The empty `krabb-daemon` package for source builds", removed_in: "0.3.0");
