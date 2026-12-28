//! Whether a module being installed was signed by the team.
//!
//! **What is signed.** A module is its files, and the team signs a
//! *statement* of them: one line naming the module, its version, and the
//! digest of its files, the same digest the lockfile keeps ([`statement`]).
//! The detached signature of that line is published with the version, and
//! the website hands it out beside the files. Limen works the statement out
//! again from what it fetched, and checks the signature against that: files
//! changed since they were signed make another statement, and the signature
//! does not fit it. That the website gave it proves nothing.
//!
//! **A native module's library** is not among the sources: it is a file of
//! the version, downloaded for this platform. It has a signature of its own
//! beside it, as Limen's own build has. A native module is the team's only
//! if both are.
//!
//! **A module from a local path** is the developer's own: nothing is checked.

use limen_sign::{Keyring, Verdict};

/// The names a module's statement signature has among a release's files
/// (`scripts/sign-module`).
pub const SIGNATURE_ASSETS: [&str; 2] = ["limen-module.sig", "limen-module.asc"];

/// Two modules that do not go together: one needs versions of a module
/// that another's requirement, or what the website offers, does not allow.
/// The message names both. Nothing was installed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DependencyConflict {
    pub message: String,
}

impl std::fmt::Display for DependencyConflict {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for DependencyConflict {}

/// The line the team signs for a module: which module, which version, and the
/// digest of its files (`sha256:…`, as [`crate::digest_dir`] gives it).
pub fn statement(name: &str, version: &str, digest: &str) -> String {
    format!("limen-module {name} {version} {digest}\n")
}

/// The line another publisher signs for a module of theirs: [`statement`]
/// with the module named in full, `owner/name` — `owner` being their short
/// name on the website.
///
/// For those who sign (`limen-cli module-statement --owner`,
/// `scripts/sign-module`): this Limen checks the team's form only, and a
/// module signed in this one is not the team's to it.
///
/// The team's own modules have no such line, so `barracuda` is refused, as
/// is every name no publisher has.
pub fn statement_of(
    owner: &str,
    name: &str,
    version: &str,
    digest: &str,
) -> Result<String, String> {
    if owner == crate::website::TEAM_SLUG {
        return Err(format!(
            "{owner} is the team: a module of the team's is signed without an owner"
        ));
    }
    let a_slug = !owner.is_empty()
        && owner.len() <= 100
        && owner
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-');
    if !a_slug || crate::website::RESERVED_OWNERS.contains(&owner) {
        return Err(format!(
            "{owner:?} is no publisher's name: it is a workspace's short name on the website \
             (a-z, 0-9 and -), and not limen, local or github"
        ));
    }
    Ok(format!("limen-module {owner}/{name} {version} {digest}\n"))
}

/// The keys a module of `owner`'s is checked against: the team's, built
/// into Limen, for the team's module and for no other; an organization's
/// own list for its module and for no other. Chosen by whose the module is
/// said to be, before a signature is looked at — so a module is never
/// "somebody's we trust", only its owner's or nobody's.
///
/// `organization` is that owner's list, when it is known. An owner that is
/// neither the team nor an organization has no keys at all.
pub(crate) fn ring_of<'a>(
    owner: &crate::website::Owner,
    team: &'a Keyring,
    organization: Option<&'a Keyring>,
) -> Result<&'a Keyring, String> {
    use crate::website::Owner;
    match owner {
        Owner::Team => Ok(team),
        Owner::Workspace { .. } => organization.ok_or_else(|| {
            format!("the signing keys of {owner} are not known: nothing of theirs can be checked")
        }),
        Owner::Unknown(_) => Err(format!("{owner} has no signing keys this Limen knows of")),
    }
}

/// Check a module's files — already digested — against its statement's
/// signature.
pub(crate) fn check_statement(keys: &Keyring, name: &str, version: &str, digest: &str, signature: Option<&[u8]>) -> Verdict {
    keys.verify(statement(name, version, digest).as_bytes(), signature)
}

/// A module's signature and its library's, as one: the worse of the two. A
/// wrong one refuses; else anything not the team's makes the whole not the
/// team's; only two good ones are good.
pub(crate) fn both(source: Verdict, library: Verdict) -> Verdict {
    fn rank(v: &Verdict) -> u8 {
        match v {
            Verdict::Bad(_) => 0,
            Verdict::UnknownSigner { .. } => 1,
            Verdict::Unsigned => 2,
            Verdict::Valid(_) => 3,
        }
    }
    if rank(&library) < rank(&source) { library } else { source }
}

