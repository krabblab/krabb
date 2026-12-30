# Keyring

Krabb's entries in the keyring of the person: the Keychain on macOS, the Credential Manager on
Windows, and the Secret Service on Linux and other systems.

- `available` says whether a keyring answers.
- `entry` gives one of Krabb's entries, to read, change, or delete.
- `password` reads an entry that holds text, such as a token.

Every entry belongs to the service `it.airscript.krabb`. Entries saved under another name would
be lost, so it never changes.

The `keyring` crate does the same with the same backends, but version 4 needs `zbus` 5, which has
a known hole (RUSTSEC-2026-0724). Once a stable version uses `zbus` 6, it can replace this one.

The unit tests of Krabb never open a real keyring. Before an update of a backend, check on a
keyring made for the test that the new version reads, changes, and deletes what the old one saved,
and that the old one reads what the new one writes.
