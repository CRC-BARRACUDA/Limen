//! Where a module is on the disk, and getting it there from where an older
//! Limen left it.
//!
//! In Limen's own `modules/` a module is kept by its owner, its name and
//! its version:
//!
//! ```text
//! barracuda/sysinfo/1.0.0/   the team's
//! github/foo/1.0.0/          an older Limen's install from somebody's repository
//! local/hello/               the user's own: no version directory
//! ```
//!
//! Which of them is the lockfile's to say ([`LockEntry::owner_dir`]), never
//! the module's name.
//!
//! Limen 0.36.0 keeps a module in `modules/<name>/` and one version of it in
//! the lockfile. The move is made once, before any module is loaded:
//!
//! 1. the old lockfile is copied to `limen.lock.v1`;
//! 2. each module on record is renamed to its place — its parents made
//!    first, and by way of `modules/.migrating-<name>` only when its place is
//!    inside the directory it is in now;
//! 3. the lockfile is written in the new format — last.
//!
//! Files are renamed, never copied or fetched: nothing is asked of the
//! network, and what a module keeps in its directory goes with it. Until
//! step 3 the lockfile is the old one, so a move that was cut short is seen
//! as not done and is taken up where it stopped; the loader finds a module
//! in any of the places it can be in meanwhile (see [`version_dir`]). A home
//! laid out as `modules/<name>/<version>/` — by a Limen that was never
//! released — is moved the same way.
//!
//! **And at every start**, a directory directly in `modules/` that is itself
//! a module and is not on record is the user's own, and is moved to
//! `local/` ([`adopt`]). Never anywhere else: `barracuda/` says who made
//! the module. One whose place is taken, a symbolic link, or a git checkout
//! is left, and still loads.
//!
//! The vault, the approvals and the modules' data are not touched: they hang
//! on a module's name, which does not change.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use anyhow::{Result, bail};

use crate::lockfile::{LOCAL_DIR, LockEntry, Lockfile, PATH, hold, write_whole};

/// What `modules/<name>` is called while it is being moved into itself.
pub const STAGING: &str = ".migrating-";

/// What a move did.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct Moved {
    /// The modules on record that were moved to their place, by full name.
    pub moved: Vec<String>,
    /// The user's own modules, found directly in `modules/` and moved to
    /// `local/`: by the directory's name.
    pub adopted: Vec<String>,
    /// Left where it was, and why: it works there, and stays recorded.
    pub left: Vec<(String, String)>,
    /// Could not be moved, and why. The lockfile was not written: the move
    /// is still to be done, and can be tried again.
    pub failed: Vec<(String, String)>,
}

/// How [`migrate`] went.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Migration {
    /// There was nothing to move.
    NotNeeded,
    /// Moved, and the lockfile is of the new format.
    Done(Moved),
    /// Some module could not be moved (`failed`). Nothing is lost and all of
    /// them still load; try again.
    Incomplete(Moved),
    /// There is a move to make, and Limen's home belongs to another user
    /// than the one running this: the files would change hands. Nothing
    /// was changed.
    NotOwner,
}

/// Whether Limen's `home` belongs to another user than the one this process
/// runs as — root over a user's home, say, by `sudo`. What it would write
/// there is then not the owner's, whose own Limen could not change it
/// afterwards. A home that is root's own, run by root, is not that.
///
/// Unix only. On Windows a renamed file keeps its access list and a new one
/// takes its directory's, so an elevated Limen leaves nothing the user
/// cannot change — and refusing there would never let the move happen where
/// Limen always runs elevated (UAC off, the built-in Administrator).
pub fn run_by_another(home: &Path) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        unsafe extern "C" {
            fn geteuid() -> u32;
        }
        // SAFETY: takes nothing, cannot fail.
        let me = unsafe { geteuid() };
        std::fs::metadata(home).is_ok_and(|home| home.uid() != me)
    }
    #[cfg(not(unix))]
    {
        let _ = home;
        false
    }
}

