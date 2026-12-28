//! `limen.lock` in Limen's home — the record of what is installed.
//!
//! # The format, and the Limen before it
//!
//! This is format 3. An entry is a module by its owner and its name: where
//! it came from (`source`), whose it is (`owner`), the versions that are on
//! the disk (`installed`, each with its digest and who signed it) and which
//! of them runs (`active`, and `active_in` for a workspace). The owner is
//! also the directory it is kept in ([`LockEntry::owner_dir`]):
//! `modules/<owner>/<name>/<version>/`.
//!
//! Format 2 was the same entries with the modules in `modules/<name>/<version>/`.
//! No released Limen wrote it; a home that has it is moved like 0.36.0's.
//!
//! Limen 0.36.0 wrote format 1: one version an entry, with `version`,
//! `reference` and `digest` on the entry itself, all three required. It does
//! not look at the file's `version`, it drops what it does not know, and it
//! writes the file back as version 1. So an entry here must never carry
//! those three fields: 0.36.0 then stops at "parsing limen.lock" before it
//! touches anything, where a file it could read it would rewrite without the
//! owner and the versions.
//!
//! The same holds from here on: **this Limen drops fields it does not know
//! when it writes the file back.** A field added later whose loss would
//! matter must raise [`FORMAT`]; a Limen that does not know the new number
//! refuses the file (see [`Lockfile::parse`]) and changes nothing.
//!
//! # One writer at a time
//!
//! Everything that writes the file — an install, an update, a removal, the
//! move to this format — holds [`hold`]'s lock while it does, and reads the
//! file again once it has it.

use std::collections::BTreeMap;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};

/// The format this Limen writes, and the highest it reads.
pub const FORMAT: u32 = 3;

/// The directory of the team's modules, and the owner in their full name.
pub const TEAM_DIR: &str = crate::website::TEAM_SLUG;
/// The directory of what an older Limen installed from other people's
/// repositories.
pub const GITHUB_DIR: &str = "github";
/// The directory of the user's own modules: copies of a local path, and
/// what they put there by hand. No version directory in it.
pub const LOCAL_DIR: &str = "local";

/// `source`: from the Limen website.
pub const WEBSITE: &str = "website";
/// `source`: a copy of a local directory, the developer's own.
pub const PATH: &str = "path";
/// `source`: from a repository, by a Limen that still installed from them.
/// Read, and kept; never written for a new install.
pub const GIT: &str = "git";

/// Whose a module is.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "lowercase")]
pub enum LockOwner {
    /// The Barracuda team.
    Team,
    /// A workspace. It is its `id`; the slug is for showing, and for the
    /// check of a module's name.
    Workspace {
        id: String,
        #[serde(default, skip_serializing_if = "String::is_empty")]
        slug: String,
    },
}

/// One version of a module that is on the disk.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Installed {
    pub version: String,
    /// `sha256:<hex>` of the installed tree.
    pub digest: String,
    /// Which of the team's keys signed it ("CRC-BARRACUDA"); empty when none
    /// did — unsigned, a stranger's, or a local path.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub signed_by: String,
    /// That key's fingerprint. Empty with no signature, and for a version
    /// installed before it was kept.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub fingerprint: String,
    /// The commit it was built from, short; empty when not known.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub commit: String,
    /// The tag or branch it was taken from; empty for a local path.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub branch: String,
    /// A private version: the workspaces whose members were given it, by
    /// id — the ones it was installed through here. It is not a version
    /// of any other workspace, though its files are on this disk. Empty
    /// for a version anybody may have: the team's, a public one, the
    /// user's own.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub only_in: Vec<String>,
}

impl Installed {
    /// Whether this version is one the place `workspace` may have (`None`:
    /// no workspace): any place for a version anybody may have, and for a
    /// private one the workspaces it came through.
    pub fn may_run_in(&self, workspace: Option<&str>) -> bool {
        self.only_in.is_empty() || workspace.is_some_and(|id| self.only_in.iter().any(|w| w == id))
    }
}

