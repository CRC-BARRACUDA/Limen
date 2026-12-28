//! Filesystem helpers: recursive copy and a deterministic content digest.

use std::path::Path;

use anyhow::{Context, Result};
use sha2::{Digest, Sha256};

/// Directories excluded from copying and digesting: version-control metadata,
/// build/cache output, and `tools/`. Skipping these keeps installs small and —
/// crucially — keeps a module's digest stable across rebuilds (build artifacts
/// aren't part of the module's identity), and avoids hashing hundreds of MB of
/// `target/`.
///
/// `tools/` is where a module keeps content it fetches for itself: a scanner
/// binary, a rule set, anything too large or too licence-encumbered to ship. It
/// is excluded for the same reason as build output — it is not part of what the
/// module *is*, and it carries its own integrity check (a module downloading a
/// tool verifies its checksum before use). Were it hashed, a module would revoke
/// its own trust approval the moment it installed the tool it exists to drive,
/// and `verify` would report it as tampered.
const SKIP_DIRS: &[&str] = &["target", ".git", "node_modules", "__pycache__", "tools"];

fn is_skipped(name: &std::ffi::OsStr) -> bool {
    SKIP_DIRS.iter().any(|s| name == *s)
}

/// The first thing in `dir`, at any depth, that [`digest_dir`] passes over:
/// a directory (or a link) by one of the names in [`SKIP_DIRS`], as its path
/// from `dir`. `None`: every file there is in the digest.
///
/// What a signature is over is the digest. On the developer's machine the
/// directories it leaves out hold nothing that is the module's; in an
/// archive from somewhere else they would be files nobody signed, unpacked
/// and used beside the ones that were.
pub(crate) fn outside_the_digest(dir: &Path) -> Result<Option<String>> {
    fn look(base: &Path, dir: &Path) -> Result<Option<String>> {
        for entry in std::fs::read_dir(dir).with_context(|| format!("reading {}", dir.display()))? {
            let entry = entry?;
            let path = entry.path();
            // As it is on the disk: a link is not followed.
            let kind = entry.file_type()?;
            if is_skipped(&entry.file_name()) && !kind.is_file() {
                let rel = path.strip_prefix(base).unwrap_or(&path);
                return Ok(Some(rel.to_string_lossy().replace('\\', "/")));
            }
            if kind.is_dir()
                && let Some(found) = look(base, &path)?
            {
                return Ok(Some(found));
            }
        }
        Ok(None)
    }
    look(dir, dir)
}

/// What is in the folder of a module installed from the website and was
/// not installed with it: the first directory (or link) there, at any
/// depth, by a name the website's archive cannot hold — `node_modules`,
/// `target`, `.git`, `__pycache__`, or a `tools` that is not the one at the
/// module's root. As its path from `dir`; `None` when there is none.
///
/// No digest covers what is in them, and what is in them is used: Node
/// takes `node_modules/limen` before Limen's own SDK, Python a compiled
/// file before the source. A module that holds one is not what was
/// installed, as much as one with a signed file changed.
///
/// `tools/` at the root is the module's own: what it fetched for itself
/// ([`SKIP_DIRS`]). It is not looked into.
///
/// `__pycache__` is removed here, and not reported: an earlier Limen let
/// Python write it beside the sources, and it is in every home that Limen
/// left. Python is no longer pointed at it, so nothing is lost. One that
/// cannot be removed is reported like the rest.
pub fn not_installed(dir: &Path) -> Option<String> {
    fn look(base: &Path, dir: &Path) -> Option<String> {
        let mut found: Vec<_> = std::fs::read_dir(dir).ok()?.flatten().collect();
        found.sort_by_key(|entry| entry.file_name());
        for entry in found {
            let path = entry.path();
            let name = entry.file_name();
            // As it is on the disk: a link is not followed.
            let Ok(kind) = entry.file_type() else {
                continue;
            };
            if kind.is_dir() && dir == base && name == "tools" {
                continue;
            }
            if is_skipped(&name) && !kind.is_file() {
                if name == "__pycache__" {
                    let removed = match kind.is_dir() {
                        true => std::fs::remove_dir_all(&path),
                        false => std::fs::remove_file(&path),
                    };
                    if removed.is_ok() {
                        continue;
                    }
                }
                let rel = path.strip_prefix(base).unwrap_or(&path);
                return Some(format!("{}/", rel.to_string_lossy().replace('\\', "/")));
            }
            if kind.is_dir()
                && let Some(found) = look(base, &path)
            {
                return Some(found);
            }
        }
        None
    }
    look(dir, dir)
}

