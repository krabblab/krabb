//! A made-up Sigstore, which signs proofs as the real one does for a run of GitHub Actions.

use base64::Engine;
use base64::engine::general_purpose::STANDARD;

use rcgen::{
    BasicConstraints, Certificate, CertificateParams, CustomExtension, DistinguishedName,
    ExtendedKeyUsagePurpose, IsCa, Issuer, KeyPair, KeyUsagePurpose, PKCS_ECDSA_P256_SHA256,
    PublicKeyData, SanType, SerialNumber, SigningKey,
};

use ring::digest::{SHA256, digest};
use serde_json::{Value, json};
use time::{Duration, OffsetDateTime};

const SCTS: &[u64] = &[1, 3, 6, 1, 4, 1, 11129, 2, 4, 2];
const CLAIMS: &[u64] = &[1, 3, 6, 1, 4, 1, 57264, 1];

pub fn sha256(bytes: &[u8]) -> [u8; 32] {
    digest(&SHA256, bytes).as_ref().try_into().unwrap()
}

/// What a run of GitHub Actions says about itself. By default it is the release of Krabb.
#[derive(Clone)]
pub struct Run {
    pub issuer: String,
    pub address: String,
    pub workflow: Option<String>,
    pub branch: Option<String>,
    pub repository: Option<String>,
    pub owner: Option<String>,
    pub machine: Option<String>,
    pub statement: String,
    pub predicate: String,
    pub files: Vec<(String, [u8; 32])>,
    /// When it signed, against the time of its certificate.
    pub signed: OffsetDateTime,
    pub certified: OffsetDateTime,
}

impl Run {
    pub fn of(name: &str, content: &[u8]) -> Self {
        let address =
            "https://github.com/krabblab/krabb/.github/workflows/publish.yml@refs/heads/main";

        let now = OffsetDateTime::now_utc() - Duration::minutes(1);

        Self {
            issuer: "https://token.actions.githubusercontent.com".into(),
            address: address.into(),
            workflow: Some(address.into()),
            branch: Some("refs/heads/main".into()),
            repository: Some("1368468117".into()),
            owner: Some("347915873".into()),
            machine: Some("github-hosted".into()),
            statement: "https://in-toto.io/Statement/v1".into(),
            predicate: "https://slsa.dev/provenance/v1".into(),
            files: vec![("other.txt".into(), sha256(b"other")), (name.into(), sha256(content))],
            signed: now,
            certified: now - Duration::minutes(1),
        }
    }
}

pub struct Authority {
    issuer: Issuer<'static, KeyPair>,
    certificate: Certificate,
    /// The log of certificates, and the one of signatures.
    certified: KeyPair,
    signed: KeyPair,
}

impl Authority {
    pub fn new() -> Self {
        let key = key();

        let mut params = CertificateParams::default();

        params.is_ca = IsCa::Ca(BasicConstraints::Constrained(0));
        params.key_usages = vec![KeyUsagePurpose::KeyCertSign];

        let certificate = params.self_signed(&key).unwrap();

        Self {
            issuer: Issuer::new(params, key),
            certificate,
            certified: self::key(),
            signed: self::key(),
        }
    }

    /// The list of keys that somebody who trusts it has.
    pub fn keys(&self) -> String {
        let since = json!({"start": "2020-01-01T00:00:00Z"});

        let log = |url: &str, key: &KeyPair| {
            json!({
                "baseUrl": url,
                "hashAlgorithm": "SHA2_256",
                "publicKey": {
                    "rawBytes": STANDARD.encode(key.subject_public_key_info()),
                    "keyDetails": "PKIX_ECDSA_P256_SHA_256",
                    "validFor": since,
                },
                "logId": {"keyId": STANDARD.encode(id(key))},
            })
        };

        json!({
            "mediaType": "application/vnd.dev.sigstore.trustedroot+json;version=0.1",
            "tlogs": [log("https://log.test", &self.signed)],
            "ctlogs": [log("https://certificates.test", &self.certified)],
            "certificateAuthorities": [{
                "subject": {"organization": "test", "commonName": "test"},
                "uri": "https://authority.test",
                "certChain": {
                    "certificates": [{"rawBytes": STANDARD.encode(self.certificate.der())}],
                },
                "validFor": since,
            }],
            "timestampAuthorities": [],
        })
        .to_string()
    }

    pub fn sign(&self, run: &Run) -> Value {
        let key = key();

        let certificate = self.certify(run, &key);

        let subject = run
            .files
            .iter()
            .map(|(name, sum)| json!({"name": name, "digest": {"sha256": hex(sum)}}));

        let payload = json!({
            "_type": run.statement,
            "subject": subject.collect::<Vec<_>>(),
            "predicateType": run.predicate,
            "predicate": {},
        })
        .to_string();

        let kind = "application/vnd.in-toto+json";
        let signed = format!("DSSEv1 {} {kind} {} {payload}", kind.len(), payload.len());
        let signature = STANDARD.encode(key.sign(signed.as_bytes()).unwrap());

        json!({
            "mediaType": "application/vnd.dev.sigstore.bundle.v0.3+json",
            "verificationMaterial": {
                "certificate": {"rawBytes": STANDARD.encode(certificate.der())},
                "tlogEntries": [self.log(run, &certificate, &payload, &signature)],
                "timestampVerificationData": {},
            },
            "dsseEnvelope": {
                "payload": STANDARD.encode(&payload),
                "payloadType": kind,
                "signatures": [{"sig": signature}],
            },
        })
    }

