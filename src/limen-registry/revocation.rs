//! The check for revoked versions: what the website's lists say of what
//! is installed here.
//!
//! Three kinds of list say a version was revoked, and nothing else does:
//! the one anybody is shown, the one of a workspace's members, and an
//! organization's key list with a key marked compromised. Each is asked
//! for every workspace that has a version installed through it and for
//! every owner of an installed module — not only the current workspace: a
//! version revoked in a workspace the user is not looking at is revoked.
//!
//! A list that was not read — the website off, signed out, access ended,
//! an answer that is not a list — says nothing. Nothing is stopped
//! because of it, and nothing is concluded from a `404`.

use std::collections::BTreeMap;

use anyhow::Result;

use crate::Registry;
use crate::lockfile::{Installed, LockEntry, LockOwner, Lockfile};
use crate::organizations::fingerprint;
use crate::revoked::{KEY_COMPROMISED, REVOKED, Revocations, Revoked};
use crate::website::{self, KeyList, Owner, Revocation, Wait};

/// The list anybody is shown, as [`Revoked::from`] names it.
pub const PUBLIC: &str = "public";

/// What one check found.
#[derive(Debug, Default)]
pub struct Checked {
    /// The installed versions it found revoked that were not known to be:
    /// from now on they are installed and not loaded.
    pub new: Vec<Revoked>,
    /// The lists that were asked for, as [`Revoked::from`] names them.
    pub asked: Vec<String>,
    /// Of those, the ones that were not read, each with why. Nothing is
    /// concluded from them.
    pub not_read: Vec<(String, String)>,
}

/// The lists as they were read at one check.
#[derive(Default)]
pub(crate) struct Lists {
    /// By what each is called in [`Revoked::from`].
    versions: BTreeMap<String, Vec<Revocation>>,
    /// An owner's keys, by the workspace's id.
    keys: BTreeMap<String, KeyList>,
    asked: Vec<String>,
    not_read: Vec<(String, String)>,
}

impl Lists {
    /// What the lists say of this version of `entry`: each list it is
    /// on, with what that list says of it.
    fn of(&self, entry: &LockEntry, installed: &Installed) -> Vec<(String, Revoked)> {
        let mut found = Vec::new();
        let line = |by: &str, reason: &str, note: &str, at: &str| Revoked {
            module: entry.id(),
            version: installed.version.clone(),
            by: by.to_string(),
            reason: reason.to_string(),
            note: note.to_string(),
            at: at.to_string(),
            from: Vec::new(),
            choice: None,
            undone: false,
        };
        for (from, list) in &self.versions {
            let listed = list.iter().find(|r| {
                r.name == entry.name
                    && r.version == installed.version
                    && same_owner(entry, &r.owner)
            });
            if let Some(r) = listed {
                let reason = match r.reason.as_str() {
                    KEY_COMPROMISED => KEY_COMPROMISED,
                    _ => REVOKED,
                };
                found.push((from.clone(), line(&r.by, reason, &r.note, &r.at)));
            }
        }
        // Signed by a key its owner has since marked compromised: the
        // version is withdrawn whether or not a list of versions was read.
        if let Some(LockOwner::Workspace { id, .. }) = &entry.owner
            && let Some(keys) = self.keys.get(id)
            && !installed.fingerprint.is_empty()
            && let Some(key) = keys.keys.iter().find(|key| {
                key.state == "compromised"
                    && fingerprint(&key.fingerprint) == fingerprint(&installed.fingerprint)
            })
        {
            let at = key.revoked_at.clone().unwrap_or_default();
            found.push((
                format!("keys:{id}"),
                line("publisher", KEY_COMPROMISED, "", &at),
            ));
        }
        found
    }
}

