//! What a Limen that was killed left in Limen's folder.
//!
//! A Limen that ends — well or with an error — leaves nothing: what it
//! wrote aside is renamed into place or deleted. One that is killed has no
//! say in it, and leaves:
//!
//! - `.<file>.<pid>.tmp` beside a file it was writing ([`write_whole`]);
//! - `.tmp/<pid>-<n>/`, what it was fetching;
//! - `.tmp/<pid>-<n>-tools/`, the `tools/` of a module it was fetching
//!   again in place of files that were not the ones installed — the
//!   module's own, set aside to be put back.
//!
//! Each is named by the process that made it. At the next start they are
//! cleared — under the lock, and only those whose process is no longer
//! running: another Limen at work here is left to its work. A `tools/`
//! that was set aside is put back, not deleted.
//!
//! [`write_whole`]: crate::lockfile::write_whole

use std::path::{Path, PathBuf};

/// The file in a `…-tools` directory that says where its `tools/` goes
/// back to: the path under `modules/`.
pub(crate) const WHERE: &str = "where";

/// What was left, by what it is.
#[derive(Debug, PartialEq, Eq)]
enum Kind {
    /// A file that was being written.
    Written,
    /// What was being fetched.
    Fetched,
    /// A module's `tools/`, set aside.
    Tools,
}

/// The process a name of `digits` names, if it is a process's.
fn process(digits: &str) -> Option<u32> {
    (!digits.is_empty() && digits.bytes().all(|b| b.is_ascii_digit()))
        .then(|| digits.parse().ok())
        .flatten()
        .filter(|pid| *pid != 0)
}

/// `.<file>.<pid>.tmp`: the process that was writing `<file>`.
fn writer_of(name: &str) -> Option<u32> {
    let (file, pid) = name
        .strip_prefix('.')?
        .strip_suffix(".tmp")?
        .rsplit_once('.')?;
    (!file.is_empty()).then(|| process(pid)).flatten()
}

/// `<pid>-<n>` or `<pid>-<n>-tools` under `.tmp/`: the process, and which
/// of the two it is.
fn fetcher_of(name: &str) -> Option<(u32, Kind)> {
    let mut parts = name.split('-');
    let pid = process(parts.next()?)?;
    let count = parts.next()?;
    if count.is_empty() || !count.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let kind = match parts.next() {
        None => Kind::Fetched,
        Some("tools") => Kind::Tools,
        Some(_) => return None,
    };
    parts.next().is_none().then_some((pid, kind))
}

/// What processes that are no longer running left in `home`.
fn left(home: &Path) -> Vec<(PathBuf, Kind)> {
    let mut found = Vec::new();
    let names = |dir: &Path| -> Vec<(PathBuf, String)> {
        std::fs::read_dir(dir)
            .into_iter()
            .flatten()
            .flatten()
            .filter_map(|entry| Some((entry.path(), entry.file_name().into_string().ok()?)))
            .collect()
    };
    for (path, name) in names(home) {
        if let Some(pid) = writer_of(&name)
            && !running(pid)
            && path.symlink_metadata().is_ok_and(|meta| meta.is_file())
        {
            found.push((path, Kind::Written));
        }
    }
    for (path, name) in names(&home.join(".tmp")) {
        if let Some((pid, kind)) = fetcher_of(&name)
            && !running(pid)
        {
            found.push((path, kind));
        }
    }
    found.sort_by(|a, b| a.0.cmp(&b.0));
    found
}

/// Clear what a Limen that was killed left in `home`, and put back a
/// `tools/` it had set aside. A line for each thing there is to tell.
///
/// Nothing is touched while there is nothing to clear — not even the
/// lock's file is made — nor in a home that is another user's, nor while
/// another Limen is changing what is installed: the next start does it.
pub fn clear_leftovers(home: &Path) -> Vec<String> {
    let mut notes = Vec::new();
    if crate::migrate::run_by_another(home) || left(home).is_empty() {
        return notes;
    }
    let Ok(_held) = crate::lockfile::hold_for(home, std::time::Duration::ZERO) else {
        return notes;
    };
    // Looked at again, with the lock: what was there may be gone.
    for (path, kind) in left(home) {
        match kind {
            Kind::Written => {
                let _ = std::fs::remove_file(&path);
            }
            Kind::Fetched => {
                let _ = std::fs::remove_dir_all(&path);
            }
            Kind::Tools => match put_back(home, &path) {
                Ok(Some(note)) => {
                    notes.push(note);
                    let _ = std::fs::remove_dir_all(&path);
                }
                Ok(None) => {
                    let _ = std::fs::remove_dir_all(&path);
                }
                // It is the module's own: left where it is, and said.
                Err(why) => notes.push(why),
            },
        }
    }
    // Only if it is empty.
    let _ = std::fs::remove_dir(home.join(".tmp"));
    notes
}