/// One installed module.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LockEntry {
    pub name: String,
    /// [`WEBSITE`], [`PATH`] or [`GIT`].
    pub source: String,
    /// [`GIT`]: the repository it was installed from.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub repo: String,
    /// [`PATH`]: the directory it was copied from.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub path: String,
    /// The version that runs where no workspace says otherwise.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub active: Option<String>,
    /// [`WEBSITE`]: whose it is.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub owner: Option<LockOwner>,
    /// The version that runs in a workspace, by the workspace's id.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub active_in: BTreeMap<String, String>,
    /// The versions on the disk.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub installed: Vec<Installed>,
}

impl LockEntry {
    /// The version that runs: the workspace's choice, else the one for no
    /// workspace, else none — the module is not loaded there.
    pub fn active_version(&self, workspace: Option<&str>) -> Option<&str> {
        workspace
            .and_then(|id| self.active_in.get(id))
            .or(self.active.as_ref())
            .map(String::as_str)
    }

    /// What is on the disk of the version that runs in `workspace` —
    /// `None`: with no workspace.
    pub fn runs_in(&self, workspace: Option<&str>) -> Option<&Installed> {
        let active = self.active_version(workspace)?;
        self.installed.iter().find(|i| i.version == active)
    }

    /// The version that runs in `workspace`; empty when none does there.
    pub fn version_in(&self, workspace: Option<&str>) -> &str {
        self.active_version(workspace).unwrap_or_default()
    }

    /// Every version that runs somewhere: with no workspace, or in one.
    pub fn in_use(&self) -> Vec<&str> {
        let mut all: Vec<&str> = self
            .active
            .iter()
            .chain(self.active_in.values())
            .map(String::as_str)
            .collect();
        all.sort();
        all.dedup();
        all
    }

    /// This entry — one version, just put in place — as it takes the
    /// place of `held`, the entry of the same module as it was.
    ///
    /// What `held` has of other versions is kept on record where it is
    /// needed: a version that runs somewhere, and the one this install
    /// took the place of here (`workspace`: where "here" is), for going
    /// back to. Any older one that runs nowhere is let go of — the caller
    /// deletes what is no longer on record. Installing the same version
    /// again lets go of nothing.
    ///
    /// `here_only`: the version is the workspace's own — a private one —
    /// and runs there only; what runs elsewhere is as it was. Otherwise
    /// it is the same everywhere, and the workspace has no version of its
    /// own any more.
    pub fn after(
        mut self,
        held: Option<&LockEntry>,
        workspace: Option<&str>,
        here_only: bool,
    ) -> LockEntry {
        let new = self.version().to_string();
        // Whose the new version is: a private one is of the workspaces it
        // came through, this one now among them; any other is anybody's.
        let through: Vec<String> = match (here_only, workspace) {
            (true, Some(id)) => {
                let was = held.and_then(|held| held.installed.iter().find(|i| i.version == new));
                match was {
                    // On record as anybody's: it stays that.
                    Some(was) if was.only_in.is_empty() => Vec::new(),
                    Some(was) if was.only_in.iter().any(|w| w == id) => was.only_in.clone(),
                    Some(was) => {
                        let mut through = was.only_in.clone();
                        through.push(id.to_string());
                        through
                    }
                    None => vec![id.to_string()],
                }
            }
            _ => Vec::new(),
        };
        for installed in &mut self.installed {
            installed.only_in = through.clone();
        }
        let replaced = held
            .and_then(|held| held.active_version(workspace))
            .filter(|was| *was != new)
            .map(str::to_string);
        self.active_in = held.map(|held| held.active_in.clone()).unwrap_or_default();
        match workspace {
            Some(id) if here_only => {
                self.active = held.and_then(|held| held.active.clone());
                self.active_in.insert(id.to_string(), new.clone());
            }
            Some(id) => {
                self.active_in.remove(id);
            }
            None => {}
        }
        let held: &[Installed] = held
            .map(|held| held.installed.as_slice())
            .unwrap_or_default();
        let needed: Vec<String> = self.in_use().into_iter().map(str::to_string).collect();
        let mut installed: Vec<Installed> = held
            .iter()
            .filter(|i| i.version != new)
            .filter(|i| match &replaced {
                Some(replaced) => needed.contains(&i.version) || &i.version == replaced,
                None => true,
            })
            .cloned()
            .collect();
        installed.append(&mut self.installed);
        self.installed = installed;
        self
    }

