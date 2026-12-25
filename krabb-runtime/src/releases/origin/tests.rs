use std::{fs, path::PathBuf};

use super::*;

/// The made-up Sigstore of the library that checks.
#[path = "../../../../krabb-libs/proof/tests/authority/mod.rs"]
mod authority;

use authority::{Authority, Run, hex, sha256};
use time::{Duration, OffsetDateTime};

const NAME: &str = "krabb-v0.2.0-aarch64-apple-darwin.tar.gz";
const CONTENT: &[u8] = b"a new Krabb";

/// A release in a folder, signed by an authority of its own.
struct Release {
    folder: PathBuf,
    authority: Authority,
}

impl Release {
    fn new(change: impl FnOnce(&mut Run)) -> Self {
        let folder = crate::archive::temp("krabb-origin").unwrap();
        let authority = Authority::new();
        let mut run = Run::of(NAME, CONTENT);

        change(&mut run);
        fs::write(folder.join("krabb-v0.2.0.sigstore.json"), authority.sign(&run).to_string())
            .unwrap();

        Self { folder, authority }
    }

    fn keys(&self) -> Keys {
        Keys::read(&self.authority.keys()).unwrap()
    }

    fn check(
        &self,
        content: &[u8],
        known: Keys,
        newest: impl FnOnce() -> Result<Keys, String>,
    ) -> Result<(), String> {
        let base = format!("file://{}", self.folder.display());

        let files = [(NAME.to_owned(), hex(&sha256(content)))];

        check_with("0.2.0", &base, "", &files, || Ok(known), newest)
            .map_err(|error| error.to_string())
    }

    fn check_known(&self, content: &[u8]) -> Result<(), String> {
        self.check(content, self.keys(), || panic!("the known keys are enough"))
    }
}

impl Drop for Release {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.folder);
    }
}

#[test]
fn only_what_the_release_workflow_built_is_installed() {
    let release = Release::new(|_| {});

    assert_eq!(release.check_known(CONTENT), Ok(()));

    let changed = release.check_known(b"another Krabb").unwrap_err();

    assert!(changed.starts_with("Krabb 0.2.0 was not built by Krabb's release workflow"));
    assert!(changed.contains("is not about this file.\nDo not use its files"), "{changed}");

    let fork = Release::new(|run| run.repository = Some("7".into()));
    let refused = fork.check_known(CONTENT).unwrap_err();

    assert!(refused.contains("names another repository: 7"), "{refused}");
}

#[test]
fn a_release_without_a_proof_is_not_installed() {
    let release = Release::new(|_| {});
    let proof = release.folder.join("krabb-v0.2.0.sigstore.json");

    fs::write(&proof, "{}").unwrap();

    let unreadable = release.check_known(CONTENT).unwrap_err();

    assert!(unreadable.starts_with("This Krabb cannot check the proof"), "{unreadable}");
    assert!(unreadable.contains("The proof cannot be read"), "{unreadable}");
    assert!(unreadable.contains("\nReinstall Krabb, which keeps your home"), "{unreadable}");
    assert!(unreadable.contains("0.2.0"), "{unreadable}");

    fs::remove_file(proof).unwrap();

    let missing = release.check_known(CONTENT).unwrap_err();

    assert!(missing.starts_with("Krabb 0.2.0 has no proof of origin"), "{missing}");
}

#[test]
fn a_wrong_clock_is_named_with_both_times() {
    let release = Release::new(|run| {
        run.certified = OffsetDateTime::now_utc() + Duration::days(400);
        run.signed = run.certified + Duration::minutes(1);
    });

    let wrong = release.check_known(CONTENT).unwrap_err();

    assert!(wrong.starts_with("The clock of this computer says 20"), "{wrong}");
    assert!(wrong.ends_with("Set the clock, then try again."), "{wrong}");
}

#[test]
fn newer_keys_are_only_fetched_for_a_key_that_is_not_known() {
    let release = Release::new(|_| {});
    let old = || Keys::read(&Authority::new().keys()).unwrap();

    assert_eq!(release.check(CONTENT, old(), || Ok(release.keys())), Ok(()));

    let offline = release.check(CONTENT, old(), || Err("no network".into())).unwrap_err();

    assert!(offline.contains("It needs newer keys, and they are unavailable: no network."));
    assert!(offline.contains("\nReinstall Krabb"), "{offline}");

    // Once with the newest is enough: then it is nobody's.
    let stranger = release.check(CONTENT, old(), || Ok(old())).unwrap_err();

    assert!(stranger.contains("No known key made the proof"), "{stranger}");
}

#[test]
fn the_first_releases_count_by_the_list_of_their_files() {
    for (version, known) in FIRST {
        assert_eq!(known.len(), 64);
        assert!(crate::releases::compare(version, "0.2.0-rc.1").is_lt());

        let check = |sums: &str| {
            let never = || -> Result<Keys, String> { panic!("nothing to fetch") };

            check_with(version, "https://example.com", sums, &[], Keys::embedded, never)
        };

        let refused = check("made up").unwrap_err().to_string();

        assert!(refused.contains("SHA256SUMS is not the one that was published"), "{refused}");
    }
}