/// Whether `name` can be a directory's name as it is: a module's name or a
/// version, and nothing that leads elsewhere. Every name that Limen makes,
/// renames or deletes a directory by passes this first — whether the user
/// typed it, a manifest declared it or the lockfile holds it.
pub fn plain_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 100
        && !name.starts_with('.')
        && !name.ends_with('.')
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_' | '+'))
}

/// The directory of the module `entry`: `modules/<owner>/<name>`. Its
/// versions are in there — or, for the user's own, the module itself.
pub fn module_home(modules: &Path, entry: &LockEntry) -> PathBuf {
    modules.join(entry.owner_dir()).join(&entry.name)
}

fn is_module(dir: &Path) -> bool {
    dir.join("limen.toml").is_file()
}

/// Where `version` of the module `entry` is on the disk.
///
/// `modules/<owner>/<name>/<version>/`, or `modules/local/<name>/` for the
/// user's own — or, while it has not been moved there or could not be, the
/// place an older Limen kept it in: `modules/<name>/`, the place it is in
/// halfway through the move, `modules/<name>/<version>/`.
pub fn version_dir(modules: &Path, entry: &LockEntry, version: &str) -> PathBuf {
    let flat = modules.join(&entry.name);
    let home = module_home(modules, entry);
    if entry.source == PATH {
        return if !is_module(&home) && is_module(&flat) {
            flat
        } else {
            home
        };
    }
    if !plain_name(version) {
        // Not a directory's name: such a module was left in `flat`.
        return flat;
    }
    let placed = home.join(version);
    if is_module(&placed) {
        return placed;
    }
    let staging = modules.join(format!("{STAGING}{}", entry.name));
    [flat.clone(), staging, flat.join(version)]
        .into_iter()
        .find(|dir| is_module(dir))
        .unwrap_or(placed)
}

/// Whether the modules in `home` are still to be moved.
pub fn pending(home: &Path) -> bool {
    Lockfile::load(&home.join("limen.lock")).is_ok_and(|lock| lock.unmigrated)
}

/// Move what an older Limen left in `home` to this Limen's layout, if it is
/// there to move, and the user's own modules to `local/`. Never by another
/// user than the home's owner ([`run_by_another`]).
///
/// An error is the lockfile's (unreadable, or a newer Limen's) or another
/// Limen at work here; nothing was changed.
pub fn migrate(home: &Path) -> Result<Migration> {
    migrate_as(home, run_by_another(home), None)
}

