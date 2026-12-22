//! From what Limen 0.36.0 left to what this Limen keeps.
//!
//! 0.36.0 keeps a module in `modules/<name>/` and one version of it in the
//! lockfile. This Limen keeps `modules/<name>/<version>/` and the lockfile
//! of `lockfile.rs`. The move is made once, before any module is loaded:
//!
//! 1. the old lockfile is copied to `limen.lock.v1`;
//! 2. each module installed from a repository is renamed to
//!    `modules/.migrating-<name>`,
//! 3. `modules/<name>/` is made anew, and the module renamed into it as
//!    `modules/<name>/<version>/`;
//! 4. the lockfile is written in the new format — last.
//!
//! Files are renamed, never copied or fetched: nothing is asked of the
//! network, and what a module keeps in its directory goes with it. Until
//! step 4 the lockfile is the old one, so a move that was cut short is seen
//! as not done and is taken up where it stopped; the loader finds a module
//! in any of the three places it can be in meanwhile (see
//! [`version_dir`]).
//!
//! A local copy (`path`) and a module put in the folder by hand stay where
//! they are. The vault, the approvals and the modules' data are not
//! touched: they hang on a module's name, which does not change.

use std::path::{Path, PathBuf};

use anyhow::{Result, bail};

use crate::lockfile::{LockEntry, Lockfile, PATH, hold, write_whole};

/// What `modules/<name>` is called while it is being moved into itself.
pub const STAGING: &str = ".migrating-";

/// What a move did.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct Moved {
    /// The modules moved to `modules/<name>/<version>/`.
    pub moved: Vec<String>,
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

/// Where `version` of the module `entry` is on the disk.
///
/// `modules/<name>/<version>/` — or `modules/<name>/` itself for a local
/// copy, for a module not moved yet, and for one that cannot be; or the
/// place it is in halfway through the move.
pub fn version_dir(modules: &Path, entry: &LockEntry, version: &str) -> PathBuf {
    let flat = modules.join(&entry.name);
    if entry.source == PATH || flat.join("limen.toml").is_file() {
        return flat;
    }
    if !plain_name(version) {
        // Not a directory's name: such a module was left in `flat`.
        return flat;
    }
    let versioned = flat.join(version);
    let staging = modules.join(format!("{STAGING}{}", entry.name));
    if !versioned.exists() && staging.join("limen.toml").is_file() {
        return staging;
    }
    versioned
}

/// Whether the modules in `home` are still to be moved.
pub fn pending(home: &Path) -> bool {
    Lockfile::load(&home.join("limen.lock")).is_ok_and(|lock| lock.unmigrated)
}

/// Move what 0.36.0 left in `home` to this Limen's layout, if it is there to
/// move. Never by another user than the home's owner ([`run_by_another`]).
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
    if !Lockfile::load(&lock_path)?.unmigrated {
        return Ok(Migration::NotNeeded);
    }
    if another {
        return Ok(Migration::NotOwner);
    }
    let _held = hold(home)?;
    // Again, now that nobody else is writing: another Limen may have just
    // done it.
    let mut lock = Lockfile::load(&lock_path)?;
    if !lock.unmigrated {
        return Ok(Migration::NotNeeded);
    }
    let mut steps = Steps {
        done: 0,
        stop_after,
    };

    // 1. The old lockfile, as it is, for whoever goes back to 0.36.0.
    let old = std::fs::read(&lock_path)?;
    write_whole(&home.join("limen.lock.v1"), &old)?;
    steps.took()?;

    // 2 and 3. Each module into a directory of its version.
    let modules = home.join("modules");
    let mut report = Moved::default();
    for entry in lock.modules.iter().filter(|e| e.source != PATH) {
        match move_one(&modules, entry, &mut steps) {
            Ok(Step::Moved) => report.moved.push(entry.name.clone()),
            Ok(Step::Nothing) => {}
            Ok(Step::Left(why)) => report.left.push((entry.name.clone(), why)),
            Err(e) if steps.stopped() => return Err(e),
            Err(e) => report.failed.push((entry.name.clone(), format!("{e:#}"))),
        }
    }
    if !report.failed.is_empty() {
        return Ok(Migration::Incomplete(report));
    }

    // 4. The lockfile, last: from here on the move is done.
    lock.unmigrated = false;
    lock.save(&lock_path)?;
    Ok(Migration::Done(report))
}

enum Step {
    Moved,
    /// Already where it belongs, or not on the disk at all.
    Nothing,
    Left(String),
}

fn move_one(modules: &Path, entry: &LockEntry, steps: &mut Steps) -> Result<Step> {
    let version = entry.version();
    if !plain_name(&entry.name) {
        return Ok(Step::Left(
            "its name cannot be a directory's name beside others".into(),
        ));
    }
    if !plain_name(version) {
        return Ok(Step::Left(format!(
            "its version, {version:?}, cannot be a directory's name"
        )));
    }
    let flat = modules.join(&entry.name);
    let staging = modules.join(format!("{STAGING}{}", entry.name));
    let versioned = flat.join(version);
    let here = flat.join("limen.toml").is_file();
    if here && staging.exists() {
        return Ok(Step::Left(format!(
            "both {} and {} are there; remove the one that is not wanted",
            flat.display(),
            staging.display()
        )));
    }
    if here {
        rename(&flat, &staging)?;
        steps.took()?;
    }
    if !staging.exists() {
        return Ok(Step::Nothing);
    }
    if !flat.is_dir() {
        std::fs::create_dir_all(&flat)
            .map_err(|e| anyhow::anyhow!("creating {}: {e}", flat.display()))?;
        steps.took()?;
    }
    if versioned.exists() {
        bail!(
            "{} is in the way of {}",
            versioned.display(),
            staging.display()
        );
    }
    rename(&staging, &versioned)?;
    steps.took()?;
    Ok(Step::Moved)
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
/// and then the clearing of what an update could not delete
/// ([`crate::Registry::tidy`]). Not for a process that only runs a command
/// for another (`supervise`): that one touches nothing.
pub fn prepare(home: &Path) -> Result<Migration> {
    let outcome = migrate(home)?;
    if matches!(outcome, Migration::NotNeeded | Migration::Done(_))
        && let Err(e) = crate::Registry::new(home).tidy()
    {
        eprintln!("[registry] old versions were not cleared: {e:#}");
    }
    Ok(outcome)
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
                let mut lines = vec![format!(
                    "moved {} installed module(s) to a directory of their version; the old lockfile is kept as limen.lock.v1",
                    moved.moved.len()
                )];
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