/// Why a module from the website is not what was installed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NotAsInstalled {
    /// Its folder holds a directory that was not installed with it
    /// ([`not_installed`]), named here.
    Added(String),
    /// A file of it was changed, added or deleted: the digest of its
    /// files is not the one on record.
    Changed,
    /// Its files could not be read, and so cannot be told to be the ones
    /// installed.
    Unreadable(String),
}

impl NotAsInstalled {
    /// In a few words, to go after the module's name.
    pub fn said(&self) -> String {
        match self {
            NotAsInstalled::Added(what) => {
                format!("its folder holds {what}, which was not installed with it")
            }
            NotAsInstalled::Changed => "its files are not the ones that were installed: one was \
                                        changed, added or deleted"
                .to_string(),
            NotAsInstalled::Unreadable(why) => format!("its files could not be read ({why})"),
        }
    }
}

/// Whether the module in `dir`, installed from the website, is still what
/// was installed: no directory that the archive could not hold, and the
/// digest of its files the one on record, `digest`. `None`: it is.
///
/// `tools/` at its root is the module's own and is not looked into; nor is
/// it part of the digest. A directory that is not there is not this: its
/// files are gone, which is said otherwise.
pub fn not_as_installed(dir: &Path, digest: &str) -> Option<NotAsInstalled> {
    // No folder, or none with a manifest in it: its files are gone.
    if !dir.join("limen.toml").is_file() {
        return None;
    }
    if let Some(what) = not_installed(dir) {
        return Some(NotAsInstalled::Added(what));
    }
    match digest_dir(dir) {
        Ok(now) if now == digest => None,
        Ok(_) => Some(NotAsInstalled::Changed),
        Err(e) => Some(NotAsInstalled::Unreadable(format!("{e:#}"))),
    }
}

/// [`not_as_installed`] of the version `installed`, as it is in `dir`.
///
/// A version an older Limen fetched from the team's repository — it is on
/// record with the tag or branch it was taken from, which the website's
/// never are — is held to what it always was: no directory the archive
/// could not hold. Its files are not compared: such a module was free to
/// write beside its sources, and the ones that did are in every home an
/// older Limen left. Fetched again, or updated, it is the website's.
pub fn not_as_recorded(dir: &Path, installed: &crate::Installed) -> Option<NotAsInstalled> {
    if !installed.branch.is_empty() {
        return match dir.join("limen.toml").is_file() {
            true => not_installed(dir).map(NotAsInstalled::Added),
            false => None,
        };
    }
    not_as_installed(dir, &installed.digest)
}

/// Whether the module in `dir` has a `tools/` at its root with something
/// in it: what it fetched for itself, which no digest covers.
pub fn fetched_tools(dir: &Path) -> bool {
    let tools = dir.join("tools");
    tools
        .symlink_metadata()
        .is_ok_and(|meta| meta.file_type().is_dir())
        && std::fs::read_dir(&tools).is_ok_and(|mut found| found.next().is_some())
}