/// [`migrate`], saying whether the home is another user's and — to see that a
/// move cut short is taken up again — stopping dead after so many changes
/// to the disk.
#[doc(hidden)]
pub fn migrate_as(home: &Path, another: bool, stop_after: Option<usize>) -> Result<Migration> {
    let lock_path = home.join("limen.lock");
    let modules = home.join("modules");
    let first = Lockfile::load(&lock_path)?;
    if another {
        return Ok(if first.unmigrated {
            Migration::NotOwner
        } else {
            Migration::NotNeeded
        });
    }
    // A look first, without the lock: there is seldom anything to do —
    // or only to say, of what stays where it is.
    if !first.unmigrated {
        let found = strays(&modules, &first);
        if found.iter().all(|(_, _, stays)| stays.is_some()) {
            let left: Vec<(String, String)> = found
                .into_iter()
                .filter_map(|(name, _, stays)| Some((name, stays?)))
                .collect();
            return Ok(if left.is_empty() {
                Migration::NotNeeded
            } else {
                Migration::Done(Moved {
                    left,
                    ..Moved::default()
                })
            });
        }
    }
    let _held = hold(home)?;
    // Again, now that nobody else is writing: another Limen may have just
    // done it.
    let mut lock = Lockfile::load(&lock_path)?;
    let to_move = lock.unmigrated;
    let mut steps = Steps {
        done: 0,
        stop_after,
    };
    let mut report = Moved::default();

    if to_move {
        // 1. 0.36.0's lockfile, as it is, for whoever goes back to it.
        if lock.version <= 1 {
            let old = std::fs::read(&lock_path)?;
            write_whole(&home.join("limen.lock.v1"), &old)?;
            steps.took()?;
        }

        // 2. Each module to its owner's directory. A module called as one
        // of those directories is in the way of it, on record or not: aside
        // first, so that nothing is ever made inside a module.
        let mut owners: Vec<String> = lock.modules.iter().map(|m| m.owner_dir()).collect();
        owners.push(LOCAL_DIR.to_string());
        owners.sort();
        owners.dedup();
        for owner in owners.iter().filter(|owner| plain_name(owner)) {
            let flat = modules.join(owner);
            let staging = modules.join(format!("{STAGING}{owner}"));
            if !is_module(&flat) || staging.symlink_metadata().is_ok() {
                continue;
            }
            if let Some(why) = not_to_move(&flat) {
                report.failed.push((
                    owner.clone(),
                    format!("it is where the directory of that name has to be, and {why}"),
                ));
                continue;
            }
            match rename(&flat, &staging) {
                Ok(()) => steps.took()?,
                Err(e) => report.failed.push((owner.clone(), format!("{e:#}"))),
            }
        }
        for entry in &lock.modules {
            match move_one(&modules, entry, &mut steps) {
                Ok(Step::Moved) => report.moved.push(entry.full_name()),
                Ok(Step::Nothing) => {}
                Ok(Step::Left(why)) => report.left.push((entry.full_name(), why)),
                Err(e) if steps.stopped() => return Err(e),
                Err(e) => report.failed.push((entry.full_name(), format!("{e:#}"))),
            }
        }
        if !report.failed.is_empty() {
            return Ok(Migration::Incomplete(report));
        }

        // 3. The lockfile, last: from here on the move is done.
        lock.unmigrated = false;
        lock.save(&lock_path)?;
        steps.took()?;
    }

    // And what is the user's own goes to `local/`.
    adopt(&modules, &lock, &mut steps, &mut report)?;
    if !to_move && report.adopted.is_empty() && report.left.is_empty() {
        return Ok(Migration::NotNeeded);
    }
    Ok(Migration::Done(report))
}

enum Step {
    Moved,
    /// Already where it belongs, or not on the disk at all.
    Nothing,
    Left(String),
}

/// Why a module's directory is not to be renamed, if it is not: a link
/// would point at nothing it was meant to, and a checkout's relative paths
/// — its remotes, its worktrees, a build's — would break.
pub(crate) fn not_to_move(dir: &Path) -> Option<&'static str> {
    if dir
        .symlink_metadata()
        .is_ok_and(|m| m.file_type().is_symlink())
    {
        Some("it is a symbolic link")
    } else if dir.join(".git").symlink_metadata().is_ok() {
        Some("it is a git checkout")
    } else {
        None
    }
}