/// Whether what was resolved may be installed: each module's name, version and
/// verdict (None: from a local path, not checked). A wrong signature refuses
/// all of it, said plainly; and so do modules the team did not sign — with
/// no signature, or a stranger's — as [`UnsignedModules`]. There is no
/// saying yes to those: what comes from the website is the team's, or is
/// not installed.
pub(crate) fn admit(modules: &[(String, String, Option<Verdict>)]) -> anyhow::Result<()> {
    let mut unsigned = Vec::new();
    for (name, version, verdict) in modules {
        match verdict {
            Some(Verdict::Bad(why)) => anyhow::bail!("{name} {version} is refused: {why}"),
            Some(Verdict::Unsigned) => {
                unsigned.push(UnsignedModule { name: name.clone(), version: version.clone(), unknown_key: None, repo: String::new() })
            }
            Some(Verdict::UnknownSigner { key }) => unsigned.push(UnsignedModule {
                name: name.clone(),
                version: version.clone(),
                unknown_key: Some(key.clone()),
                repo: String::new(),
            }),
            Some(Verdict::Valid(_)) | None => {}
        }
    }
    if unsigned.is_empty() {
        Ok(())
    } else {
        Err(UnsignedModules { modules: unsigned }.into())
    }
}

/// Why an organization's module was refused: it is not signed by its owner.
/// With no signature, with the team's key, with another organization's, or
/// with a signature over other files or another module's statement — it is
/// not that organization's module, and nothing of it was installed. There
/// is no agreeing to it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NotTheOwners {
    /// The module by its full name, `org1/sysinfo`.
    pub module: String,
    pub version: String,
    pub why: String,
}

impl std::fmt::Display for NotTheOwners {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "{} {} is refused: {}. Nothing was installed",
            self.module, self.version, self.why
        )
    }
}

impl std::error::Error for NotTheOwners {}

/// One key the user is asked to confirm.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AskedKey {
    /// Forty hex digits: the thing to compare.
    pub fingerprint: String,
    /// The key's own user id.
    pub user_id: String,
    /// `active` or `retired`.
    pub state: String,
    /// When the organization added it to its list, as the website says.
    pub added_at: String,
}

/// Why an install stopped short: the module is an organization's, properly
/// signed by a key on that organization's list — and the user has not said
/// yes to that organization, or not to that key. Nothing was installed and
/// nothing was recorded; asked again, it is this again.
///
/// It is a question, and the one who asks the user answers it by installing
/// again with an [`Agreement`] that names the fingerprints. There is no
/// answer that is not fingerprints.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OrganizationQuestion {
    pub workspace_id: String,
    /// The organization's short name: the owner's half of the full name.
    pub slug: String,
    /// Its name, as the website gives it; the short name when it gives none.
    pub name: String,
    /// The user has not agreed to this organization before. Otherwise they
    /// have, and it is a key that is new.
    pub first: bool,
    /// The keys to confirm: its whole list the first time, the ones not
    /// confirmed yet afterwards.
    pub keys: Vec<AskedKey>,
    /// The fingerprint of the key this module is signed with: one of
    /// `keys`.
    pub signed_by: String,
    /// The module by its full name, and its version.
    pub module: String,
    pub version: String,
}

impl std::fmt::Display for OrganizationQuestion {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let keys: Vec<String> = self
            .keys
            .iter()
            .map(|key| match key.user_id.is_empty() {
                true => key.fingerprint.clone(),
                false => format!("{} ({})", key.fingerprint, key.user_id),
            })
            .collect();
        if self.first {
            write!(
                f,
                "{} {} was not installed: it is published by {} ({}), not by the Barracuda team, and \
                 you have not agreed to receive {}'s modules. {}'s signing keys: {}",
                self.module,
                self.version,
                self.name,
                self.slug,
                self.name,
                self.name,
                keys.join(", ")
            )
        } else {
            write!(
                f,
                "{} {} was not installed: it is signed with a key of {} ({}) that you have not \
                 confirmed. The new keys: {}",
                self.module,
                self.version,
                self.name,
                self.slug,
                keys.join(", ")
            )
        }
    }
}

impl std::error::Error for OrganizationQuestion {}

/// The user's "yes" to an [`OrganizationQuestion`]: this organization, and
/// these keys of it, by fingerprint. Keys that are not named are not
/// confirmed, and a module signed with one of those is asked about again.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Agreement {
    pub workspace_id: String,
    pub fingerprints: Vec<String>,
}

/// Why an install stopped short: a module that goes by this name is already
/// installed, from somewhere else. Nothing was installed.
///
/// Everything a module has is kept under what it goes by — the trust it was
/// given, its secrets in the vault, its data — so a module from elsewhere
/// that took the name would take all of that with it. The team's module and
/// one an older Limen installed from somebody's repository both go by the
/// name alone: the second is refused until the first is removed. An
/// organization's module goes by its owner and name, and is never in the
/// way of the team's, nor the team's in its way.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NameTaken {
    pub name: String,
    /// The repository the installed module came from.
    pub installed: String,
    /// The repository the refused one would have come from.
    pub wanted: String,
    /// The installed module by its full name, `github/sysinfo`: what to
    /// remove it by.
    pub full_name: String,
}