/// The first thing under `dir` — `dir` itself included — that is neither a
/// plain file nor a directory, as it is on the disk: a link, a FIFO, a
/// device, a socket; or a file that has another name somewhere (a hard
/// link). Named by its path from `dir` and what it is. `None`: nothing but
/// plain files and directories.
///
/// For what was unpacked from a downloaded archive, before anything in it is
/// opened: a link leads out of the module, a FIFO or a device never ends
/// when it is read, and through a linked directory files are written
/// somewhere else. Nothing here follows a link or opens a file.
pub(crate) fn not_plain(dir: &Path) -> Result<Option<String>> {
    fn what(meta: &std::fs::Metadata) -> Option<&'static str> {
        let kind = meta.file_type();
        if kind.is_symlink() {
            return Some("a link");
        }
        if kind.is_dir() {
            return None;
        }
        if !kind.is_file() {
            return Some("not a file (a FIFO, a device or a socket)");
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::MetadataExt;
            if meta.nlink() > 1 {
                return Some("a hard link");
            }
        }
        None
    }
    fn look(base: &Path, at: &Path) -> Result<Option<String>> {
        let meta = at
            .symlink_metadata()
            .with_context(|| format!("looking at {}", at.display()))?;
        if let Some(what) = what(&meta) {
            let rel = at
                .strip_prefix(base)
                .unwrap_or(at)
                .to_string_lossy()
                .replace('\\', "/");
            let rel = if rel.is_empty() { ".".to_string() } else { rel };
            return Ok(Some(format!("{rel} is {what}")));
        }
        if meta.is_dir() {
            for entry in
                std::fs::read_dir(at).with_context(|| format!("reading {}", at.display()))?
            {
                if let Some(found) = look(base, &entry?.path())? {
                    return Ok(Some(found));
                }
            }
        }
        Ok(None)
    }
    look(dir, dir)
}

/// Recursively copy `src` into `dst`, skipping build/cache dirs ([`SKIP_DIRS`]).
pub fn copy_tree(src: &Path, dst: &Path) -> Result<()> {
    std::fs::create_dir_all(dst).with_context(|| format!("creating {}", dst.display()))?;
    for entry in std::fs::read_dir(src).with_context(|| format!("reading {}", src.display()))? {
        let entry = entry?;
        let name = entry.file_name();
        if is_skipped(&name) {
            continue;
        }
        let from = entry.path();
        let to = dst.join(&name);
        if from.is_dir() {
            copy_tree(&from, &to)?;
        } else {
            std::fs::copy(&from, &to)
                .with_context(|| format!("copying {} -> {}", from.display(), to.display()))?;
        }
    }
    Ok(())
}

/// A stable SHA-256 over a directory's contents (sorted relative paths + bytes),
/// returned as `sha256:<hex>`. Used to lock and later verify installs.
pub fn digest_dir(dir: &Path) -> Result<String> {
    let mut files = Vec::new();
    collect_files(dir, dir, &mut files)?;
    files.sort();

    let mut hasher = Sha256::new();
    for rel in &files {
        hasher.update(rel.as_bytes());
        hasher.update([0u8]);
        let data = std::fs::read(dir.join(rel))
            .with_context(|| format!("reading {}", dir.join(rel).display()))?;
        hasher.update((data.len() as u64).to_le_bytes());
        hasher.update(&data);
    }
    Ok(format!("sha256:{:x}", hasher.finalize()))
}

/// Collect file paths relative to `base`, using forward slashes for stability.
fn collect_files(base: &Path, dir: &Path, out: &mut Vec<String>) -> Result<()> {
    for entry in std::fs::read_dir(dir).with_context(|| format!("reading {}", dir.display()))? {
        let entry = entry?;
        let path = entry.path();
        if path.is_dir() {
            if is_skipped(&entry.file_name()) {
                continue; // don't hash build/cache dirs (e.g. target/)
            }
            collect_files(base, &path, out)?;
        } else if let Ok(rel) = path.strip_prefix(base) {
            out.push(rel.to_string_lossy().replace('\\', "/"));
        }
    }
    Ok(())
}