/// Whether the owner a list names is the owner of `entry`: the team for
/// the team's module, a workspace — by its id, never by a name — for an
/// organization's. The user's own module is nobody's on any list.
fn same_owner(entry: &LockEntry, listed: &Owner) -> bool {
    match (&entry.owner, listed) {
        (Some(LockOwner::Team), Owner::Team) => true,
        (Some(LockOwner::Workspace { id, .. }), Owner::Workspace { id: theirs, .. }) => {
            id.eq_ignore_ascii_case(theirs)
        }
        _ => false,
    }
}

impl Registry {
    /// Read the lists that say what was revoked, for what is installed.
    fn revocation_lists(&self, lock: &Lockfile, wait: Wait) -> Lists {
        let mut lists = Lists::default();
        let not_read = |from: String, why: String, lists: &mut Lists| {
            lists.not_read.push((from, why));
        };
        // What anybody is shown: the team's, the organizations' public.
        lists.asked.push(PUBLIC.to_string());
        match website::revocations(wait) {
            Ok(list) => {
                lists.versions.insert(PUBLIC.to_string(), list);
            }
            Err(no) => not_read(PUBLIC.to_string(), no.to_string(), &mut lists),
        }
        // Every workspace a version here is the own version of.
        let mut through: Vec<&String> = lock
            .modules
            .iter()
            .flat_map(|m| m.active_in.keys())
            .collect();
        through.sort();
        through.dedup();
        for id in through {
            let from = format!("workspace:{id}");
            lists.asked.push(from.clone());
            let Some(who) = self.who() else {
                not_read(from, "nobody is signed in".to_string(), &mut lists);
                continue;
            };
            match website::revocations_in(id, who) {
                Ok(list) => {
                    lists.versions.insert(from, list);
                }
                Err(no) => not_read(from, no.to_string(), &mut lists),
            }
        }
        // The keys of every owner of an installed module.
        let mut owners: Vec<&String> = lock
            .modules
            .iter()
            .filter_map(|m| match &m.owner {
                Some(LockOwner::Workspace { id, .. }) => Some(id),
                _ => None,
            })
            .collect();
        owners.sort();
        owners.dedup();
        for id in owners {
            let from = format!("keys:{id}");
            lists.asked.push(from.clone());
            match website::keys(id, self.who(), wait) {
                Ok(list) => {
                    lists.keys.insert(id.clone(), list);
                }
                Err(no) => not_read(from, no.to_string(), &mut lists),
            }
        }
        lists
    }

    /// The check: ask the website what was revoked, and put on record
    /// every installed version that was — the one that runs, in any
    /// workspace, and one kept beside it. From then on such a version is
    /// installed and not loaded ([`crate::loadable`]), until the user
    /// says what to do with it.
    ///
    /// It stops, and does nothing else: nothing is removed, updated or
    /// installed. With the website off nothing is read, and nothing
    /// changes.
    pub fn check_revocations(&self, wait: Wait) -> Result<Checked> {
        // Asked before the lockfile is held: nobody waits for the website.
        let lock = Lockfile::load(&self.lock_path())?;
        let lists = self.revocation_lists(&lock, wait);
        let (_held, lock) = self.lock_to_change()?;
        let mut record = Revocations::load(self.home())?;
        let before = record.clone();
        let mut checked = Checked::default();
        for entry in &lock.modules {
            for installed in &entry.installed {
                let found = lists.of(entry, installed);
                let Some((_, said)) = found.first() else {
                    continue;
                };
                let from: Vec<String> = found.iter().map(|(from, _)| from.clone()).collect();
                match record.of_mut(&said.module, &said.version) {
                    Some(known) => {
                        known.by = said.by.clone();
                        known.reason = said.reason.clone();
                        known.note = said.note.clone();
                        known.at = said.at.clone();
                        for from in from {
                            if !known.from.contains(&from) {
                                known.from.push(from);
                            }
                        }
                    }
                    None => {
                        let mut new = said.clone();
                        new.from = from;
                        checked.new.push(new.clone());
                        record.revoked.push(new);
                    }
                }
            }
        }
        if record != before {
            record.save(self.home())?;
        }
        checked.asked = lists.asked;
        checked.not_read = lists.not_read;
        Ok(checked)
    }
}