    /// `version`, a workspace's own until now, is anybody's: it is no
    /// longer tied to the workspaces it came through. Where nothing newer
    /// runs with no workspace, it is the version there — and so in every
    /// workspace that ran it, which has no version of its own any more.
    /// A workspace that runs another version of its own keeps that.
    /// Whether anything changed.
    pub fn made_public(&mut self, version: &str) -> bool {
        let Some(installed) = self
            .installed
            .iter_mut()
            .find(|i| i.version == version && !i.only_in.is_empty())
        else {
            return false;
        };
        installed.only_in.clear();
        let newer_runs = self
            .active
            .as_deref()
            .is_some_and(|runs| limen_proto::is_newer(runs, version));
        if !newer_runs {
            self.active = Some(version.to_string());
            self.active_in.retain(|_, runs| runs != version);
        }
        true
    }

    /// What is on the disk of the version that runs with no workspace.
    pub fn current(&self) -> Option<&Installed> {
        let active = self.active.as_deref()?;
        self.installed.iter().find(|i| i.version == active)
    }

    /// The version that runs with no workspace; empty when none does.
    pub fn version(&self) -> &str {
        self.active.as_deref().unwrap_or_default()
    }

    /// The digest of that version; empty when none runs.
    pub fn digest(&self) -> &str {
        self.current()
            .map(|i| i.digest.as_str())
            .unwrap_or_default()
    }

    /// Who signed that version; empty when nobody the team knows did.
    pub fn signed_by(&self) -> &str {
        self.current()
            .map(|i| i.signed_by.as_str())
            .unwrap_or_default()
    }

    /// The tag or branch that version was taken from; empty when not known.
    pub fn branch(&self) -> &str {
        self.current()
            .map(|i| i.branch.as_str())
            .unwrap_or_default()
    }

    /// The commit that version was built from, short; empty when not known.
    pub fn commit(&self) -> &str {
        self.current()
            .map(|i| i.commit.as_str())
            .unwrap_or_default()
    }

    /// Whose it is, as a directory of `modules/` and as the first half of
    /// its full name. By the entry, never by the module's name: the team's
    /// — the website's, or an older Limen's install from one of the team's
    /// repositories — is `barracuda`; anybody else's repository `github`; a
    /// local path `local`; a workspace's module its slug.
    pub fn owner_dir(&self) -> String {
        match (self.source.as_str(), &self.owner) {
            (PATH, _) => LOCAL_DIR.to_string(),
            (GIT, _) if crate::release::is_team_repo(&self.repo) => TEAM_DIR.to_string(),
            (GIT, _) => GITHUB_DIR.to_string(),
            (_, Some(LockOwner::Workspace { slug, .. })) if !slug.is_empty() => slug.clone(),
            _ => TEAM_DIR.to_string(),
        }
    }

    /// What the module is called in full: `barracuda/sysinfo`.
    pub fn full_name(&self) -> String {
        format!("{}/{}", self.owner_dir(), self.name)
    }

    /// The organization whose module this is — its slug, the first half of
    /// the full name. `None` for the team's module, the user's own copy and
    /// one an older Limen installed from a repository.
    pub fn organization(&self) -> Option<String> {
        let owner = self.owner_dir();
        (!matches!(owner.as_str(), LOCAL_DIR | TEAM_DIR | GITHUB_DIR)).then_some(owner)
    }