    /// The certificate, with a receipt that the log of certificates has it.
    fn certify(&self, run: &Run, key: &KeyPair) -> Certificate {
        let mut params = CertificateParams::default();

        params.distinguished_name = DistinguishedName::new();
        params.serial_number = Some(SerialNumber::from(7_u64));
        params.not_before = run.certified;
        params.not_after = run.certified + Duration::minutes(10);
        params.key_usages = vec![KeyUsagePurpose::DigitalSignature];
        params.extended_key_usages = vec![ExtendedKeyUsagePurpose::CodeSigning];
        params.subject_alt_names = vec![SanType::URI(run.address.clone().try_into().unwrap())];

        for (number, value) in [
            (8, &Some(run.issuer.clone())),
            (9, &run.workflow),
            (11, &run.machine),
            (14, &run.branch),
            (15, &run.repository),
            (17, &run.owner),
        ] {
            let Some(value) = value else { continue };

            let claim = [CLAIMS, &[number]].concat();

            params
                .custom_extensions
                .push(CustomExtension::from_oid_content(&claim, der(0x0c, value.as_bytes())));
        }

        let first = params.signed_by(key, &self.issuer).unwrap();

        let receipt = self.receipt(first.der(), run.certified);

        params.custom_extensions.push(CustomExtension::from_oid_content(SCTS, receipt));
        params.signed_by(key, &self.issuer).unwrap()
    }

    fn receipt(&self, certificate: &[u8], at: OffsetDateTime) -> Vec<u8> {
        let at = u64::try_from(at.unix_timestamp() * 1000).unwrap().to_be_bytes();

        // The part of a certificate that is signed comes first in it.
        let (inner, _) = part(certificate);
        let (_, rest) = part(inner);
        let body = &inner[..inner.len() - rest.len()];

        let mut signed = vec![0, 0];

        signed.extend(at);
        signed.extend([0, 1]);
        signed.extend(sha256(&self.issuer.key().subject_public_key_info()));
        signed.extend(&u32::try_from(body.len()).unwrap().to_be_bytes()[1..]);
        signed.extend(body);
        signed.extend([0, 0]);

        let signature = self.certified.sign(&signed).unwrap();
        let mut receipt = vec![0];

        receipt.extend(id(&self.certified));
        receipt.extend(at);
        receipt.extend([0, 0, 4, 3]);
        receipt.extend(sized(&signature));

        der(0x04, &sized(&sized(&receipt)))
    }

    /// The only entry of a log, with the promise and the proof that it is there.
    fn log(&self, run: &Run, certificate: &Certificate, payload: &str, signature: &str) -> Value {
        let body = json!({
            "apiVersion": "0.0.1",
            "kind": "dsse",
            "spec": {
                "envelopeHash": {"algorithm": "sha256", "value": hex(&sha256(b"envelope"))},
                "payloadHash": {"algorithm": "sha256", "value": hex(&sha256(payload.as_bytes()))},
                "signatures": [{
                    "signature": signature,
                    "verifier": STANDARD.encode(pem(certificate.der())),
                }],
            },
        })
        .to_string();

        let at = run.signed.unix_timestamp();
        let log = id(&self.signed);
        let root = STANDARD.encode(sha256(&[&[0], body.as_bytes()].concat()));

        let promised = format!(
            r#"{{"body":"{}","integratedTime":{at},"logID":"{}","logIndex":0}}"#,
            STANDARD.encode(&body),
            hex(&log)
        );

        let note = format!("log.test\n1\n{root}\n");
        let seal = [&log[..4], &self.signed.sign(note.as_bytes()).unwrap()].concat();

        json!({
            "logIndex": "0",
            "logId": {"keyId": STANDARD.encode(log)},
            "kindVersion": {"kind": "dsse", "version": "0.0.1"},
            "integratedTime": at.to_string(),
            "inclusionPromise": {
                "signedEntryTimestamp":
                    STANDARD.encode(self.signed.sign(promised.as_bytes()).unwrap()),
            },
            "inclusionProof": {
                "logIndex": "0",
                "rootHash": root,
                "treeSize": "1",
                "hashes": [],
                "checkpoint": {
                    "envelope": format!("{note}\n\u{2014} log.test {}\n", STANDARD.encode(seal)),
                },
            },
            "canonicalizedBody": STANDARD.encode(body),
        })
    }
}

fn key() -> KeyPair {
    KeyPair::generate_for(&PKCS_ECDSA_P256_SHA256).unwrap()
}

fn id(key: &KeyPair) -> [u8; 32] {
    sha256(&key.subject_public_key_info())
}

pub fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

fn pem(certificate: &[u8]) -> String {
    let text = STANDARD.encode(certificate);

    format!("-----BEGIN CERTIFICATE-----\n{text}\n-----END CERTIFICATE-----\n")
}

/// Bytes with their length before them, as certificate logs write it.
fn sized(bytes: &[u8]) -> Vec<u8> {
    [&u16::try_from(bytes.len()).unwrap().to_be_bytes(), bytes].concat()
}

/// One value as certificates write it.
fn der(tag: u8, bytes: &[u8]) -> Vec<u8> {
    let length = u16::try_from(bytes.len()).unwrap();

    let mut value = match length {
        0..128 => vec![tag, u8::try_from(length).unwrap()],
        128..256 => vec![tag, 0x81, u8::try_from(length).unwrap()],
        _ => [&[tag, 0x82][..], &length.to_be_bytes()].concat(),
    };

    value.extend(bytes);
    value
}

/// The content of the first value in BYTES, and what comes after it.
fn part(bytes: &[u8]) -> (&[u8], &[u8]) {
    let (length, start) = match bytes[1] {
        short @ 0..128 => (usize::from(short), 2),

        long => {
            let count = usize::from(long & 0x7f);
            let length =
                bytes[2..2 + count].iter().fold(0, |sum, byte| sum << 8 | usize::from(*byte));

            (length, 2 + count)
        }
    };

    bytes[start..].split_at(length)
}
