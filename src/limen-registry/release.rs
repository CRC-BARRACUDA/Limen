//! What is newer than what is installed, and a native module's library:
//! which file of a version belongs to this machine, and getting it onto
//! disk - separate from the registry proper, which is about what is
//! installed rather than about how a file arrives.

use std::path::{Path};
use anyhow::{bail, Context, Result};
use limen_proto::{NoConsole};

use crate::registry::*;

/// The team's organization on GitHub. Nothing is fetched from there: it
/// tells which of the modules an older Limen installed from a repository
/// were the team's, and so may be the website's module of the same name.
pub const TEAM_ORG: &str = "CRC-BARRACUDA";

/// Whether a repository, however it is written, is one of the team's.
pub fn is_team_repo(reference: &str) -> bool {
    crate::source::github_slug(reference).is_some_and(|slug| is_team(&slug))
}

/// Whether an `owner/repo` is one of the team's repositories.
pub(crate) fn is_team(slug: &str) -> bool {
    slug.split_once('/').is_some_and(|(owner, _)| owner.eq_ignore_ascii_case(TEAM_ORG))
}

/// Which of the installed modules have a newer version to move to: name →
/// that version. `installed` is each module's name, the repository it was
/// installed from — empty for the website's own module, which is its name —
/// and its version.
///
/// The check that runs in the background: each module is compared with
/// what the catalogue lists — one request for all of them. A module the
/// catalogue does not list has nothing newer.
///
/// `None`: the website could not be asked, or said "too many requests". A
/// check nobody is waiting for does not wait: it skips this round, and what
/// was found the last time stands until the next.
pub fn available_updates(installed: &[(String, String, String)]) -> Option<std::collections::HashMap<String, String>> {
    updates_and(installed, true, |_| {})
}

/// [`available_updates`], from the catalogue as it was last read: no
/// request. For what changes here between two checks — a module installed,
/// updated or removed — which the website has nothing new to say about.
/// `None`: no catalogue was ever read.
pub fn known_updates(
    installed: &[(String, String, String)],
) -> Option<std::collections::HashMap<String, String>> {
    updates_and(installed, false, |_| {})
}

/// [`available_updates`], handing what the website lists — when it
/// answered — to `seen` before anything is compared.
pub(crate) fn updates_and(
    installed: &[(String, String, String)],
    ask: bool,
    seen: impl FnOnce(&[crate::website::CatalogueEntry]),
) -> Option<std::collections::HashMap<String, String>> {
    if let Some(dir) = update_modules_dir() {
        // Dev mode: updates are read from a local folder, not asked for.
        return Some(
            installed
                .iter()
                .filter_map(|(name, _, version)| {
                    let there = local_module_version(&dir, name)?;
                    is_newer(&there, version).then(|| (name.clone(), there))
                })
                .collect(),
        );
    }
    let listed = if ask {
        let listed = crate::website::team_modules(crate::website::Wait::No).ok()?;
        seen(&listed);
        listed
    } else {
        let kept = crate::website::remembered_team_modules();
        if kept.is_empty() {
            return None;
        }
        kept
    };
    let mut updates = std::collections::HashMap::new();
    for (name, repo, version) in installed {
        // The catalogue's module is the one of this name. An older Limen's
        // install from a repository is it only when the repository is the
        // one the catalogue names: a module of that name from somewhere else
        // is another, and there is nowhere to ask about it.
        let ours = |m: &&crate::website::CatalogueEntry| {
            &m.name == name
                && (repo.is_empty()
                    || m.repo.is_empty()
                    || crate::source::same_repository(&m.repo, repo))
        };
        // One that needs another Limen than this is not an update to
        // offer: it would not be installed.
        if let Some(listed) = listed.iter().find(ours)
            && is_newer(&listed.version, version)
            && limen_proto::needs_another_limen(listed.limen.as_deref()).is_none()
        {
            updates.insert(name.clone(), listed.version.clone());
        }
    }
    Some(updates)
}

/// Whether version `latest` is above `current`, by their `major.minor.patch`.
pub(crate) fn is_newer(latest: &str, current: &str) -> bool {
    fn parts(s: &str) -> (u32, u32, u32) {
        let mut it = s.trim().trim_start_matches('v').split('.').map(|p| {
            p.chars().take_while(|c| c.is_ascii_digit()).collect::<String>().parse().unwrap_or(0)
        });
        (it.next().unwrap_or(0), it.next().unwrap_or(0), it.next().unwrap_or(0))
    }
    parts(latest) > parts(current)
}

/// The filename the host expects for the loadable library, e.g.
/// `liblocal_devices.so` (unix) / `local_devices.dll` (windows).
pub(crate) fn native_lib_filename(entry: &str) -> String {
    format!(
        "{}{entry}{}",
        std::env::consts::DLL_PREFIX,
        std::env::consts::DLL_SUFFIX
    )
}

/// Whether an asset name is a loadable library for this platform.
pub(crate) fn is_lib(name: &str) -> bool {
    name.ends_with(std::env::consts::DLL_SUFFIX)
}

/// Whether an asset name is a distribution archive we can extract a lib from.
pub(crate) fn is_archive(name: &str) -> bool {
    [".tar.gz", ".tgz", ".tar", ".zip"].iter().any(|e| name.ends_with(e))
}

