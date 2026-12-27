//! Whether what Limen is about to install was signed by the team — or, for
//! an organization's module, by that organization.
//!
//! The team's keys are built in ([`Keyring::team`]). An organization's are
//! given at run time, from its own list ([`Keyring::from_given`]): a ring is
//! one publisher's keys, and what it says is of that publisher only. Which
//! ring a module is checked against is the caller's to choose by the
//! module's owner, never by who happened to sign it.
//!
//! A release — of Limen, of a module — carries a detached OpenPGP signature.
//! Limen has the team's public keys built in ([`TEAM_KEYS`]), each pinned by
//! its fingerprint, and checks the signature here, with no GnuPG on the
//! machine: [`verify`] says [`Verdict::Valid`] and by whom, or why not.
//!
//! What the answers mean to the one installing:
//!
//! * [`Verdict::Valid`] — signed by one of the team's keys: install.
//! * [`Verdict::Bad`] — a team key's signature that does not match what was
//!   downloaded, or something that is no signature at all: refuse.
//! * [`Verdict::Unsigned`], [`Verdict::UnknownSigner`] — nothing from the team:
//!   say so, and let the user decide.
//!
//! **Keys change.** A key that is no longer signed with stays in the list as
//! [`KeyStatus::Retired`], and what it signed still verifies — an old module
//! needs no new release. A key's expiry date is not looked at for the same
//! reason: Limen trusts the keys in this list for as long as they are in it,
//! and they leave it only by a new version of Limen. A key that leaked is
//! taken out; what it signed then counts as from an unknown signer, until the
//! team signs it again — a signature file may hold several signatures, and one
//! good one from the team is enough.

use std::sync::OnceLock;
use std::time::SystemTime;

use pgp::composed::{Deserializable, DetachedSignature, SignedPublicKey};
use pgp::crypto::hash::HashAlgorithm;
use pgp::packet::Signature;
use pgp::types::KeyDetails;

/// Whether the team still signs with a key.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KeyStatus {
    /// Releases are signed with it.
    Active,
    /// No longer signed with; what it signed is still the team's.
    Retired,
}

/// One of the team's keys, as built into Limen.
#[derive(Debug, Clone, Copy)]
pub struct TrustedKey {
    /// Who it is, for the screen: "CRC-BARRACUDA".
    pub name: &'static str,
    /// The primary key's fingerprint: 40 hex digits, no spaces. The key is
    /// trusted by this — its armor is only where the key material comes from.
    pub fingerprint: &'static str,
    /// The public key, ASCII-armored.
    pub armored: &'static str,
    pub status: KeyStatus,
}

/// The team's keys. Changed only by a release of Limen.
pub const TEAM_KEYS: &[TrustedKey] = &[TrustedKey {
    name: "CRC-BARRACUDA",
    fingerprint: "8D151FD231907502BBFA528E140ABA21244518B8",
    armored: include_str!("../../resources/keys/crc-barracuda.asc"),
    status: KeyStatus::Active,
}];

/// A key given at run time: one of an organization's, as its list on the
/// website has it. Trusted by its fingerprint, as a built-in one is.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GivenKey {
    /// Who it is, for the screen: the key's own user id.
    pub name: String,
    /// The primary key's fingerprint: 40 hex digits.
    pub fingerprint: String,
    /// The public key, ASCII-armored.
    pub armored: String,
    pub status: KeyStatus,
}

/// Who signed, when a signature is the team's.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Signer {
    /// The key's name in the list.
    pub name: String,
    /// The primary key's fingerprint, 40 hex digits.
    pub fingerprint: String,
    /// When the signature says it was made.
    pub signed_at: Option<SystemTime>,
    /// The key is one the team no longer signs with.
    pub retired: bool,
}

