//! The organizations whose modules the user agreed to receive, and the keys
//! of each that the user confirmed.
//!
//! A module of the team's is the team's by a key built into Limen. An
//! organization's module is that organization's by a key from a list the
//! website gives — and the website is where the module comes from too. What
//! stands between a website that was got at and the user is the question
//! asked before the first module of an organization, and again for every
//! key that was not confirmed before: its name, and the fingerprints, which
//! the user can compare with what the organization's administrator says.
//!
//! What was answered is kept here, in `organizations.json` in Limen's home,
//! by the workspace's id: its name and short name as they were then, and
//! the fingerprints confirmed. "No" keeps nothing.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};

const FILE: &str = "organizations.json";

/// One key the user confirmed, by its fingerprint.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ConfirmedKey {
    /// The key's own user id, as it was shown.
    #[serde(default)]
    pub user_id: String,
    /// The day it was confirmed, `YYYY-MM-DD`.
    #[serde(default)]
    pub confirmed: String,
}

/// An organization the user agreed to receive modules from.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Organization {
    /// Its short name: the owner's half of its modules' full names.
    pub slug: String,
    /// Its name, as it was shown when the user agreed.
    #[serde(default)]
    pub name: String,
    /// The day the user agreed, `YYYY-MM-DD`.
    #[serde(default)]
    pub agreed: String,
    /// The keys confirmed, by fingerprint: forty hex digits, upper case.
    #[serde(default)]
    pub keys: BTreeMap<String, ConfirmedKey>,
}

/// The record: workspace id → the organization.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Organizations {
    #[serde(default)]
    organizations: BTreeMap<String, Organization>,
}

/// A fingerprint as it is kept and compared: hex digits only, upper case.
pub fn fingerprint(given: &str) -> String {
    given
        .chars()
        .filter(|c| c.is_ascii_hexdigit())
        .collect::<String>()
        .to_uppercase()
}

impl Organizations {
    fn path(home: &Path) -> PathBuf {
        home.join(FILE)
    }

    /// The record in `home`; empty when there is none. One that cannot be
    /// read is an error: it is not taken for "nobody was agreed to" and
    /// written over.
    pub fn load(home: &Path) -> Result<Self> {
        let path = Self::path(home);
        if !path.exists() {
            return Ok(Self::default());
        }
        let text = std::fs::read_to_string(&path)
            .with_context(|| format!("reading {}", path.display()))?;
        serde_json::from_str(&text).with_context(|| format!("parsing {}", path.display()))
    }

    /// Write it to `home`, whole or not at all.
    pub fn save(&self, home: &Path) -> Result<()> {
        let path = Self::path(home);
        std::fs::create_dir_all(home).with_context(|| format!("creating {}", home.display()))?;
        let part = path.with_extension("json.part");
        std::fs::write(&part, serde_json::to_string_pretty(self)?)
            .and_then(|()| std::fs::rename(&part, &path))
            .with_context(|| format!("writing {}", path.display()))
    }

    /// The organization with this workspace id, if the user agreed to it.
    pub fn get(&self, id: &str) -> Option<&Organization> {
        self.organizations.get(id)
    }

    /// Every organization agreed to, by workspace id.
    pub fn all(&self) -> impl Iterator<Item = (&String, &Organization)> {
        self.organizations.iter()
    }

    /// Whether the user confirmed the key `fingerprint` for the workspace
    /// `id`. A key confirmed for one organization is confirmed for no other.
    pub fn confirmed(&self, id: &str, key: &str) -> bool {
        self.get(id)
            .is_some_and(|org| org.keys.contains_key(&fingerprint(key)))
    }

    /// The user agreed: the organization is recorded, with these keys
    /// (fingerprint, user id) confirmed besides those it had. Its name and
    /// short name are kept as they are now.
    pub fn agree(&mut self, id: &str, slug: &str, name: &str, keys: &[(String, String)]) {
        let today = limen_proto::date::format(limen_proto::date::today(), false);
        let org = self.organizations.entry(id.to_string()).or_default();
        org.slug = slug.to_string();
        org.name = name.to_string();
        if org.agreed.is_empty() {
            org.agreed = today.clone();
        }
        for (key, user_id) in keys {
            org.keys
                .entry(fingerprint(key))
                .or_insert_with(|| ConfirmedKey {
                    user_id: user_id.clone(),
                    confirmed: today.clone(),
                });
        }
    }

    /// The user took the agreement back: the organization and its confirmed
    /// keys are forgotten. Whether there was one. Its installed modules are
    /// not touched here.
    pub fn withdraw(&mut self, id: &str) -> bool {
        self.organizations.remove(id).is_some()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_was_agreed_to_is_kept_by_workspace_and_by_key() {
        let home = std::env::temp_dir().join(format!("limen-orgs-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&home);
        assert_eq!(
            Organizations::load(&home).unwrap(),
            Organizations::default()
        );
        assert!(!home.exists(), "reading made nothing");

        let a = "AAAA1111AAAA1111AAAA1111AAAA1111AAAA1111";
        let b = "BBBB2222BBBB2222BBBB2222BBBB2222BBBB2222";
        let mut orgs = Organizations::default();
        orgs.agree(
            "id-1",
            "org1",
            "Org One",
            &[(a.to_lowercase(), "org1 release".into())],
        );
        orgs.save(&home).unwrap();
        let mut back = Organizations::load(&home).unwrap();
        assert_eq!(back, orgs);
        // However the fingerprint is written.
        assert!(back.confirmed("id-1", a));
        assert!(back.confirmed("id-1", &format!("aaaa 1111 {}", a[8..].to_lowercase())));
        // Another key of the same organization, and the same key for
        // another organization: not confirmed.
        assert!(!back.confirmed("id-1", b));
        assert!(!back.confirmed("id-2", a));

        // A new key is added to those it had; the day it agreed stays.
        let agreed = back.get("id-1").unwrap().agreed.clone();
        assert_eq!(agreed.len(), 10, "{agreed}");
        back.agree(
            "id-1",
            "org1",
            "Org One Ltd",
            &[(b.into(), "org1 new".into())],
        );
        assert!(back.confirmed("id-1", a) && back.confirmed("id-1", b));
        assert_eq!(back.get("id-1").unwrap().name, "Org One Ltd");
        assert_eq!(back.get("id-1").unwrap().agreed, agreed);

        // Taken back: all of it, and only that organization's.
        back.agree("id-2", "org2", "Org Two", &[(a.into(), String::new())]);
        assert!(back.withdraw("id-1"));
        assert!(!back.withdraw("id-1"));
        assert!(!back.confirmed("id-1", a) && back.confirmed("id-2", a));
        assert_eq!(back.all().count(), 1);

        // A record that cannot be read is not "nobody".
        std::fs::write(home.join(FILE), "{ not json").unwrap();
        assert!(Organizations::load(&home).is_err());
        let _ = std::fs::remove_dir_all(&home);
    }
}
