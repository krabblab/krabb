# Proof

Decides whether a file was built by Krabb's own release workflow, from the Sigstore proof that
GitHub publishes beside it. It works offline: whoever calls it downloads the proof, and a newer
list of keys when the one in Krabb is too old.

A file is accepted only when all of this holds:

- The certificate comes from Sigstore, and a public log of certificates has it.
- The public log of signatures has the proof, from a time at which the certificate was valid.
- The workflow, its branch, the branch the run started from, the numbers of the repository and
  its owner, and a machine of GitHub are the ones that `Signer` names.
- The statement names exactly this file, with exactly this checksum.

`Refusal` tells apart what a person can act on: a clock that is behind, a key that is newer than
this Krabb, a proof from somebody else or of another file, and one that was changed. Somebody who
changes a proof can choose between the last ones, so none of them makes a file safer than another.

`Keys::newest` fetches the newest list through a `Source`, so the caller decides how files are
downloaded. It begins at `keys/root.json`, the root of Sigstore in this build, and follows it to
the current one. Put a newer root there now and then: an old one still works, with more steps.

A key in the list whose kind this Krabb does not know is left out. Otherwise the first new kind
would lock every older Krabb out of its updates.

The checks of the certificate, the signature, and the logs are those of the `sigstore-verify`
crate, whose exact version is fixed. Read what changed in it before an update.

Run `cargo test --locked -p krabb-libs-proof-zmmzf54v` for the tests. They sign proofs with a
made-up Sigstore, and check a real one of GitHub. `make fuzz FUZZ=proof` searches for more.
