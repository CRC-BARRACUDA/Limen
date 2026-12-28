//! Access that ended, and what Limen remembers of it.
//!
//! A module that came through a workspace is this user's for as long as
//! they are a member of it and its owner gives it to that workspace. That
//! can end: the user signs out, is removed from the workspace, or the
//! module — or the version of it that is installed — is no longer given.
//! In every one of these **what is installed stays and keeps working**.
//! It is only not updated, and it is marked so that the user knows why.
//!
//! Nothing here stops a module: that is for a version that was revoked
//! ([`crate::Revocations`]), which is another thing and is said in other
//! words. And nothing is concluded from a website that did not answer: an
//! outage changes no line of this record.
//!
//! The record is `access.json` in Limen's home. It has the workspaces
//! that modules are installed under — by id, with the names they had, so
//! that one the user can no longer reach is still called something — and
//! for each whether access to it ended and which of its modules it is no
//! longer shown. A workspace with nothing installed under it is not kept.
//! Being signed out is not on record: that is asked of the sign-in.

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};

use crate::lockfile::{LockEntry, Lockfile};
use crate::registry::Registry;
use crate::website::{MemberError, Workspace};

const FILE: &str = "access.json";

/// Why a module that runs is not updated here.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum NotUpdated {
    /// Nobody is signed in: the website is not asked about a workspace's
    /// modules.
    SignedOut,
    /// The API key Limen asks with (`LIMEN_TOKEN`) was refused.
    KeyRefused,
    /// The user is no longer a member of the workspace the version came
    /// through, or the workspace is gone.
    NoAccess,
    /// The workspace is no longer shown the module, or the version of it
    /// that is installed: its owner took it back.
    Withdrawn,
    /// The organization that published it no longer exists.
    PublisherGone,
}

impl NotUpdated {
    /// In a few words, for a line of a list or of the log.
    pub fn why(self) -> &'static str {
        match self {
            NotUpdated::SignedOut => "sign in to check for updates",
            NotUpdated::KeyRefused => "the website refused the API key in LIMEN_TOKEN; not updated",
            NotUpdated::NoAccess => {
                "you no longer have access to the workspace it came through; not updated"
            }
            NotUpdated::Withdrawn => "no longer available to you; not updated",
            NotUpdated::PublisherGone => "the publisher no longer exists; there will be no updates",
        }
    }
}

/// A workspace that modules are installed under, as Limen remembers it.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Known {
    /// Its short name and its name, as they were when the website last
    /// listed it. Empty: never heard.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub slug: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub name: String,
    /// The website no longer has it among the user's workspaces.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub ended: bool,
    /// The modules installed under it, by what each goes by, that its
    /// members are no longer shown.
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub not_shown: BTreeSet<String>,
}

/// The record.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Access {
    /// By the workspace's id.
    #[serde(default)]
    pub workspaces: BTreeMap<String, Known>,
}

/// A workspace that modules are installed under: what the switcher needs
/// of one the website may no longer list.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Remembered {
    pub id: String,
    pub slug: String,
    pub name: String,
    /// Access to it ended, as far as the website last said.
    pub ended: bool,
}

impl Access {
    /// The record in `home`. None, or one that cannot be read, is an
    /// empty one: it only marks, and what it had is heard again from the
    /// website.
    pub fn load(home: &Path) -> Self {
        std::fs::read_to_string(home.join(FILE))
            .ok()
            .and_then(|text| serde_json::from_str(&text).ok())
            .unwrap_or_default()
    }

    fn save(&self, home: &Path) -> Result<()> {
        let path = home.join(FILE);
        std::fs::create_dir_all(home).with_context(|| format!("creating {}", home.display()))?;
        let part = path.with_extension("json.part");
        std::fs::write(&part, serde_json::to_string_pretty(self)?)
            .and_then(|()| std::fs::rename(&part, &path))
            .with_context(|| format!("writing {}", path.display()))
    }

    /// Whether access to the workspace with this id ended.
    pub fn ended(&self, workspace: &str) -> bool {
        self.workspaces
            .get(workspace)
            .is_some_and(|known| known.ended)
    }

    /// Whether the workspace is no longer shown the module that goes by
    /// `module`.
    pub fn not_shown(&self, workspace: &str, module: &str) -> bool {
        self.workspaces
            .get(workspace)
            .is_some_and(|known| known.not_shown.contains(module))
    }
}

/// The workspaces that a version of some module is installed under.
fn with_modules(home: &Path) -> BTreeSet<String> {
    let lock = Lockfile::load(&home.join("limen.lock")).unwrap_or_default();
    lock.modules
        .iter()
        .flat_map(|entry| entry.active_in.keys().cloned())
        .collect()
}

/// Change the record in `home`, and write it if it changed. It is a note
/// for the screen: that it could not be written fails nothing.
fn note(home: &Path, change: impl FnOnce(&mut Access)) {
    let was = Access::load(home);
    let mut now = was.clone();
    change(&mut now);
    if now != was
        && let Err(e) = now.save(home)
    {
        limen_proto::say!("[registry] what is known of the workspaces was not kept: {e:#}");
    }
}

/// The user chose the workspace `id`: what it is called is remembered,
/// for the day a module is installed under it and it is no longer listed.
pub fn remember(home: &Path, id: &str, slug: &str, name: &str) {
    note(home, |access| {
        let known = access.workspaces.entry(id.to_string()).or_default();
        known.slug = slug.to_string();
        known.name = name.to_string();
    });
}