/// What a signature check found.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Verdict {
    /// Signed by one of the team's keys, and it matches.
    Valid(Signer),
    /// There is no signature.
    Unsigned,
    /// Signed, but by no key of the team's: `key` is the signer's id.
    UnknownSigner { key: String },
    /// A team key's signature that does not match, or not a signature: why.
    Bad(String),
}

impl Verdict {
    pub fn is_valid(&self) -> bool {
        matches!(self, Verdict::Valid(_))
    }

    /// Whether this must stop an install outright, whatever the user says.
    pub fn refuses(&self) -> bool {
        matches!(self, Verdict::Bad(_))
    }
}

/// One trusted key, as the screen shows it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KeyInfo {
    pub name: String,
    /// 40 hex digits.
    pub fingerprint: String,
    /// The key's own user ids: "CRC-BARRACUDA <security@…>".
    pub user_ids: Vec<String>,
    pub status: KeyStatus,
}

/// A key read and checked, ready to verify with.
struct Loaded {
    name: String,
    fingerprint: String,
    retired: bool,
    key: SignedPublicKey,
}

/// A set of trusted keys.
pub struct Keyring {
    keys: Vec<Loaded>,
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02X}")).collect()
}

/// One key, read and held to its pinned fingerprint.
fn load(name: &str, pinned: &str, armored: &str, status: KeyStatus) -> Result<Loaded, String> {
    let (key, _) = SignedPublicKey::from_string(armored)
        .map_err(|e| format!("{name}: not a public key: {e}"))?;
    let fingerprint = hex(key.fingerprint().as_bytes());
    let pinned: String = pinned.chars().filter(|c| !c.is_whitespace()).collect();
    if !fingerprint.eq_ignore_ascii_case(&pinned) {
        return Err(format!(
            "{name}: the key is {fingerprint}, not the pinned {pinned}"
        ));
    }
    key.verify_bindings()
        .map_err(|e| format!("{name}: the key's own signatures do not hold: {e}"))?;
    Ok(Loaded {
        name: name.to_string(),
        fingerprint,
        retired: status == KeyStatus::Retired,
        key,
    })
}

impl Keyring {
    /// Read `keys`. Each has to be a public key whose fingerprint is the one
    /// pinned for it, and whose own signatures hold.
    pub fn from_keys(keys: &[TrustedKey]) -> Result<Self, String> {
        let mut loaded = Vec::new();
        for k in keys {
            loaded.push(load(k.name, k.fingerprint, k.armored, k.status)?);
        }
        Ok(Self { keys: loaded })
    }

    /// Read keys given at run time: a publisher's list. Each is held to
    /// what a built-in key is — a public key whose fingerprint is the one
    /// given for it, with its own signatures holding. One that is not is
    /// left out, and said: nothing it signed verifies, and the others
    /// still do. A fingerprint given twice is one key.
    pub fn from_given(keys: &[GivenKey]) -> (Self, Vec<String>) {
        let mut loaded: Vec<Loaded> = Vec::new();
        let mut left_out = Vec::new();
        for k in keys {
            match load(&k.name, &k.fingerprint, &k.armored, k.status) {
                Ok(key)
                    if loaded
                        .iter()
                        .any(|have| have.fingerprint == key.fingerprint) => {}
                Ok(key) => loaded.push(key),
                Err(why) => left_out.push(why),
            }
        }
        (Self { keys: loaded }, left_out)
    }

    /// Whether there is no key in it: nothing verifies against it.
    pub fn is_empty(&self) -> bool {
        self.keys.is_empty()
    }

    /// The keys in this ring, in the order they were given.
    pub fn keys(&self) -> Vec<KeyInfo> {
        self.keys
            .iter()
            .map(|k| KeyInfo {
                name: k.name.clone(),
                fingerprint: k.fingerprint.clone(),
                user_ids: k.key.details.users.iter().filter_map(|u| u.id.as_str().map(str::to_string)).collect(),
                status: if k.retired { KeyStatus::Retired } else { KeyStatus::Active },
            })
            .collect()
    }

