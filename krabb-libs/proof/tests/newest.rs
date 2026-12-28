//! Fetching newer keys, from a made-up Sigstore that signs its lists as the real one does.

mod authority;

use std::collections::BTreeMap;

use authority::{Authority, Run, hex, sha256};
use jiff::Timestamp;
use krabb_proof::{Keys, Proof, Refusal, Signer, Source};
use rcgen::{KeyPair, PKCS_ED25519, PublicKeyData, SigningKey};
use serde_json::{Value, json};
use sigstore_tuf::canonical_json::to_canonical_bytes;

const NAME: &str = "krabb-v0.2.0-aarch64-apple-darwin.tar.gz";
const LATER: &str = "2099-01-01T00:00:00Z";

/// What the server has, by its path.
#[derive(Clone, Default)]
struct Server(BTreeMap<String, Vec<u8>>);

impl Source for Server {
    fn get(&self, path: &str, limit: u64) -> Result<Option<Vec<u8>>, String> {
        assert!(limit <= 5_000_000, "{path}");

        Ok(self.0.get(path).cloned())
    }
}

struct Publisher {
    key: KeyPair,
}

impl Publisher {
    fn new() -> Self {
        Self { key: KeyPair::generate_for(&PKCS_ED25519).unwrap() }
    }

    fn sign(&self, said: &Value) -> Vec<u8> {
        self.sign_with(said, &[self])
    }

    fn sign_with(&self, said: &Value, all: &[&Self]) -> Vec<u8> {
        let bytes = to_canonical_bytes(said).unwrap();

        let signatures = all
            .iter()
            .map(|one| json!({"keyid": one.id(), "sig": hex(&one.key.sign(&bytes).unwrap())}));

        let signatures = signatures.collect::<Vec<_>>();

        json!({"signed": said, "signatures": signatures}).to_string().into_bytes()
    }

    fn id(&self) -> String {
        hex(&sha256(self.key.der_bytes()))
    }

    /// Says that this one signs everything from now on.
    fn root(&self, version: u64, expires: &str) -> Value {
        let role = json!({"keyids": [self.id()], "threshold": 1});

        json!({
            "_type": "root",
            "spec_version": "1.0",
            "version": version,
            "expires": expires,
            "consistent_snapshot": true,
            "keys": {self.id(): {
                "keytype": "ed25519",
                "scheme": "ed25519",
                "keyval": {"public": hex(self.key.der_bytes())},
            }},
            "roles": {"root": role, "timestamp": role, "snapshot": role, "targets": role},
        })
    }

    /// Publishes LIST until EXPIRES.
    fn publish(&self, server: &mut Server, list: &str, expires: &str) {
        let role = |kind: &str, content: Value| {
            let mut said = json!({
                "_type": kind,
                "spec_version": "1.0",
                "version": 1,
                "expires": expires,
            });

            said.as_object_mut().unwrap().extend(content.as_object().unwrap().clone());

            self.sign(&said)
        };

        let sum = hex(&sha256(list.as_bytes()));

        let targets = json!({"targets": {
            "trusted_root.json": {"length": list.len(), "hashes": {"sha256": sum}},
        }});

        let files = [
            (
                "timestamp.json",
                role("timestamp", json!({"meta": {"snapshot.json": {"version": 1}}})),
            ),
            (
                "1.snapshot.json",
                role("snapshot", json!({"meta": {"targets.json": {"version": 1}}})),
            ),
            ("1.targets.json", role("targets", targets)),
        ];

        server.0.extend(files.map(|(path, bytes)| (path.to_owned(), bytes)));
        server.0.insert(format!("targets/{sum}.trusted_root.json"), list.as_bytes().to_vec());
    }
}

/// Whether what AUTHORITY signs gets through with the newest keys of SERVER.
fn check(authority: &Authority, server: &Server, root: &[u8]) -> Result<(), String> {
    let keys = Keys::newest_from(server.clone(), root, Timestamp::now())?;
    let proof = authority.sign(&Run::of(NAME, b"new"));
    let proof = Proof::read(proof.to_string().as_bytes()).unwrap();

    keys.check(&proof, &Signer::RELEASE, NAME, sha256(b"new"))
        .map_err(|refusal: Refusal| refusal.to_string())
}

#[test]
fn an_old_krabb_follows_sigstore_to_its_newest_keys() {
    let (first, second) = (Publisher::new(), Publisher::new());

    let authority = Authority::new();

    // Its own root is out of date by now.
    let known = first.sign(&first.root(1, "2020-01-01T00:00:00Z"));
    let mut server = Server::default();

    second.publish(&mut server, &authority.keys(), LATER);

    assert!(check(&authority, &server, &known).is_err(), "nobody said who the second one is");

    // Both sign when one follows the other.
    let next = second.root(2, LATER);

    server.0.insert("2.root.json".into(), second.sign(&next));

    assert!(check(&authority, &server, &known).is_err(), "the first one did not agree");

    server.0.insert("2.root.json".into(), first.sign_with(&next, &[&first, &second]));

    assert_eq!(check(&authority, &server, &known), Ok(()));
}

#[test]
fn a_list_that_is_old_or_changed_does_not_count() {
    let publisher = Publisher::new();
    let authority = Authority::new();
    let root = publisher.sign(&publisher.root(1, LATER));
    let mut server = Server::default();

    publisher.publish(&mut server, &authority.keys(), LATER);

    assert_eq!(check(&authority, &server, &root), Ok(()));

    // Somebody puts other keys in the place of these.
    let list = server.0.keys().find(|path| path.starts_with("targets/")).unwrap().clone();
    let mut changed = server.clone();

    changed.0.insert(list.clone(), Authority::new().keys().into_bytes());

    assert!(check(&authority, &changed, &root).is_err());

    for path in server.0.keys() {
        let mut less = server.clone();

        less.0.remove(path);

        assert!(check(&authority, &less, &root).is_err(), "{path}");
    }

    let mut old = Server::default();

    publisher.publish(&mut old, &authority.keys(), "2020-01-01T00:00:00Z");

    assert!(check(&authority, &old, &root).unwrap_err().contains("expired"));
}

#[test]
fn a_server_cannot_send_without_end() {
    /// Asks for less than the server has, which then sends all of it anyway.
    struct Endless(std::sync::Arc<std::sync::atomic::AtomicUsize>, Vec<u8>);

    impl Source for Endless {
        fn get(&self, path: &str, limit: u64) -> Result<Option<Vec<u8>>, String> {
            self.0.fetch_add(1, std::sync::atomic::Ordering::Relaxed);

            let version = path.strip_suffix(".root.json").map(|version| version.parse::<u64>());

            match version {
                Some(Ok(version)) if self.1.is_empty() => Ok(Some(chain(version))),
                _ => Ok(Some(self.1.repeat(limit as usize + 1))),
            }
        }
    }

    /// Every root says the same, so each one follows the one before.
    fn chain(version: u64) -> Vec<u8> {
        static KEY: std::sync::OnceLock<Publisher> = std::sync::OnceLock::new();

        let publisher = KEY.get_or_init(Publisher::new);

        publisher.sign(&publisher.root(version, LATER))
    }

    for sent in [Vec::new(), b" ".to_vec()] {
        let asked = std::sync::Arc::default();
        let server = Endless(std::sync::Arc::clone(&asked), sent.clone());
        let error = Keys::newest_from(server, &chain(1), Timestamp::now()).unwrap_err();
        let asked = asked.load(std::sync::atomic::Ordering::Relaxed);

        assert!(asked < 100, "{asked}");
        assert!(sent.is_empty() || error.contains("too large"), "{error}");
    }
}
