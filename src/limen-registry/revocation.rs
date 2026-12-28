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
use crate::migrate::version_dir;
use crate::organizations::fingerprint;
use crate::revoked::{Choice, KEY_COMPROMISED, REVOKED, Revocations, Revoked};
use crate::website::{self, KeyList, Owner, Revocation, Wait};

/// The list anybody is shown, as [`Revoked::from`] names it.
pub const PUBLIC: &str = "public";

/// What one check found.
#[derive(Debug, Default)]
pub struct Checked {
    /// The installed versions it found revoked that were not known to be:
    /// from now on they are installed and not loaded.
    pub new: Vec<Revoked>,
    /// The revocations that were undone: the lists each version was on
    /// were read, and none has it any more. One the user had not turned
    /// off themselves runs again; one they had is offered again
    /// ([`Revoked::undone`]) — it is not turned on by itself.
    pub undone: Vec<Revoked>,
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
    /// Whether the list `from` was read this time.
    fn read(&self, from: &str) -> bool {
        match from.strip_prefix("keys:") {
            Some(id) => self.keys.contains_key(id),
            None => self.versions.contains_key(from),
        }
    }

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
///
/// The team's module is the team's however it came here: from the
/// website, or by an older Limen from one of the team's repositories.
fn same_owner(entry: &LockEntry, listed: &Owner) -> bool {
    match (&entry.owner, listed) {
        (Some(LockOwner::Team), Owner::Team) => true,
        (None, Owner::Team) => {
            entry.source == crate::lockfile::GIT && crate::release::is_team_repo(&entry.repo)
        }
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
        // What the lists name this time, of what is installed.
        let mut named: Vec<(String, String)> = Vec::new();
        for entry in &lock.modules {
            for installed in &entry.installed {
                let found = lists.of(entry, installed);
                let Some((_, said)) = found.first() else {
                    continue;
                };
                named.push((said.module.clone(), said.version.clone()));
                let from: Vec<String> = found.iter().map(|(from, _)| from.clone()).collect();
                match record.of_mut(&said.module, &said.version) {
                    Some(known) => {
                        // Revoked again after it was undone: it is that.
                        known.undone = false;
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
        // Undone: a version on record that no list names any more — and
        // only when every list it was on was read this time. A list that
        // was not read says nothing: not that a version was revoked, and
        // not that it no longer is.
        record.revoked.retain_mut(|known| {
            let entry = lock.modules.iter().find(|m| {
                m.id() == known.module && m.installed.iter().any(|i| i.version == known.version)
            });
            // No longer installed: nothing to say of it.
            let Some(entry) = entry else {
                return false;
            };
            if named.contains(&(known.module.clone(), known.version.clone())) || known.undone {
                return true;
            }
            if known.from.is_empty() || !known.from.iter().all(|from| lists.read(from)) {
                return true;
            }
            let runs = !places_running(entry, &known.version).is_empty();
            match known.choice {
                // The user turned it off, and it is still off somewhere:
                // offered again, not turned on.
                Some(Choice::Wait | Choice::RollBack) if runs => {
                    known.undone = true;
                    checked.undone.push(known.clone());
                    true
                }
                // Never answered about, kept, or run nowhere any more:
                // the mark goes, and what was stopped runs again.
                _ => {
                    checked.undone.push(known.clone());
                    false
                }
            }
        });
        record.not_read = lists
            .not_read
            .iter()
            .map(|(from, _)| from.clone())
            .collect();
        if record != before {
            record.save(self.home())?;
        }
        checked.asked = lists.asked;
        checked.not_read = lists.not_read;
        Ok(checked)
    }
}

/// A place a version runs in: a workspace that has a version of its own
/// of the module, by its id — or `None`, the version that is the same
/// everywhere, which is what runs with no workspace and in every
/// workspace that has none of its own.
pub type Place = Option<String>;

/// What the user is asked to choose between for a revoked version.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Answer {
    /// It goes on running, marked as revoked.
    Keep,
    /// It stays installed and is not loaded, until a newer version that
    /// is not revoked is installed.
    Wait,
    /// The module is removed from the places that run this version.
    Remove,
    /// Each place that runs it goes back to the newest earlier version it
    /// may have that is not revoked.
    RollBack,
}

/// The version rolling back would bring to a place.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RollBackTo {
    pub version: String,
    /// It is kept on the disk; else it is downloaded.
    pub on_disk: bool,
}

/// A revoked version that is installed, as the user is told of it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RevokedShown {
    pub revoked: Revoked,
    /// Every place that runs it.
    pub runs_in: Vec<Place>,
    /// Whether the place this registry goes by is one of them.
    pub here: bool,
    /// What rolling back would bring here; `None` when here does not run
    /// it, and when there is nothing to roll back to.
    pub roll_back: Option<RollBackTo>,
    /// The modules that run here and need this one, by what they go by.
    pub needed_by: Vec<String>,
}

/// What an answer did.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Answered {
    /// The places rolled back, each with the version it runs now.
    pub rolled_back: Vec<(Place, String)>,
    /// The places that still have the revoked version, not loaded: there
    /// was nothing for them to roll back to.
    pub left: Vec<Place>,
    /// The places the module was removed from.
    pub removed_from: Vec<Place>,
    /// Nothing of the module runs anywhere any more: it was removed
    /// whole, as any module is removed.
    pub removed: bool,
    /// The version is still on record as revoked. Not so after it was
    /// removed, and after one that is no longer revoked was turned on.
    pub revoked: bool,
    /// The answer this one replaced: a later answer replaces an earlier
    /// one. `None` when the version had not been answered about.
    pub was: Option<Choice>,
    /// Rolled back here to a version kept on the disk, and the website
    /// offers a newer earlier one that is not revoked: that version,
    /// which an update brings.
    pub newer_with_update: Option<String>,
}

/// The places of `entry` that run `version`.
fn places_running(entry: &LockEntry, version: &str) -> Vec<Place> {
    let mut places: Vec<Place> = Vec::new();
    if entry.active.as_deref() == Some(version) {
        places.push(None);
    }
    places.extend(
        entry
            .active_in
            .iter()
            .filter(|(_, v)| v.as_str() == version)
            .map(|(id, _)| Some(id.clone())),
    );
    places
}

/// The place of `entry` that the workspace `workspace` goes by.
fn place_of(entry: &LockEntry, workspace: Option<&str>) -> Place {
    workspace
        .filter(|id| entry.active_in.contains_key(*id))
        .map(str::to_string)
}

impl Registry {
    /// The newest version of `entry` earlier than `version` that is kept
    /// on the disk, is not revoked itself, and is one the place may have:
    /// a private version is of the workspaces it came through, and of no
    /// other, whatever is on this disk.
    fn earlier_on_disk(
        &self,
        entry: &LockEntry,
        version: &str,
        place: &Place,
        record: &Revocations,
    ) -> Option<String> {
        let id = entry.id();
        let mut earlier: Vec<&Installed> = entry
            .installed
            .iter()
            .filter(|i| limen_proto::is_newer(version, &i.version))
            .filter(|i| i.may_run_in(place.as_deref()))
            .filter(|i| record.of(&id, &i.version).is_none())
            .filter(|i| {
                version_dir(&self.modules_dir(), entry, &i.version)
                    .join("limen.toml")
                    .is_file()
            })
            .collect();
        earlier.sort_by(|a, b| match limen_proto::is_newer(&a.version, &b.version) {
            true => std::cmp::Ordering::Less,
            false => std::cmp::Ordering::Greater,
        });
        earlier.first().map(|i| i.version.clone())
    }