fn move_one(modules: &Path, entry: &LockEntry, steps: &mut Steps) -> Result<Step> {
    if !plain_name(&entry.name) {
        return Ok(Step::Left(
            "its name cannot be a directory's name beside others".into(),
        ));
    }
    let owner = entry.owner_dir();
    if !plain_name(&owner) {
        return Ok(Step::Left(format!(
            "its owner, {owner:?}, cannot be a directory's name"
        )));
    }
    let local = entry.source == PATH;
    let version = entry.version();
    if !local && !plain_name(version) {
        return Ok(Step::Left(format!(
            "its version, {version:?}, cannot be a directory's name"
        )));
    }
    let flat = modules.join(&entry.name);
    let staging = modules.join(format!("{STAGING}{}", entry.name));
    let home = module_home(modules, entry);
    let dest = if local { home } else { home.join(version) };

    // Where an older Limen may have left it, or this one halfway.
    let mut places = vec![flat.clone(), staging.clone()];
    if !local {
        places.push(flat.join(version));
    }
    let found: Vec<&PathBuf> = places
        .iter()
        .filter(|dir| **dir != dest && is_module(dir))
        .collect();
    let both = |a: &Path, b: &Path| {
        Step::Left(format!(
            "both {} and {} are there; remove the one that is not wanted",
            a.display(),
            b.display()
        ))
    };
    let from = match (found.as_slice(), is_module(&dest)) {
        ([], _) => {
            // `modules/<name>/`, emptied by a move that was cut short
            // before it could be cleared: gone if it is empty.
            let _ = std::fs::remove_dir(&flat);
            return Ok(Step::Nothing);
        }
        ([one, ..], true) => return Ok(both(one, &dest)),
        ([one, other, ..], false) => return Ok(both(one, other)),
        ([one], false) => (*one).clone(),
    };
    if dest.symlink_metadata().is_ok() {
        bail!("{} is in the way of {}", dest.display(), from.display());
    }
    if let Some(why) = not_to_move(&from) {
        return Ok(Step::Left(why.into()));
    }
    if is_module(&modules.join(&owner)) {
        bail!(
            "{} is a module, where the directory of {owner}'s modules has to be",
            modules.join(&owner).display()
        );
    }
    // Into the directory it is in now: out of the way first.
    let from = if from == flat && dest.starts_with(&flat) {
        rename(&flat, &staging)?;
        steps.took()?;
        staging
    } else {
        from
    };
    let parent = dest.parent().unwrap_or(modules);
    if !parent.is_dir() {
        std::fs::create_dir_all(parent)
            .map_err(|e| anyhow::anyhow!("creating {}: {e}", parent.display()))?;
        steps.took()?;
    }
    rename(&from, &dest)?;
    steps.took()?;
    // `modules/<name>/`, emptied of its one version: gone if it is empty.
    if from.parent() == Some(flat.as_path()) && !dest.starts_with(&flat) {
        let _ = std::fs::remove_dir(&flat);
    }
    Ok(Step::Moved)
}

/// The directories directly in `modules/` that are themselves modules and
/// are not on record: the user's own, put there by hand. With each, why it
/// stays where it is — `None` when it is to be moved to `local/`.
fn strays(modules: &Path, lock: &Lockfile) -> Vec<(String, PathBuf, Option<String>)> {
    let Ok(found) = std::fs::read_dir(modules) else {
        return Vec::new();
    };
    // Where the modules on record are: one of them may still be here.
    let recorded: Vec<PathBuf> = lock
        .modules
        .iter()
        .flat_map(|entry| {
            let mut versions: Vec<&str> =
                entry.installed.iter().map(|i| i.version.as_str()).collect();
            versions.extend(entry.active.as_deref());
            versions
                .into_iter()
                .map(|version| version_dir(modules, entry, version))
                .collect::<Vec<_>>()
        })
        .collect();
    let mut strays = Vec::new();
    for dir in found.flatten().map(|e| e.path()) {
        let name = dir
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or_default()
            .to_string();
        if !is_module(&dir) || recorded.contains(&dir) {
            continue;
        }
        // One put aside on its way to `local/`: still to go there.
        let name = match name.strip_prefix(STAGING) {
            Some(of) => of.to_string(),
            None if name.starts_with('.') => continue,
            None => name,
        };
        let to = modules.join(LOCAL_DIR).join(&name);
        let stays = if let Some(why) = not_to_move(&dir) {
            Some(why.to_string())
        } else if !plain_name(&name) {
            Some("its name cannot be a directory's name beside others".to_string())
        } else if dir != modules.join(LOCAL_DIR) && to.symlink_metadata().is_ok() {
            Some(format!("{LOCAL_DIR}/{name} is taken"))
        } else {
            None
        };
        strays.push((name, dir, stays));
    }
    strays.sort();
    strays
}

/// The user's own modules that are directly in `modules/` and stay there,
/// each with why: they load from where they are. For telling the user;
/// nothing is changed.
pub fn left_in_place(home: &Path) -> Vec<(String, String)> {
    let Ok(lock) = Lockfile::load(&home.join("limen.lock")) else {
        return Vec::new();
    };
    strays(&home.join("modules"), &lock)
        .into_iter()
        .filter_map(|(name, _, stays)| Some((name, stays?)))
        .collect()
}