/// The names the **running** CPU architecture goes by, so a library
/// published for this arch is recognized regardless of the convention used
/// (`x86_64` / `amd64` / `x64`, `aarch64` / `arm64`, …). Distinct bitnesses are
/// kept separate so a 32-bit build is never accepted on a 64-bit host and vice
/// versa.
pub(crate) fn running_arch_aliases() -> Vec<&'static str> {
    match std::env::consts::ARCH {
        "x86_64" => vec!["x86_64", "x86-64", "amd64", "x64"],
        "x86" => vec!["x86", "i386", "i486", "i586", "i686", "win32", "x32"],
        "aarch64" => vec!["aarch64", "arm64"],
        "arm" => vec!["arm", "armv6", "armv7", "armv7l", "armhf", "armel"],
        "riscv64" => vec!["riscv64"],
        "powerpc64" => vec!["powerpc64", "ppc64", "ppc64le"],
        "s390x" => vec!["s390x"],
        other => vec![other],
    }
}

/// Where a native module's release file is downloaded to, inside the module's
/// own directory, before [`place_native`] puts it in place.
pub(crate) fn native_staging(dest_dir: &Path) -> std::path::PathBuf {
    let staged = dest_dir.join(".native-download");
    let _ = std::fs::remove_file(&staged);
    staged
}

/// Put a native module's downloaded release file — `staged`, published as
/// `name` — in place in `dest_dir`, named as the host expects: the library
/// itself, or the library out of an archive. It is checked against
/// `signature` as it came, before anything is unpacked from it; one that is
/// refused is removed and nothing is put in place.
pub(crate) fn place_native(
    staged: &Path,
    name: &str,
    entry: &str,
    dest_dir: &Path,
    signature: Option<&[u8]>,
    keys: &limen_sign::Keyring,
) -> Result<(String, limen_sign::Verdict)> {
    // The manifest's `entry` names the file written here.
    if !crate::migrate::plain_name(entry) {
        bail!("{entry:?} is not a library's name: the manifest's `entry` leads out of the module");
    }
    let filename = native_lib_filename(entry);
    let dest = dest_dir.join(&filename);
    let bytes = std::fs::read(staged).with_context(|| format!("reading {}", staged.display()))?;
    let verdict = keys.verify(&bytes, signature);
    drop(bytes);
    // Only the team's is unpacked or put in place: one that is wrong, has
    // no signature or a stranger's is not kept, and the caller refuses the
    // module by the verdict.
    if !verdict.is_valid() {
        let _ = std::fs::remove_file(staged);
        return Ok((name.to_string(), verdict));
    }
    // Where it goes is the module's own directory, not a link to another.
    if let Some(odd) = crate::util::not_plain(dest_dir)? {
        let _ = std::fs::remove_file(staged);
        bail!("{}", crate::source::refused_as_not_plain(&odd));
    }
    if is_archive(&name.to_lowercase()) {
        let lib = extract_lib(staged, name, dest_dir).inspect_err(|_| {
            let _ = std::fs::remove_file(staged);
        })?;
        let _ = std::fs::remove_file(&dest);
        std::fs::rename(&lib, &dest).context("installing extracted native library")?;
        let _ = std::fs::remove_file(staged);
        let _ = std::fs::remove_dir_all(dest_dir.join(".native-extract"));
        Ok((format!("{name} → {filename} (extracted)"), verdict))
    } else {
        let _ = std::fs::remove_file(&dest);
        std::fs::rename(staged, &dest).context("installing the native library")?;
        Ok((format!("{name} → {filename}"), verdict))
    }
}

/// Extract `archive` (whose original `name` gives its type) into a scratch dir
/// next to `dest_dir` and return the path to the first library inside.
pub(crate) fn extract_lib(archive: &Path, name: &str, dest_dir: &Path) -> Result<std::path::PathBuf> {
    let dir = dest_dir.join(".native-extract");
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).context("creating extract dir")?;

    let lower = name.to_lowercase();
    let run = |c: &mut std::process::Command| c.no_console().status().map(|s| s.success()).unwrap_or(false);
    let ok = if lower.ends_with(".zip") {
        run(std::process::Command::new("tar").arg("-xf").arg(archive).arg("-C").arg(&dir))
            || run(std::process::Command::new("unzip").arg("-oq").arg(archive).arg("-d").arg(&dir))
    } else if lower.ends_with(".tar") {
        run(std::process::Command::new("tar").arg("-xf").arg(archive).arg("-C").arg(&dir))
    } else {
        run(std::process::Command::new("tar").arg("-xzf").arg(archive).arg("-C").arg(&dir))
    };
    if !ok {
        let _ = std::fs::remove_dir_all(&dir);
        bail!("extracting native archive failed");
    }
    // Before a file of it is looked for or moved.
    if let Some(odd) = crate::util::not_plain(&dir)? {
        let _ = std::fs::remove_dir_all(&dir);
        bail!("{}", crate::source::refused_as_not_plain(&odd));
    }
    locate_lib(&dir).ok_or_else(|| {
        anyhow::anyhow!("no {} library inside the archive", std::env::consts::DLL_SUFFIX)
    })
}

/// Recursively find the first file that is a loadable library for this platform.
pub(crate) fn locate_lib(dir: &Path) -> Option<std::path::PathBuf> {
    let mut stack = vec![dir.to_path_buf()];
    while let Some(d) = stack.pop() {
        let Ok(entries) = std::fs::read_dir(&d) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() {
                stack.push(path);
            } else if path.file_name().is_some_and(|n| is_lib(&n.to_string_lossy())) {
                return Some(path);
            }
        }
    }
    None
}
