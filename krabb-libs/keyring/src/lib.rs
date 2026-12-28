//! Krabb's entries in the keyring of the person: the Keychain on macOS, the Credential Manager
//! on Windows, and the Secret Service elsewhere.
//!
//! The `keyring` crate does the same, but holds the Secret Service to an old version of `zbus`.

use std::sync::LazyLock;

pub use keyring_core::{Entry, Error};

/// Entries saved under another service would be lost, so this never changes.
const SERVICE: &str = "it.airscript.krabb";

static STORE: LazyLock<Result<(), Error>> = LazyLock::new(|| {
    #[cfg(target_os = "macos")]
    let store = apple_native_keyring_store::keychain::Store::new()?;

    #[cfg(windows)]
    let store = windows_native_keyring_store::Store::new()?;

    #[cfg(all(unix, not(target_os = "macos")))]
    let store = zbus_secret_service_keyring_store::Store::new()?;

    keyring_core::set_default_store(store);

    Ok(())
});

/// Whether this computer has a keyring that answers. The first call connects to it.
pub fn available() -> bool {
    STORE.is_ok()
}

/// Krabb's entry NAME, which may not exist yet.
pub fn entry(name: &str) -> Result<Entry, Error> {
    if !available() {
        return Err(Error::NoDefaultStore);
    }

    Entry::new(SERVICE, name)
}

/// The text of Krabb's entry NAME, or none when it is missing, blank, or out of reach.
pub fn password(name: &str) -> Option<String> {
    let value = entry(name).ok()?.get_password().ok()?;

    (!value.trim().is_empty()).then_some(value)
}