/// Move the user's own modules from `modules/` itself to `modules/local/`.
/// One that cannot be renamed stays, and loads from where it is.
fn adopt(modules: &Path, lock: &Lockfile, steps: &mut Steps, report: &mut Moved) -> Result<()> {
    for (name, dir, stays) in strays(modules, lock) {
        if let Some(why) = stays {
            report.left.push((name, why));
            continue;
        }
        let local = modules.join(LOCAL_DIR);
        let moved = (|| -> Result<()> {
            // A module in a directory called `local`: out of the way of the
            // directory it goes into.
            let from = if dir == modules.join(LOCAL_DIR) {
                let staging = modules.join(format!("{STAGING}{name}"));
                rename(&dir, &staging)?;
                steps.took()?;
                staging
            } else {
                dir.clone()
            };
            if !local.is_dir() {
                std::fs::create_dir_all(&local)
                    .map_err(|e| anyhow::anyhow!("creating {}: {e}", local.display()))?;
                steps.took()?;
            }
            rename(&from, &local.join(&name))?;
            steps.took()
        })();
        match moved {
            Ok(()) => report.adopted.push(name),
            Err(e) if steps.stopped() => return Err(e),
            Err(e) => report.left.push((name, format!("{e:#}"))),
        }
    }
    Ok(())
}

fn rename(from: &Path, to: &Path) -> Result<()> {
    std::fs::rename(from, to)
        .map_err(|e| anyhow::anyhow!("moving {} to {}: {e}", from.display(), to.display()))
}

/// Counts the changes made to the disk, to stop after one of them as a
/// crash would.
struct Steps {
    done: usize,
    stop_after: Option<usize>,
}

impl Steps {
    fn took(&mut self) -> Result<()> {
        self.done += 1;
        if self.stopped() {
            bail!("stopped after step {}, as asked", self.done);
        }
        Ok(())
    }

    fn stopped(&self) -> bool {
        self.stop_after == Some(self.done)
    }
}

/// What a Limen does before it loads any module: the move ([`migrate`]),
/// then the clearing of what an update could not delete
/// ([`crate::Registry::tidy`]) and of what a Limen that was killed left
/// ([`crate::clear_leftovers`]). Not for a process that only runs a command
/// for another (`supervise`): that one touches nothing.
pub fn prepare(home: &Path) -> Result<Migration> {
    let outcome = migrate(home)?;
    if matches!(outcome, Migration::NotNeeded | Migration::Done(_)) {
        for note in crate::clear_leftovers(home) {
            limen_proto::say!("[registry] {note}");
        }
    }
    if matches!(outcome, Migration::NotNeeded | Migration::Done(_))
        && let Err(e) = crate::Registry::new(home).tidy()
    {
        limen_proto::say!("[registry] old versions were not cleared: {e:#}");
    }
    Ok(outcome)
}

/// The modules in Limen's own `modules/` that are to be loaded, and what
/// there is to say of the ones that are not.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct Loadable {
    /// A directory a module.
    pub dirs: Vec<PathBuf>,
    /// Of those, the ones that hold an organization's module, with the
    /// organization: it goes by owner and name, `org1/sysinfo`.
    pub owned: Vec<(PathBuf, String)>,
    /// A line for each module that is not loaded because another of its
    /// name is: "local/x runs in place of barracuda/x".
    pub notes: Vec<String>,
    /// The modules that are installed and not loaded: the version that
    /// would run here was revoked, and the user has not said to keep it.
    /// Each by what it goes by, with its version.
    pub stopped: Vec<(String, String)>,
    /// The modules from the website that are installed and not loaded
    /// because their folder holds a directory that was not installed with
    /// them ([`crate::not_installed`]): what each goes by, and that
    /// directory.
    pub changed: Vec<(String, String)>,
    /// Every module from the website that is installed and not loaded
    /// because it is not what was installed — those of `changed`, and
    /// those with a file changed, added or deleted, or not readable
    /// ([`crate::not_as_installed`]): what each goes by, and why.
    pub altered: Vec<(String, String)>,
}