    /// What the module goes by in Limen, and what everything of its own is
    /// kept under: its secrets in the vault, its data, its approval.
    ///
    /// The team's module, the user's own and one from a repository go by
    /// the name alone, as they always did: nothing of theirs has to be
    /// moved. An organization's goes by owner and name, `org1/sysinfo`, so
    /// that it shares nothing with the team's `sysinfo`.
    pub fn id(&self) -> String {
        match self.organization() {
            Some(owner) => format!("{owner}/{}", self.name),
            None => self.name.clone(),
        }
    }

    /// Whether `given`, as a command was given it, names this module: its
    /// full name (`barracuda/sysinfo`, `org1/sysinfo`), or — for the team's
    /// module, the user's own copy and one from a repository — the name
    /// alone. A name alone is never an organization's module.
    pub fn called(&self, given: &str) -> bool {
        given == self.full_name() || given == self.id()
    }

    /// Which of several modules with one name runs: the lower, the sooner.
    /// The user's own first; then the team's.
    pub(crate) fn rank(&self) -> u8 {
        match self.owner_dir().as_str() {
            LOCAL_DIR => 0,
            TEAM_DIR => 2,
            _ => 3,
        }
    }

    /// Where it came from, to be shown: the team, a repository, a directory.
    pub fn origin(&self) -> String {
        match (self.source.as_str(), &self.owner) {
            (PATH, _) => self.path.clone(),
            (GIT, _) => self.repo.clone(),
            (_, Some(LockOwner::Workspace { id, slug })) if slug.is_empty() => {
                format!("the organization {id}")
            }
            (_, Some(LockOwner::Workspace { slug, .. })) => format!("the organization {slug}"),
            _ => "the Barracuda team".to_string(),
        }
    }

    /// Who the module's compartment in the vault belongs to: `team`, a
    /// workspace by its id, or — installed from a repository — the
    /// repository. `None` for a local copy, which neither claims secrets nor
    /// loses them. Compare two with [`same_owner`].
    pub fn vault_owner(&self) -> Option<String> {
        match (self.source.as_str(), &self.owner) {
            (PATH, _) => None,
            (GIT, _) => Some(self.repo.clone()),
            (_, Some(LockOwner::Workspace { id, .. })) => Some(format!("{WORKSPACE_OWNER}{id}")),
            (_, Some(LockOwner::Team)) => Some(TEAM_OWNER.to_string()),
            (_, None) => None,
        }
    }
}

/// What the module written as `given` goes by ([`LockEntry::id`]): the
/// team's, the user's own and a repository's by the name alone, whether
/// written `sysinfo` or `barracuda/sysinfo`; an organization's by owner and
/// name, `org1/sysinfo`, and never by less.
pub fn goes_by(given: &str) -> String {
    match given.split_once('/') {
        Some((LOCAL_DIR | TEAM_DIR | GITHUB_DIR, name)) => name.to_string(),
        _ => given.to_string(),
    }
}

/// [`LockEntry::vault_owner`] of the team's modules.
const TEAM_OWNER: &str = "team";
/// What [`LockEntry::vault_owner`] of a workspace's module begins with.
const WORKSPACE_OWNER: &str = "workspace:";

/// Whether the owner on record for a compartment (`recorded`) and the owner
/// of the module asking for it (`now`) are one.
///
/// A module of the team's used to be recorded by its repository, and is the
/// team's now: one of the team's repositories and `team` are the same owner,
/// whichever of the two is on record. Getting this wrong wipes the secrets a
/// user saved — see `Vault::claim`.
pub fn same_owner(recorded: &str, now: &str) -> bool {
    let repository = |owner: &str| owner != TEAM_OWNER && !owner.starts_with(WORKSPACE_OWNER);
    let teams = |owner: &str| repository(owner) && crate::release::is_team_repo(owner);
    recorded == now
        || (teams(recorded) && now == TEAM_OWNER)
        || (recorded == TEAM_OWNER && teams(now))
        // Two repositories: one, written two ways?
        || (repository(recorded) && repository(now) && crate::source::same_repository(recorded, now))
}