/// The website listed the user's workspaces. Each that modules are
/// installed under is on the list or is not: that is whether access to it
/// ended. `current`: the workspace Limen works in, by its id — its name is
/// kept though nothing is installed under it yet. The rest are forgotten.
pub fn listed(home: &Path, list: &[Workspace], current: Option<&str>) {
    let installed = with_modules(home);
    note(home, |access| {
        let mut kept = BTreeMap::new();
        for id in installed.iter().map(String::as_str).chain(current) {
            let mut known = access.workspaces.get(id).cloned().unwrap_or_default();
            match list.iter().find(|w| w.id == id) {
                Some(now) => {
                    known.slug = now.slug.clone();
                    known.name = now.name.clone();
                    known.ended = false;
                }
                // Not the user's any more. One with nothing installed
                // under it is not something to keep a mark of.
                None if installed.contains(id) => known.ended = true,
                None => continue,
            }
            kept.insert(id.to_string(), known);
        }
        access.workspaces = kept;
    });
}

impl Registry {
    /// What the website answered a member of the workspace this registry
    /// works in. "No such workspace for you" is access ended; an answer
    /// is access; anything else — an outage, a sign-in that was not taken
    /// — says nothing of it.
    pub fn heard<T>(&self, answer: &Result<T, MemberError>) {
        let Some(id) = self.workspace() else {
            return;
        };
        let ended = match answer {
            Ok(_) | Err(MemberError::Web(crate::WebError::Missing { .. })) => false,
            Err(MemberError::AccessEnded) => true,
            Err(_) => return,
        };
        // Nothing installed under it: nothing to mark.
        if ended && !with_modules(self.home()).contains(id) {
            return;
        }
        note(self.home(), |access| match access.workspaces.get_mut(id) {
            Some(known) => known.ended = ended,
            None if ended => {
                access.workspaces.entry(id.to_string()).or_default().ended = true;
            }
            None => {}
        });
    }

    /// Whether the workspace this registry works in is shown the module
    /// `module` — the version of it that is installed, or a newer one —
    /// as the website just said.
    pub(crate) fn heard_shown(&self, module: &str, shown: bool) {
        let Some(id) = self.workspace() else {
            return;
        };
        note(self.home(), |access| match shown {
            true => {
                if let Some(known) = access.workspaces.get_mut(id) {
                    known.not_shown.remove(module);
                }
            }
            false => {
                let known = access.workspaces.entry(id.to_string()).or_default();
                known.not_shown.insert(module.to_string());
            }
        });
    }

    /// The website listed the user's workspaces: see [`listed`].
    pub fn heard_workspaces(&self, list: &[Workspace]) {
        listed(self.home(), list, self.workspace());
    }

    /// Whether the organization that published `entry` no longer
    /// exists, by the list of modules the website gave last: it says so
    /// of every module of theirs. Nobody is asked. Never so of the
    /// team's module, of the user's own, or with no list on the disk.
    pub fn publisher_gone(&self, entry: &LockEntry) -> bool {
        use crate::lockfile::LockOwner;
        use crate::website::Owner;
        let Some(theirs) = entry.organization() else {
            return false;
        };
        let known = match &entry.owner {
            Some(LockOwner::Workspace { id, .. }) => id.as_str(),
            _ => "",
        };
        crate::website::remembered_catalogue()
            .iter()
            .any(|listed| match &listed.owner {
                Owner::Workspace { id, slug, gone, .. } => {
                    *gone && (*slug == theirs || (!known.is_empty() && id == known))
                }
                _ => false,
            })
    }

    /// The page of `entry` on the website, where it is reported: of an
    /// organization's module whose version here is one anybody is shown.
    /// Not of the team's or the user's own, and not of a version that is
    /// this workspace's own — that has no page for anybody.
    pub fn report_page(&self, entry: &LockEntry) -> Option<String> {
        let slug = entry.organization()?;
        let own = self
            .workspace()
            .is_some_and(|id| entry.active_in.contains_key(id));
        (!own)
            .then(|| crate::website::module_page(&slug, &entry.name))
            .flatten()
    }

    /// Why the version of `entry` that runs here is not updated: its
    /// publisher no longer exists; or it came through the workspace this
    /// registry goes by, and the user's access to it ended in one of the
    /// three ways. `None`: it is updated as any module — or it was
    /// revoked, which is said in its own words.
    ///
    /// Nobody is asked: it is what the website last said, and whether
    /// somebody is signed in.
    pub fn not_updated(&self, entry: &LockEntry) -> Option<NotUpdated> {
        entry.organization()?;
        if self.revoked(entry).is_some() {
            return None;
        }
        if self.publisher_gone(entry) {
            return Some(NotUpdated::PublisherGone);
        }
        let id = self.workspace()?;
        if !entry.active_in.contains_key(id) {
            return None;
        }
        if !self.who().is_some_and(|who| who.signed_in()) {
            return Some(NotUpdated::SignedOut);
        }
        let access = Access::load(self.home());
        if access.ended(id) {
            return Some(NotUpdated::NoAccess);
        }
        access
            .not_shown(id, &entry.id())
            .then_some(NotUpdated::Withdrawn)
    }

    /// The workspaces that modules are installed under, as they are
    /// remembered: for the switcher, which keeps one the website no
    /// longer lists. One whose name was never heard goes by its id.
    pub fn remembered_workspaces(&self) -> Vec<Remembered> {
        let access = Access::load(self.home());
        with_modules(self.home())
            .into_iter()
            .map(|id| {
                let known = access.workspaces.get(&id).cloned().unwrap_or_default();
                Remembered {
                    slug: match known.slug.is_empty() {
                        true => id.clone(),
                        false => known.slug,
                    },
                    name: match known.name.is_empty() {
                        true => id.clone(),
                        false => known.name,
                    },
                    ended: known.ended,
                    id,
                }
            })
            .collect()
    }
}