/// Put the `tools/` in `aside` back where it was taken from. `None`:
/// there was none in it — the process was killed before it had moved it.
/// An error: it could not be put back, and is left in `aside`.
fn put_back(home: &Path, aside: &Path) -> Result<Option<String>, String> {
    let tools = aside.join("tools");
    if !tools
        .symlink_metadata()
        .is_ok_and(|meta| meta.file_type().is_dir())
    {
        return Ok(None);
    }
    let kept = |why: &str| {
        format!(
            "a module's tools/ that a Limen which was stopped had set aside could not be put \
             back ({why}): it is left in {}",
            aside.display()
        )
    };
    let said = std::fs::read_to_string(aside.join(WHERE)).map_err(|e| kept(&e.to_string()))?;
    let said = said.trim();
    // A path under `modules/` and nothing else: names only, the last of
    // them `tools`.
    let inside = Path::new(said);
    let names_only = inside
        .components()
        .all(|part| matches!(part, std::path::Component::Normal(_)));
    if said.is_empty() || !names_only || inside.file_name() != Some("tools".as_ref()) {
        return Err(kept("where it was is not said"));
    }
    let dest = home.join("modules").join(inside);
    if dest.symlink_metadata().is_ok() {
        return Err(kept("the module has a tools/ again"));
    }
    let module = dest.parent().unwrap_or(&dest);
    std::fs::create_dir_all(module)
        .and_then(|()| std::fs::rename(&tools, &dest))
        .map_err(|e| kept(&e.to_string()))?;
    Ok(Some(format!(
        "{}: its tools/, which a Limen that was stopped had set aside, was put back",
        module
            .strip_prefix(home.join("modules"))
            .unwrap_or(module)
            .display()
    )))
}

/// Whether the process `pid` is running — this one included. One that
/// cannot be told is taken to be: nothing of it is cleared.
pub(crate) fn running(pid: u32) -> bool {
    if pid == std::process::id() {
        return true;
    }
    #[cfg(unix)]
    {
        unsafe extern "C" {
            fn kill(pid: i32, signal: i32) -> i32;
        }
        let Ok(pid) = i32::try_from(pid) else {
            return false;
        };
        // SAFETY: signal 0 sends nothing; it only says whether there is
        // such a process.
        if unsafe { kill(pid, 0) } == 0 {
            return true;
        }
        // "No such process" is the one answer that says it is gone;
        // "not permitted" is a process of another user's.
        const ESRCH: i32 = 3;
        std::io::Error::last_os_error().raw_os_error() != Some(ESRCH)
    }
    #[cfg(windows)]
    {
        use std::ffi::c_void;
        #[link(name = "kernel32")]
        unsafe extern "system" {
            fn OpenProcess(access: u32, inherit: i32, pid: u32) -> *mut c_void;
            fn GetExitCodeProcess(process: *mut c_void, code: *mut u32) -> i32;
            fn CloseHandle(handle: *mut c_void) -> i32;
        }
        const PROCESS_QUERY_LIMITED_INFORMATION: u32 = 0x1000;
        const STILL_ACTIVE: u32 = 259;
        const ERROR_INVALID_PARAMETER: i32 = 87;
        // SAFETY: the handle is checked, used for one query and closed.
        unsafe {
            let process = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
            if process.is_null() {
                // "No such process" is the one answer that says it is
                // gone; anything else — not permitted — is a process.
                return std::io::Error::last_os_error().raw_os_error()
                    != Some(ERROR_INVALID_PARAMETER);
            }
            let mut code = 0u32;
            let told = GetExitCodeProcess(process, &mut code) != 0;
            CloseHandle(process);
            !told || code == STILL_ACTIVE
        }
    }
    #[cfg(not(any(unix, windows)))]
    {
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_names_say_which_process_made_them() {
        assert_eq!(writer_of(".limen.lock.4242.tmp"), Some(4242));
        assert_eq!(writer_of(".revocations.json.7.tmp"), Some(7));
        for not in [
            "limen.lock.4242.tmp",
            ".limen.lock.tmp",
            ".limen.lock.x1.tmp",
            ".limen.lock.4242.tmp.bak",
            "..4242.tmp",
            ".limen.lock.0.tmp",
            ".tmp",
        ] {
            assert_eq!(writer_of(not), None, "{not}");
        }
        assert_eq!(fetcher_of("4242-0"), Some((4242, Kind::Fetched)));
        assert_eq!(fetcher_of("4242-17-tools"), Some((4242, Kind::Tools)));
        for not in [
            "4242",
            "4242-",
            "x-0",
            "4242-0-other",
            "4242-0-tools-x",
            "-0",
            "0-1",
        ] {
            assert_eq!(fetcher_of(not), None, "{not}");
        }
    }

    #[test]
    fn a_process_is_running_or_it_is_not() {
        assert!(running(std::process::id()));
        // One that ran and was waited for is gone.
        let exe = std::env::current_exe().unwrap();
        let mut child = std::process::Command::new(exe)
            .arg("--list")
            .stdout(std::process::Stdio::null())
            .spawn()
            .unwrap();
        let pid = child.id();
        child.wait().unwrap();
        assert!(!running(pid));
    }
}