    /// The newest version of `entry` earlier than `version` that the
    /// website offers here — to the members of this workspace, or to
    /// anybody — for this Limen, and that is not known to be revoked.
    /// `None` when there is none, and when the website does not say.
    pub(crate) fn earlier_offered(
        &self,
        entry: &LockEntry,
        version: &str,
        wait: Wait,
    ) -> Option<String> {
        let offered = match entry.organization() {
            Some(slug) => self.shown_of(&slug, &entry.name).ok()??,
            None => website::module(website::TEAM_SLUG, &entry.name, wait).ok()?,
        };
        let record = Revocations::load(self.home()).ok()?;
        let id = entry.id();
        let mut earlier: Vec<&str> = offered
            .versions
            .iter()
            .filter(|v| limen_proto::is_newer(version, &v.version))
            .filter(|v| limen_proto::needs_another_limen(v.limen.as_deref()).is_none())
            .filter(|v| record.of(&id, &v.version).is_none())
            .map(|v| v.version.as_str())
            .collect();
        earlier.sort_by(|a, b| match limen_proto::is_newer(a, b) {
            true => std::cmp::Ordering::Less,
            false => std::cmp::Ordering::Greater,
        });
        earlier.first().map(|v| v.to_string())
    }

    /// The revoked versions that are installed, as the user is told of
    /// them: where each runs, and what there is to roll back to here.
    /// `ask`: when nothing earlier is on the disk, ask the website what
    /// it offers; else only what is on the disk is known.
    pub fn revoked_shown(&self, ask: bool) -> Result<Vec<RevokedShown>> {
        let lock = Lockfile::load(&self.lock_path())?;
        let record = Revocations::load(self.home())?;
        let here = self.here().ok();
        let mut shown = Vec::new();
        for revoked in &record.revoked {
            let Some(entry) = lock.modules.iter().find(|m| {
                m.id() == revoked.module && m.installed.iter().any(|i| i.version == revoked.version)
            }) else {
                continue;
            };
            let runs_in = places_running(entry, &revoked.version);
            let place = place_of(entry, self.workspace());
            let is_here = runs_in.contains(&place);
            let roll_back = match is_here {
                false => None,
                true => self
                    .earlier_on_disk(entry, &revoked.version, &place, &record)
                    .map(|version| RollBackTo {
                        version,
                        on_disk: true,
                    })
                    .or_else(|| {
                        let version =
                            ask.then(|| self.earlier_offered(entry, &revoked.version, Wait::No))??;
                        Some(RollBackTo {
                            version,
                            on_disk: false,
                        })
                    }),
            };
            let mut needed_by: Vec<String> = here
                .iter()
                .flat_map(|here| here.needed_by(&revoked.module))
                .collect();
            needed_by.sort();
            needed_by.dedup();
            shown.push(RevokedShown {
                revoked: revoked.clone(),
                runs_in,
                here: is_here,
                roll_back,
                needed_by,
            });
        }
        Ok(shown)
    }