/// An entry of format 1, exactly as Limen 0.36.0 kept it.
#[derive(Deserialize)]
struct EntryBefore {
    name: String,
    version: String,
    source: String,
    reference: String,
    digest: String,
    #[serde(default)]
    branch: String,
    #[serde(default)]
    commit: String,
    #[serde(default)]
    signed_by: String,
}

#[derive(Deserialize)]
struct LockfileBefore {
    #[serde(default)]
    module: Vec<EntryBefore>,
}

impl From<EntryBefore> for LockEntry {
    fn from(old: EntryBefore) -> Self {
        // 0.36.0 took anything that was not `path` for a repository.
        let local = old.source == PATH;
        LockEntry {
            name: old.name,
            source: if local { PATH } else { GIT }.to_string(),
            repo: if local {
                String::new()
            } else {
                old.reference.clone()
            },
            path: if local { old.reference } else { String::new() },
            active: Some(old.version.clone()),
            owner: None,
            active_in: BTreeMap::new(),
            installed: vec![Installed {
                version: old.version,
                digest: old.digest,
                signed_by: old.signed_by,
                fingerprint: String::new(),
                commit: old.commit,
                branch: old.branch,
                only_in: Vec::new(),
            }],
        }
    }
}

/// The whole lockfile.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Lockfile {
    /// The format — [`FORMAT`] once written by this Limen.
    #[serde(default)]
    pub version: u32,
    #[serde(default, rename = "module")]
    pub modules: Vec<LockEntry>,
    /// The file is of an earlier format, read into this one's shape: the
    /// modules are still where that Limen kept them — `modules/<name>/` for
    /// 0.36.0 — and the file is not written until they are moved
    /// (`migrate.rs`).
    #[serde(skip)]
    pub unmigrated: bool,
}

impl Lockfile {
    pub fn load(path: &Path) -> Result<Self> {
        if !path.exists() {
            return Ok(Self::default());
        }
        let text =
            std::fs::read_to_string(path).with_context(|| format!("reading {}", path.display()))?;
        Self::parse(&text).with_context(|| format!("parsing {}", path.display()))
    }

    /// Read a lockfile of this format or of the one before.
    ///
    /// A file of a later format is refused: this Limen would drop what it
    /// does not know of it on the first write.
    pub fn parse(text: &str) -> Result<Self> {
        let raw: toml::Table = toml::from_str(text)?;
        let format = raw
            .get("version")
            .and_then(toml::Value::as_integer)
            .unwrap_or(0);
        if format > i64::from(FORMAT) {
            bail!(
                "it is of format {format}, written by a newer Limen; this one reads up to {FORMAT}. \
                 Update Limen. Nothing was changed"
            );
        }
        // Told by the entries and not by the number: 0.36.0 writes any file
        // back as version 1, one it found empty too.
        let before = |entry: &toml::Value| {
            entry.as_table().is_some_and(|e| {
                ["version", "reference", "digest"]
                    .iter()
                    .any(|k| e.contains_key(*k))
            })
        };
        let lock = if raw
            .get("module")
            .and_then(toml::Value::as_array)
            .is_some_and(|all| all.iter().any(before))
        {
            let old: LockfileBefore = toml::from_str(text)?;
            Lockfile {
                version: 1,
                modules: old.module.into_iter().map(LockEntry::from).collect(),
                unmigrated: true,
            }
        } else {
            let mut lock: Lockfile = toml::from_str(text)?;
            // Entries of this shape under an earlier number: the modules are
            // one directory a name, not yet one an owner.
            lock.unmigrated = !lock.modules.is_empty() && format != i64::from(FORMAT);
            lock
        };
        // A module's name is a directory's name under `modules/`, and so is
        // its owner. One that leads elsewhere is not read at all, so that no
        // code after this has a path to follow out of there.
        if let Some(odd) = lock
            .modules
            .iter()
            .find(|m| !one_component(&m.name) || !one_component(&m.owner_dir()))
        {
            bail!(
                "it has a module called {:?}, which is not a module's name; take that entry out by hand. \
                 Nothing was changed",
                odd.name
            );
        }
        Ok(lock)
    }