    /// The team's keys, as built in.
    pub fn team() -> &'static Keyring {
        static TEAM: OnceLock<Keyring> = OnceLock::new();
        // The built-in list is checked by a test: it reads.
        TEAM.get_or_init(|| Keyring::from_keys(TEAM_KEYS).expect("the built-in team keys read"))
    }

    /// Check `content` against a detached signature — armored or binary, one
    /// signature or several. `None`: there was no signature to fetch.
    pub fn verify(&self, content: &[u8], signature: Option<&[u8]>) -> Verdict {
        let Some(signature) = signature else {
            return Verdict::Unsigned;
        };
        let signatures = match read_signatures(signature) {
            Ok(s) if s.is_empty() => return Verdict::Bad("the signature file holds no signature".into()),
            Ok(s) => s,
            Err(why) => return Verdict::Bad(format!("the signature file cannot be read: {why}")),
        };
        let mut bad = None;
        let mut unknown = None;
        for sig in &signatures {
            match self.check(content, sig) {
                Checked::Valid(signer) => return Verdict::Valid(signer),
                Checked::Bad(why) => bad = bad.or(Some(why)),
                Checked::Unknown(key) => unknown = unknown.or(Some(key)),
            }
        }
        match (bad, unknown) {
            (Some(why), _) => Verdict::Bad(why),
            (None, Some(key)) => Verdict::UnknownSigner { key },
            (None, None) => Verdict::Bad("the signature file holds no signature".into()),
        }
    }

    fn check(&self, content: &[u8], sig: &Signature) -> Checked {
        let issuers: Vec<String> = sig.issuer_fingerprint().iter().map(|f| hex(f.as_bytes())).collect();
        let key_ids: Vec<String> = sig.issuer_key_id().iter().map(|k| hex(k.as_ref())).collect();
        // Says who it is by: whether a key (or subkey) of ours is that one.
        // A signature that names nobody is tried against every key.
        let named = !issuers.is_empty() || !key_ids.is_empty();
        let is_by = |fingerprint: &str| {
            !named || issuers.iter().any(|i| i == fingerprint) || key_ids.iter().any(|k| fingerprint.ends_with(k.as_str()))
        };
        let mut by_ours = None;
        for k in &self.keys {
            let detached = DetachedSignature::new(sig.clone());
            let mut verified = None;
            if is_by(&k.fingerprint) {
                verified = Some(detached.verify(&k.key, content));
            }
            for sub in &k.key.public_subkeys {
                if verified.as_ref().is_some_and(|v| v.is_ok()) {
                    break;
                }
                if is_by(&hex(sub.fingerprint().as_bytes())) && sub.verify_bindings(&k.key.primary_key).is_ok() {
                    verified = Some(detached.verify(sub, content));
                }
            }
            match verified {
                Some(Ok(())) => {
                    if let Some(weak) = weak_hash(sig) {
                        return Checked::Bad(format!("{}'s signature uses {weak}, which is not trusted", k.name));
                    }
                    return Checked::Valid(Signer {
                        name: k.name.clone(),
                        fingerprint: k.fingerprint.clone(),
                        signed_at: sig.created().map(SystemTime::from),
                        retired: k.retired,
                    });
                }
                Some(Err(_)) if named => by_ours = Some(k.name.clone()),
                _ => {}
            }
        }
        match by_ours {
            Some(name) => Checked::Bad(format!("{name}'s signature does not match what was downloaded")),
            None => Checked::Unknown(issuers.into_iter().next().or(key_ids.into_iter().next()).unwrap_or_else(|| "unnamed".into())),
        }
    }
}

enum Checked {
    Valid(Signer),
    Bad(String),
    Unknown(String),
}