    /// The user's answer about the revoked version `version` of the
    /// module that goes by `module`. One answer, for every place that
    /// runs it:
    ///
    /// - [`Answer::Keep`], [`Answer::Wait`]: remembered for that version.
    /// - [`Answer::Remove`]: the module is removed from the places that
    ///   run it. A place that runs another version keeps the module, and
    ///   with it its approval and its data; when nothing of it runs
    ///   anywhere it is removed whole.
    /// - [`Answer::RollBack`]: each place goes back to the newest earlier
    ///   version it may have that is not revoked and is kept on the disk;
    ///   only with none there is the newest earlier one downloaded, for
    ///   the place this registry goes by. A place with nothing to go back
    ///   to keeps the version, not loaded, and is rolled back by
    ///   answering again when Limen works there.
    ///
    /// A later answer replaces an earlier one: after "keep" or "wait" all
    /// four are open still, and [`Answered::was`] says what was replaced.
    /// One that cannot be applied — rolling back, with nothing to go back
    /// to anywhere — is an error, and the earlier answer stands.
    pub fn answer_revoked(&self, module: &str, version: &str, answer: Answer) -> Result<Answered> {
        let (held, mut lock) = self.lock_to_change()?;
        let mut record = Revocations::load(self.home())?;
        if record.of(module, version).is_none() {
            anyhow::bail!("{module} {version} is not a version that was revoked");
        }
        let Some(at) = lock
            .modules
            .iter()
            .position(|m| m.id() == module && m.installed.iter().any(|i| i.version == version))
        else {
            anyhow::bail!("{module} {version} is not installed");
        };
        let was = record.of(module, version).and_then(|known| known.choice);
        let mut answered = Answered {
            was,
            ..Default::default()
        };
        let places = places_running(&lock.modules[at], version);
        match answer {
            // No longer revoked, and offered again: "keep" turns it on,
            // and there is nothing left to mark.
            Answer::Keep if record.of(module, version).is_some_and(|known| known.undone) => {
                record.forget(module, version);
                record.save(self.home())?;
            }
            Answer::Keep | Answer::Wait => {
                if let Some(known) = record.of_mut(module, version)
                    && !known.undone
                {
                    known.choice = Some(match answer {
                        Answer::Keep => Choice::Keep,
                        _ => Choice::Wait,
                    });
                }
                record.save(self.home())?;
            }
            Answer::Remove => {
                let entry = &mut lock.modules[at];
                if entry.active.as_deref() == Some(version) {
                    entry.active = None;
                }
                entry.active_in.retain(|_, v| v != version);
                answered.removed_from = places;
                let full_name = entry.full_name();
                if entry.in_use().is_empty() {
                    // Nothing of it runs anywhere: an ordinary removal.
                    drop(held);
                    self.remove(&full_name)?;
                    answered.removed = true;
                } else {
                    // Another place runs another version: the module
                    // stays, less the version nobody runs any more.
                    let gone = version_dir(&self.modules_dir(), entry, version);
                    entry.installed.retain(|i| i.version != version);
                    lock.save(&self.lock_path())?;
                    let _ = std::fs::remove_dir_all(gone);
                }
                record.forget(module, version);
                record.save(self.home())?;
            }
            Answer::RollBack => {
                let here = place_of(&lock.modules[at], self.workspace());
                for place in places {
                    let entry = &mut lock.modules[at];
                    match self.earlier_on_disk(entry, version, &place, &record) {
                        Some(to) => {
                            match &place {
                                None => entry.active = Some(to.clone()),
                                // The version that is the same everywhere
                                // is this workspace's again.
                                Some(id) if entry.active.as_deref() == Some(to.as_str()) => {
                                    entry.active_in.remove(id);
                                }
                                Some(id) => {
                                    entry.active_in.insert(id.clone(), to.clone());
                                }
                            }
                            answered.rolled_back.push((place, to));
                        }
                        None => answered.left.push(place),
                    }
                }
                lock.save(&self.lock_path())?;
                if let Some(known) = record.of_mut(module, version) {
                    known.choice = Some(Choice::RollBack);
                }
                record.save(self.home())?;
                drop(held);
                let entry = lock.modules[at].clone();
                // Nothing on the disk for the place Limen works in: the
                // earlier version is downloaded, for this place alone.
                let mut downloaded = Ok(());
                if answered.left.contains(&here)
                    && let Some(to) = self.earlier_offered(&entry, version, Wait::Yes)
                {
                    downloaded = self.add(&format!("{module}@{to}")).map(|_| ());
                    if downloaded.is_ok() {
                        answered.rolled_back.push((here, to));
                        // As the lockfile has it now: a version that is
                        // the same everywhere is every place's.
                        let lock = Lockfile::load(&self.lock_path())?;
                        answered.left = lock
                            .modules
                            .iter()
                            .find(|m| m.id() == module)
                            .map(|m| places_running(m, version))
                            .unwrap_or_default();
                    }
                } else if let Some((_, to)) = answered
                    .rolled_back
                    .iter()
                    .find(|(place, _)| *place == here)
                {
                    // It went back to what the disk had. A newer earlier
                    // version the website offers is not fetched for that:
                    // it is named, and an update brings it.
                    answered.newer_with_update = self
                        .earlier_offered(&entry, version, Wait::No)
                        .filter(|offered| limen_proto::is_newer(offered, to));
                }
                // In place of "keep" or "wait", and nothing went back
                // anywhere: that answer cannot be applied, and the one
                // there was stands.
                if answered.rolled_back.is_empty()
                    && let Some(before) = was.filter(|was| *was != Choice::RollBack)
                {
                    let mut record = Revocations::load(self.home())?;
                    if let Some(known) = record.of_mut(module, version) {
                        known.choice = Some(before);
                    }
                    record.save(self.home())?;
                    downloaded?;
                    anyhow::bail!(
                        "{module} {version} was not rolled back: there is no earlier version \
                         to go back to. The answer stays as it was"
                    );
                }
                downloaded?;
            }
        }
        answered.revoked = Revocations::load(self.home())?
            .of(module, version)
            .is_some_and(|known| !known.undone);
        Ok(answered)
    }
}