impl std::fmt::Display for NameTaken {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "{} is already installed from {}, as {}, and the two would go by one name and share \
             their secrets, approvals and data. To install the one from {}, remove that one first: \
             limen-cli remove {}",
            self.name, self.installed, self.full_name, self.wanted, self.full_name
        )
    }
}

impl std::error::Error for NameTaken {}

/// A module that is not signed by the team: by an unknown key, or by none.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UnsignedModule {
    pub name: String,
    pub version: String,
    pub unknown_key: Option<String>,
    /// Where it comes from — its repository — to be named in the question.
    /// Empty when that is not known.
    pub repo: String,
}

/// Why an install stopped short: these modules are not signed by the team.
/// Nothing of them was installed, and there is no way to agree to it: a
/// module of one's own is not fetched from the website but added from its
/// directory, or put into `modules/local/` ([`OWN_MODULE_HINT`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UnsignedModules {
    pub modules: Vec<UnsignedModule>,
}

impl std::fmt::Display for UnsignedModules {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let names: Vec<String> = self.modules.iter().map(|m| format!("{} {}", m.name, m.version)).collect();
        write!(
            f,
            "refused, not signed by the Barracuda team: {}. {OWN_MODULE_HINT}",
            names.join(", ")
        )
    }
}

/// What to do instead of installing an unsigned module from the website.
pub const OWN_MODULE_HINT: &str = "Limen installs from the website only what the team signed. \
     A module of your own is not installed from there: put it into modules/local/, or add it \
     from its directory with `limen-cli add ./dir`";

impl std::error::Error for UnsignedModules {}

#[cfg(test)]
mod tests {
    use super::*;
    use limen_sign::{KeyStatus, TrustedKey};

    fn fixture(name: &str) -> Vec<u8> {
        std::fs::read(format!("{}/tests/fixtures/{name}", env!("CARGO_MANIFEST_DIR"))).unwrap()
    }

    /// Trusting the throwaway key the fixtures were signed with.
    pub(crate) fn test_keys() -> Keyring {
        let text = |n: &str| -> &'static str { Box::leak(String::from_utf8(fixture(n)).unwrap().into_boxed_str()) };
        Keyring::from_keys(&[TrustedKey {
            name: "test team",
            fingerprint: text("fingerprint.txt").trim(),
            armored: text("key.asc"),
            status: KeyStatus::Active,
        }])
        .unwrap()
    }

    fn module_dir() -> std::path::PathBuf {
        std::path::PathBuf::from(format!("{}/tests/fixtures/signed-module", env!("CARGO_MANIFEST_DIR")))
    }

    #[test]
    fn a_modules_files_as_signed_are_the_teams() {
        let digest = crate::digest_dir(&module_dir()).unwrap();
        let sig = fixture("limen-module.asc");
        let verdict = check_statement(&test_keys(), "signed-demo", "1.2.3", &digest, Some(&sig));
        assert!(verdict.is_valid(), "{verdict:?} for {digest}");
        // Another version, another name, or other files: not what was signed.
        for (name, version, digest) in [
            ("signed-demo", "1.2.4", digest.as_str()),
            ("other", "1.2.3", digest.as_str()),
            ("signed-demo", "1.2.3", "sha256:00"),
        ] {
            assert!(check_statement(&test_keys(), name, version, digest, Some(&sig)).refuses(), "{name} {version} {digest}");
        }
        assert_eq!(check_statement(&test_keys(), "signed-demo", "1.2.3", &digest, None), Verdict::Unsigned);
        // To Limen's own keys the throwaway key is a stranger.
        assert!(matches!(
            check_statement(Keyring::team(), "signed-demo", "1.2.3", &digest, Some(&sig)),
            Verdict::UnknownSigner { .. }
        ));
    }