    /// Write the file whole: to a temporary file beside it, then renamed
    /// over it, so that it is never found half-written.
    pub fn save(&self, path: &Path) -> Result<()> {
        if self.unmigrated {
            bail!(
                "{} is of the old format: the modules have to be moved before it is written",
                path.display()
            );
        }
        let mut doc = self.clone();
        doc.version = FORMAT;
        doc.modules
            .sort_by(|a, b| (&a.name, a.owner_dir()).cmp(&(&b.name, b.owner_dir())));
        let text = toml::to_string_pretty(&doc)?;
        write_whole(path, text.as_bytes())
    }

    /// The module that runs as `name`: with several of that name — the
    /// team's and the user's own copy, say — the user's own, then the
    /// team's. Never an organization's: that one goes by its owner and
    /// name ([`Lockfile::by_id`]), and a name alone does not mean it.
    pub fn entry(&self, name: &str) -> Option<&LockEntry> {
        self.modules
            .iter()
            .filter(|m| m.name == name && m.organization().is_none())
            .min_by_key(|m| m.rank())
    }

    /// The module that goes by `id` ([`LockEntry::id`]): `org1/sysinfo` is
    /// that organization's and nobody else's; `sysinfo` is the one of that
    /// name that runs among the team's, the user's own and a repository's —
    /// never an organization's, whatever else is or is not installed.
    pub fn by_id(&self, id: &str) -> Option<&LockEntry> {
        self.modules
            .iter()
            .filter(|m| m.id() == id)
            .min_by_key(|m| m.rank())
    }

    /// The modules that a move from one workspace to another changes, by
    /// what each goes by: those whose version there is another, those
    /// that run in one of the two only. `None` is no workspace.
    pub fn changed_between(&self, from: Option<&str>, to: Option<&str>) -> Vec<String> {
        let mut changed: Vec<String> = self
            .modules
            .iter()
            .filter(|m| m.active_version(from) != m.active_version(to))
            .map(|m| m.id())
            .collect();
        changed.sort();
        changed.dedup();
        changed
    }

    /// Every module called `name`, whoever's.
    pub fn named<'a>(&'a self, name: &'a str) -> impl Iterator<Item = &'a LockEntry> {
        self.modules.iter().filter(move |m| m.name == name)
    }

    /// The module `owner/name`.
    pub fn exact(&self, owner: &str, name: &str) -> Option<&LockEntry> {
        self.modules
            .iter()
            .find(|m| m.name == name && m.owner_dir() == owner)
    }

    /// Insert the entry, or replace the one of the same owner and name.
    pub fn upsert(&mut self, entry: LockEntry) {
        let owner = entry.owner_dir();
        let same = |m: &LockEntry| m.name == entry.name && m.owner_dir() == owner;
        if let Some(existing) = self.modules.iter_mut().find(|m| same(m)) {
            *existing = entry;
        } else {
            self.modules.push(entry);
        }
    }

    /// Remove the entry of `owner/name`; returns whether it was present.
    pub fn remove(&mut self, owner: &str, name: &str) -> bool {
        let before = self.modules.len();
        self.modules
            .retain(|m| !(m.name == name && m.owner_dir() == owner));
        self.modules.len() != before
    }
}