/// A hash no signature should rest on any more.
fn weak_hash(sig: &Signature) -> Option<&'static str> {
    match sig.hash_alg() {
        Some(HashAlgorithm::Md5) => Some("MD5"),
        Some(HashAlgorithm::Sha1) => Some("SHA-1"),
        Some(HashAlgorithm::Ripemd160) => Some("RIPEMD-160"),
        _ => None,
    }
}

const ARMOR_BEGIN: &str = "-----BEGIN PGP SIGNATURE-----";

/// Every signature in a signature file: armored (one block or several, one
/// after the other) or binary.
fn read_signatures(bytes: &[u8]) -> Result<Vec<Signature>, String> {
    let mut out = Vec::new();
    let armored = std::str::from_utf8(bytes).ok().filter(|t| t.trim_start().starts_with(ARMOR_BEGIN));
    if let Some(text) = armored {
        for block in text.split(ARMOR_BEGIN).skip(1) {
            let block = format!("{ARMOR_BEGIN}{block}");
            let (many, _) = DetachedSignature::from_string_many(&block).map_err(|e| e.to_string())?;
            for sig in many {
                out.push(sig.map_err(|e| e.to_string())?.signature);
            }
        }
    } else {
        for sig in DetachedSignature::from_bytes_many(bytes).map_err(|e| e.to_string())? {
            out.push(sig.map_err(|e| e.to_string())?.signature);
        }
    }
    Ok(out)
}

/// Check `content` against `signature` with the team's keys.
pub fn verify(content: &[u8], signature: Option<&[u8]>) -> Verdict {
    Keyring::team().verify(content, signature)
}

/// A key made in memory to sign with, for tests: what the team's key is to
/// a release, with nothing of the team's in it.
#[cfg(feature = "testing")]
#[doc(hidden)]
pub mod testing {
    use super::{KeyStatus, TrustedKey};
    use pgp::composed::{DetachedSignature, KeyType, SecretKeyParamsBuilder, SignedSecretKey};
    use pgp::crypto::hash::HashAlgorithm;
    use pgp::types::{KeyDetails, Password};

    /// A key pair, made anew in each process.
    pub struct Signer {
        key: SignedSecretKey,
        /// The public key, armored.
        pub armored: &'static str,
        /// Its fingerprint, as [`TrustedKey`] pins it.
        pub fingerprint: &'static str,
    }

    impl Signer {
        /// A new key, for `who`.
        pub fn new(who: &str) -> Signer {
            let key = SecretKeyParamsBuilder::default()
                .key_type(KeyType::Ed25519Legacy)
                .can_certify(true)
                .can_sign(true)
                .primary_user_id(who.into())
                .passphrase(None)
                .build()
                .expect("key parameters")
                .generate(rand::rngs::OsRng)
                .expect("generating a key");
            let armored = key
                .to_public_key()
                .to_armored_string(None.into())
                .expect("armoring the public key");
            let fingerprint = super::hex(key.fingerprint().as_bytes());
            Signer {
                key,
                armored: Box::leak(armored.into_boxed_str()),
                fingerprint: Box::leak(fingerprint.into_boxed_str()),
            }
        }

        /// The key as one given at run time, under `name`.
        pub fn given(&self, name: &str) -> super::GivenKey {
            super::GivenKey {
                name: name.to_string(),
                fingerprint: self.fingerprint.to_string(),
                armored: self.armored.to_string(),
                status: KeyStatus::Active,
            }
        }

        /// The key as one to trust, under `name`.
        pub fn trusted(&self, name: &'static str) -> TrustedKey {
            TrustedKey {
                name,
                fingerprint: self.fingerprint,
                armored: self.armored,
                status: KeyStatus::Active,
            }
        }

        /// A detached signature of `content`, armored.
        pub fn sign(&self, content: &[u8]) -> Vec<u8> {
            DetachedSignature::sign_binary_data(
                rand::rngs::OsRng,
                &self.key.primary_key,
                &Password::empty(),
                HashAlgorithm::Sha256,
                content,
            )
            .expect("signing")
            .to_armored_bytes(None.into())
            .expect("armoring the signature")
        }
    }