    /// The team's keys are for the team's modules only, and an
    /// organization's for its own only: whose ring it is goes by the owner.
    #[test]
    fn the_keys_are_chosen_by_the_owner_and_never_shared() {
        use crate::website::Owner;
        use limen_sign::testing::Signer;
        let (team, org1, org2) = (
            Signer::new("team"),
            Signer::new("org1"),
            Signer::new("org2"),
        );
        let team_ring = Keyring::from_keys(&[team.trusted("team")]).unwrap();
        let (org1_ring, _) = Keyring::from_given(&[org1.given("org1")]);
        let workspace = |slug: &str| Owner::Workspace {
            id: format!("id-of-{slug}"),
            slug: slug.into(),
            name: slug.to_uppercase(),
            gone: false,
        };
        let line = statement("sysinfo", "1.0.0", "sha256:00");
        let by = |signer: &Signer| signer.sign(line.as_bytes());
        let check = |owner: &Owner, ring: Option<&Keyring>, signature: &[u8]| {
            ring_of(owner, &team_ring, ring)
                .map(|keys| keys.verify(line.as_bytes(), Some(signature)))
        };

        // Each owner's module under its own keys.
        assert!(check(&Owner::Team, None, &by(&team)).unwrap().is_valid());
        assert!(
            check(&workspace("org1"), Some(&org1_ring), &by(&org1))
                .unwrap()
                .is_valid()
        );
        // The team's module signed by an organization: not the team's —
        // whether or not that organization's list is at hand.
        for ring in [None, Some(&org1_ring)] {
            assert!(matches!(
                check(&Owner::Team, ring, &by(&org1)),
                Ok(Verdict::UnknownSigner { .. })
            ));
        }
        // An organization's module signed by the team, or by another
        // organization: not that organization's.
        for signer in [&team, &org2] {
            assert!(matches!(
                check(&workspace("org1"), Some(&org1_ring), &by(signer)),
                Ok(Verdict::UnknownSigner { .. })
            ));
        }
        // With no list of its own an organization's module is checked
        // against nothing — never against the team's keys instead.
        let no = check(&workspace("org1"), None, &by(&team)).unwrap_err();
        assert!(
            no.contains("the organization ORG1") && no.contains("not known"),
            "{no}"
        );
        // And an owner that is nobody has no keys.
        assert!(
            check(
                &Owner::Unknown("robot".into()),
                Some(&org1_ring),
                &by(&org1)
            )
            .is_err()
        );
    }

    #[test]
    fn a_wrong_signature_refuses_and_so_does_a_missing_one() {
        let m = |name: &str, v: Option<Verdict>| (name.to_string(), "1.0.0".to_string(), v);
        let good = test_keys().verify(&fixture("native-lib.bin"), Some(&fixture("native-lib.bin.sig")));
        let ok = vec![m("signed", Some(good.clone())), m("local", None)];
        assert!(admit(&ok).is_ok(), "the team's, and a local one");

        let mixed = vec![m("signed", Some(good.clone())), m("plain", Some(Verdict::Unsigned)), m("odd", Some(Verdict::UnknownSigner { key: "AB".into() }))];
        let held = admit(&mixed).unwrap_err();
        let unsigned = held
            .downcast_ref::<UnsignedModules>()
            .expect("refused, as unsigned");
        assert_eq!(unsigned.modules.len(), 2);
        assert_eq!((unsigned.modules[0].name.as_str(), &unsigned.modules[0].unknown_key), ("plain", &None));
        assert_eq!(unsigned.modules[1].unknown_key.as_deref(), Some("AB"));
        // Said with what to do with a module of one's own.
        let said = held.to_string();
        assert!(
            said.contains("refused") && said.contains("plain 1.0.0, odd 1.0.0"),
            "{said}"
        );
        assert!(
            said.contains("modules/local/") && said.contains("limen-cli add ./dir"),
            "{said}"
        );

        let tampered = vec![m("plain", Some(Verdict::Unsigned)), m("evil", Some(Verdict::Bad("does not match".into())))];
        let err = admit(&tampered).unwrap_err();
        assert!(
            err.downcast_ref::<UnsignedModules>().is_none(),
            "a wrong one is said as that"
        );
        assert!(
            err.to_string().contains("evil") && err.to_string().contains("refused"),
            "{err}"
        );
    }

    #[test]
    fn a_library_is_checked_as_a_file() {
        let lib = fixture("native-lib.bin");
        let sig = fixture("native-lib.bin.sig");
        assert!(test_keys().verify(&lib, Some(&sig)).is_valid());
        let mut changed = lib.clone();
        changed[0] ^= 1;
        assert!(test_keys().verify(&changed, Some(&sig)).refuses());
    }

    #[test]
    fn a_module_and_its_library_are_as_good_as_the_worse_of_them() {
        let good = || test_keys().verify(&fixture("native-lib.bin"), Some(&fixture("native-lib.bin.sig")));
        let bad = || Verdict::Bad("changed".into());
        let stranger = || Verdict::UnknownSigner { key: "AB".into() };
        assert!(both(good(), good()).is_valid());
        assert_eq!(both(good(), Verdict::Unsigned), Verdict::Unsigned);
        assert_eq!(both(Verdict::Unsigned, good()), Verdict::Unsigned);
        assert_eq!(both(stranger(), Verdict::Unsigned), stranger());
        assert!(both(good(), bad()).refuses());
        assert!(both(bad(), good()).refuses());
        assert!(both(Verdict::Unsigned, bad()).refuses());
    }
}