/// Write `bytes` as the file at `path`: a temporary file in the same
/// directory, renamed into place.
pub(crate) fn write_whole(path: &Path, bytes: &[u8]) -> Result<()> {
    let dir = path.parent().unwrap_or_else(|| Path::new("."));
    std::fs::create_dir_all(dir).with_context(|| format!("creating {}", dir.display()))?;
    let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("file");
    let temporary = dir.join(format!(".{name}.{}.tmp", std::process::id()));
    let written = (|| -> std::io::Result<()> {
        let mut file = std::fs::File::create(&temporary)?;
        file.write_all(bytes)?;
        file.sync_all()?;
        drop(file);
        std::fs::rename(&temporary, path)
    })();
    if written.is_err() {
        let _ = std::fs::remove_file(&temporary);
    }
    written.with_context(|| format!("writing {}", path.display()))
}

/// Whether `name` is one name in a directory and nothing more: not empty,
/// not `.` or `..`, with no separator and no drive in it — on any system, so
/// that a lockfile reads the same everywhere. Looser than
/// [`crate::migrate::plain_name`]: an older Limen installed whatever name a
/// manifest gave, and such a module still has to be found where it is.
pub(crate) fn one_component(name: &str) -> bool {
    !matches!(name, "" | "." | "..") && !name.contains(['/', '\\', ':', '\0'])
}

/// How long [`hold`] waits for another Limen to finish, in milliseconds.
static WAIT_MS: AtomicU64 = AtomicU64::new(10_000);

/// Wait this long in [`hold`] (tests).
#[doc(hidden)]
pub fn set_lock_wait(wait: std::time::Duration) {
    WAIT_MS.store(wait.as_millis() as u64, Ordering::SeqCst);
}

/// The file [`hold`] locks, in Limen's home.
pub fn busy_path(home: &Path) -> PathBuf {
    home.join("limen.lock.busy")
}

/// Held while the lockfile and the modules' directories are being changed.
/// Let go when dropped — and by the operating system if the process dies,
/// so a crash leaves nothing to clear.
#[derive(Debug)]
pub struct Held {
    _file: Option<std::fs::File>,
}

/// Take the right to change what is installed in `home`. Another Limen that
/// has it is waited for, briefly; then it is an error that says so.
///
/// Read the lockfile again after this returns: what was read before may be
/// what the other one has just replaced.
pub fn hold(home: &Path) -> Result<Held> {
    hold_for(
        home,
        std::time::Duration::from_millis(WAIT_MS.load(Ordering::SeqCst)),
    )
}

/// [`hold`], waiting for another Limen this long and no longer.
pub(crate) fn hold_for(home: &Path, wait: std::time::Duration) -> Result<Held> {
    let path = busy_path(home);
    std::fs::create_dir_all(home).with_context(|| format!("creating {}", home.display()))?;
    let file = std::fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open(&path)
        // Somebody else's file — an administrator's Limen made it — can
        // still be locked: nothing is ever written to it.
        // That it is not there to be opened is not the reason it could
        // not be made: the first error is the one that is said.
        .or_else(|first| std::fs::File::open(&path).map_err(|_| first))
        .with_context(|| {
            format!(
                "Limen's folder {} cannot be written to (making {})",
                home.display(),
                path.file_name().unwrap_or_default().to_string_lossy()
            )
        })?;
    let until = std::time::Instant::now() + wait;
    loop {
        match file.try_lock() {
            Ok(()) => return Ok(Held { _file: Some(file) }),
            Err(std::fs::TryLockError::WouldBlock) if std::time::Instant::now() < until => {
                std::thread::sleep(std::time::Duration::from_millis(50));
            }
            Err(std::fs::TryLockError::WouldBlock) => bail!(
                "another Limen is installing, updating or removing modules here ({} is held): \
                 nothing was changed; try again when it has finished",
                path.display()
            ),
            // A file system that cannot lock: nothing to wait for.
            Err(std::fs::TryLockError::Error(e)) => {
                limen_proto::say!(
                    "[registry] {} cannot be locked ({e}); going on without",
                    path.display()
                );
                return Ok(Held { _file: None });
            }
        }
    }
}