    /// A ring made from a list given at run time is that publisher's keys
    /// and no others: the team's built-in keys are not in it, and a key
    /// that is not what its fingerprint says is left out, alone.
    #[test]
    fn a_given_list_is_that_publishers_keys_and_no_others() {
        let (org1, org2) = (Signer::new("org1"), Signer::new("org2"));
        let (ring, left_out) = super::Keyring::from_given(&[org1.given("org1 release key")]);
        assert_eq!(left_out, Vec::<String>::new());
        let by_org1 = ring.verify(b"content", Some(&org1.sign(b"content")));
        match &by_org1 {
            super::Verdict::Valid(signer) => {
                assert_eq!(signer.name, "org1 release key");
                assert_eq!(signer.fingerprint, org1.fingerprint);
            }
            other => panic!("{other:?}"),
        }
        // Another organization's key is a stranger's to it…
        assert!(matches!(
            ring.verify(b"content", Some(&org2.sign(b"content"))),
            super::Verdict::UnknownSigner { .. }
        ));
        // …and what this one signed is a stranger's to the team's ring.
        assert!(matches!(
            super::Keyring::team().verify(b"content", Some(&org1.sign(b"content"))),
            super::Verdict::UnknownSigner { .. }
        ));
        // The team's keys are in no given list unless they were given.
        let team: Vec<String> = super::Keyring::team()
            .keys()
            .into_iter()
            .map(|k| k.fingerprint)
            .collect();
        assert!(ring.keys().iter().all(|k| !team.contains(&k.fingerprint)));

        // A key under another's fingerprint, and what is no key: left out,
        // each with why, and the good one still verifies.
        let mut swapped = org2.given("swapped");
        swapped.fingerprint = org1.fingerprint.to_string();
        let mut broken = org2.given("broken");
        broken.armored = "not a key".into();
        let (ring, left_out) = super::Keyring::from_given(&[
            swapped,
            broken,
            org1.given("org1"),
            org1.given("org1 again"),
        ]);
        assert_eq!(left_out.len(), 2, "{left_out:?}");
        assert!(
            left_out[0].contains("not the pinned") && left_out[1].contains("not a public key"),
            "{left_out:?}"
        );
        assert_eq!(ring.keys().len(), 1, "one key, given twice");
        assert!(
            ring.verify(b"content", Some(&org1.sign(b"content")))
                .is_valid()
        );
        assert!(matches!(
            ring.verify(b"content", Some(&org2.sign(b"content"))),
            super::Verdict::UnknownSigner { .. }
        ));
        // A retired key's signatures still hold, and are said to be that.
        let mut retired = org1.given("org1");
        retired.status = KeyStatus::Retired;
        let (ring, _) = super::Keyring::from_given(&[retired]);
        assert!(matches!(
            ring.verify(b"content", Some(&org1.sign(b"content"))),
            super::Verdict::Valid(signer) if signer.retired
        ));
        // No keys: nothing verifies.
        let (none, _) = super::Keyring::from_given(&[]);
        assert!(none.is_empty());
        assert!(
            !none
                .verify(b"content", Some(&org1.sign(b"content")))
                .is_valid()
        );
    }

    #[test]
    fn what_it_signs_is_valid_for_the_one_who_trusts_it_only() {
        let (ours, theirs) = (Signer::new("ours"), Signer::new("theirs"));
        let ring = super::Keyring::from_keys(&[ours.trusted("test")]).unwrap();
        assert!(
            ring.verify(b"content", Some(&ours.sign(b"content")))
                .is_valid()
        );
        assert!(matches!(
            ring.verify(b"content", Some(&theirs.sign(b"content"))),
            super::Verdict::UnknownSigner { .. }
        ));
        assert!(
            ring.verify(b"other", Some(&ours.sign(b"content")))
                .refuses()
        );
    }
}