/// What of `<home>/modules` is loaded.
///
/// Of what Limen installed, the version the lockfile says runs in
/// `workspace` (`None`: with no workspace) — never another that happens to
/// be on the disk. A module with a version of its own for the workspace
/// runs that one; one with none runs the version that is the same
/// everywhere; one that has neither — another workspace's private module —
/// is not loaded here, and does not go on with that workspace's version. Of the user's own, everything in
/// `local/`, on record or not, and what is still directly in `modules/`.
/// With several modules that go by one name, one runs: the user's own
/// before the team's, the team's before a repository's. An organization's
/// module goes by its owner and name, and stands beside them all.
///
/// A version that was revoked is installed and not loaded
/// ([`crate::Revocations`]), whoever's it is, unless the user said to keep
/// it. That is read from the disk: nothing is asked of the website before
/// a module starts, and with the website off nothing more is stopped.
///
/// A lockfile that cannot be read — a newer Limen's — names no version:
/// what Limen installed is then not loaded, and it is said why.
pub fn loadable(home: &Path, workspace: Option<&str>) -> Loadable {
    // The record of what was revoked. One that cannot be read stops
    // nothing: the next check of the website writes it again.
    let revocations = crate::Revocations::load(home).unwrap_or_else(|e| {
        limen_proto::say!("[engine] what was revoked is not known: {e:#}");
        Default::default()
    });
    let mut stopped: Vec<(String, String, String)> = Vec::new();
    let mut changed: Vec<(String, String, String)> = Vec::new();
    let mut altered: Vec<(String, String, String)> = Vec::new();
    let modules = home.join("modules");
    // By what the module goes by: (rank, what it is called in full, where).
    let mut by_name: BTreeMap<String, Vec<(u8, String, PathBuf)>> = BTreeMap::new();
    let mut owned: Vec<(PathBuf, String)> = Vec::new();
    let mut add = |rank: u8, full: String, dir: PathBuf, organization: Option<String>| {
        let name = limen_proto::Manifest::from_dir(&dir)
            .map(|m| m.module.name)
            .unwrap_or_else(|_| full.rsplit('/').next().unwrap_or_default().to_string());
        let name = match organization {
            Some(owner) => {
                if !owned.iter().any(|(there, _)| *there == dir) {
                    owned.push((dir.clone(), owner.clone()));
                }
                format!("{owner}/{name}")
            }
            None => name,
        };
        let found = by_name.entry(name).or_default();
        if !found.iter().any(|(_, _, there)| *there == dir) {
            found.push((rank, full, dir));
        }
    };
    let children = |dir: &Path| -> Vec<(String, PathBuf)> {
        let mut all: Vec<(String, PathBuf)> = std::fs::read_dir(dir)
            .into_iter()
            .flatten()
            .flatten()
            .map(|e| (e.file_name().to_string_lossy().into_owned(), e.path()))
            .filter(|(_, path)| is_module(path))
            .collect();
        all.sort();
        all
    };
    match Lockfile::load(&home.join("limen.lock")) {
        Ok(lock) => {
            for entry in &lock.modules {
                let Some(version) = entry.active_version(workspace) else {
                    continue;
                };
                // Installed, not loaded.
                if let Some(revoked) = revocations.stops(&entry.id(), version) {
                    stopped.push((entry.id(), version.to_string(), revoked.why()));
                    continue;
                }
                let dir = version_dir(&modules, entry, version);
                // From the website, and not what was installed: its folder
                // holds what was not installed with it, or a file of it was
                // changed, added or deleted. Not loaded, whatever it asks
                // for: the signature was over the files that were there.
                if entry.source == crate::lockfile::WEBSITE {
                    let on_record = entry.installed.iter().find(|i| i.version == version);
                    let found = match on_record {
                        Some(on_record) => crate::not_as_recorded(&dir, on_record),
                        None => crate::not_as_installed(&dir, ""),
                    };
                    match found {
                        Some(crate::NotAsInstalled::Added(what)) => {
                            changed.push((entry.id(), version.to_string(), what));
                            continue;
                        }
                        Some(other) => {
                            altered.push((entry.id(), version.to_string(), other.said()));
                            continue;
                        }
                        None => {}
                    }
                }
                if is_module(&dir) {
                    add(entry.rank(), entry.full_name(), dir, entry.organization());
                }
            }
        }
        Err(e) => limen_proto::say!("[engine] installed modules are not loaded: {e:#}"),
    }
    for (name, dir) in children(&modules.join(LOCAL_DIR)) {
        add(0, format!("{LOCAL_DIR}/{name}"), dir, None);
    }
    for (name, dir) in children(&modules) {
        match name.strip_prefix(STAGING) {
            // Caught halfway through a move: only if nothing else of that
            // name is there.
            Some(of) => add(9, format!("modules/{of}"), dir, None),
            None => add(1, format!("modules/{name}"), dir, None),
        }
    }
    let mut loadable = Loadable::default();
    for (_, mut found) in by_name {
        found.sort();
        let (_, runs, dir) = found.remove(0);
        loadable.dirs.push(dir);
        for (rank, other, _) in found {
            if rank != 9 {
                loadable
                    .notes
                    .push(format!("{runs} runs in place of {other}"));
            }
        }
    }
    owned.retain(|(dir, _)| loadable.dirs.contains(dir));
    owned.sort();
    // The team's and the user's own first, then the organizations': where
    // two provide one capability and the user has not chosen, it is not
    // the alphabet that puts an organization's module before the team's.
    let of_organization = |dir: &PathBuf| owned.iter().any(|(there, _)| there == dir);
    loadable
        .dirs
        .sort_by(|a, b| (of_organization(a), a).cmp(&(of_organization(b), b)));
    loadable.owned = owned;
    for (module, version, what) in changed {
        loadable.notes.push(format!(
            "{module} {version} is installed and not loaded: its folder holds {what}, which was \
             not installed with it. Delete that directory, and the module is loaded again"
        ));
        loadable.altered.push((
            module.clone(),
            crate::NotAsInstalled::Added(what.clone()).said(),
        ));
        loadable.changed.push((module, what));
    }
    for (module, version, why) in altered {
        loadable.notes.push(format!(
            "{module} {version} is installed and not loaded: {why}. Fetch it again: limen-cli \
             update {module}"
        ));
        loadable.altered.push((module, why));
    }
    for (module, version, why) in stopped {
        loadable.notes.push(format!(
            "{module} {version} is installed and not loaded: {why}"
        ));
        loadable.stopped.push((module, version));
    }
    loadable
}

