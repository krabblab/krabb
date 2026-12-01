//! The sandbox helper on its own, for tests that cannot make their harness start it.

fn main() {
    #[cfg(windows)]
    krabb_process::confined();
}