impl Migration {
    /// What there is to tell the user of it, a line each; nothing when there
    /// was no move to make.
    pub fn lines(&self) -> Vec<String> {
        let each = |what: &[(String, String)], said: &str| -> Vec<String> {
            what.iter()
                .map(|(name, why)| format!("{name}: {said}: {why}"))
                .collect()
        };
        match self {
            Migration::NotNeeded => Vec::new(),
            Migration::NotOwner => vec![
                "the installed modules are laid out as an older Limen kept them, and are moved the first \
                 time Limen starts — but only by the user Limen's folder belongs to, and that is not \
                 who runs it now. Nothing was changed; start Limen once as that user, without sudo."
                    .to_string(),
            ],
            Migration::Done(moved) => {
                let mut lines = Vec::new();
                if !moved.moved.is_empty() {
                    lines.push(format!(
                        "moved {} installed module(s) to a directory of their owner and version; the old \
                         lockfile is kept as limen.lock.v1",
                        moved.moved.len()
                    ));
                }
                if !moved.adopted.is_empty() {
                    lines.push(format!(
                        "moved your own module(s) from modules/ to modules/{LOCAL_DIR}/: {}",
                        moved.adopted.join(", ")
                    ));
                }
                lines.extend(each(&moved.left, "left where it was"));
                lines
            }
            Migration::Incomplete(moved) => {
                let mut lines = each(&moved.failed, "could not be moved");
                lines.extend(each(&moved.left, "left where it was"));
                lines.push(
                    "nothing is lost and every module still runs; installing, updating and removing wait \
                     until the move is done. Close what holds the files and try again."
                        .to_string(),
                );
                lines
            }
        }
    }
}
