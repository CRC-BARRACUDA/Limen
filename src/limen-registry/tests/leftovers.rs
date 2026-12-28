//! What a Limen that was killed left behind is cleared at the next start:
//! under the lock, only what a process that is no longer running made, and
//! a module's `tools/` that was set aside is put back, not deleted.

mod support;

use limen_registry::*;
use std::path::{Path, PathBuf};
use support::tmp;

/// The id of a process that ran and is gone.
fn gone() -> u32 {
    let mut child = std::process::Command::new(std::env::current_exe().unwrap())
        .arg("--list")
        .stdout(std::process::Stdio::null())
        .spawn()
        .unwrap();
    let pid = child.id();
    child.wait().unwrap();
    pid
}

fn file(path: &Path, text: &str) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, text).unwrap();
}

/// Everything in `dir`, by name, sorted.
fn names(dir: &Path) -> Vec<String> {
    let mut names: Vec<String> = std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .map(|entry| entry.file_name().to_string_lossy().into_owned())
        .collect();
    names.sort();
    names
}

/// A `tools/` set aside by the process `pid`, as a repair leaves it: where
/// it goes back to, and the directory itself.
fn set_aside(home: &Path, pid: u32, to: &str) -> PathBuf {
    let aside = home.join(format!(".tmp/{pid}-3-tools"));
    file(&aside.join("where"), to);
    file(
        &aside.join("tools/scanner/rules.db"),
        "fetched by the module",
    );
    aside
}

#[test]
fn what_a_killed_limen_left_is_cleared_and_a_running_ones_is_not() {
    let home = tmp("leftovers");
    let dead = gone();
    let mine = std::process::id();
    file(&home.join("limen.lock"), "");
    // A killed one's: a file it was writing, what it was fetching.
    file(
        &home.join(format!(".limen.lock.{dead}.tmp")),
        "half a lockfile",
    );
    file(&home.join(format!(".revocations.json.{dead}.tmp")), "{");
    file(
        &home.join(format!(".tmp/{dead}-0/fetch-0/source.tar.gz")),
        "half",
    );
    file(&home.join(format!(".tmp/{dead}-12/x")), "x");
    // A running one's — this very process — and what is nobody's by name.
    file(
        &home.join(format!(".limen.lock.{mine}.tmp")),
        "being written",
    );
    file(
        &home.join(format!(".tmp/{mine}-0/fetch-0/source.tar.gz")),
        "coming",
    );
    file(&home.join(".tmp/notes"), "not Limen's");
    file(&home.join(".limen.lock.tmp"), "not Limen's");
    file(&home.join("limen.lock.v1"), "kept");

    assert!(clear_leftovers(&home).is_empty(), "nothing to tell");
    assert_eq!(
        names(&home),
        [
            format!(".limen.lock.{mine}.tmp"),
            ".limen.lock.tmp".to_string(),
            ".tmp".to_string(),
            "limen.lock".to_string(),
            "limen.lock.busy".to_string(),
            "limen.lock.v1".to_string(),
        ]
    );
    assert_eq!(
        names(&home.join(".tmp")),
        [format!("{mine}-0"), "notes".to_string()]
    );
    assert_eq!(
        std::fs::read_to_string(home.join(format!(".tmp/{mine}-0/fetch-0/source.tar.gz"))).unwrap(),
        "coming"
    );
}

/// With nothing to clear, nothing is touched: not even the lock's file is
/// made. And `.tmp` goes once it is empty.
#[test]
fn nothing_is_made_where_there_is_nothing_to_clear() {
    let home = tmp("leftovers-none");
    file(&home.join("limen.lock"), "");
    assert!(clear_leftovers(&home).is_empty());
    assert_eq!(names(&home), ["limen.lock"]);
    // A home that is not there is not made.
    let nowhere = home.join("nowhere");
    assert!(clear_leftovers(&nowhere).is_empty());
    assert!(!nowhere.exists());

    file(&home.join(format!(".tmp/{}-0/x", gone())), "x");
    clear_leftovers(&home);
    assert!(!home.join(".tmp").exists(), "{:?}", names(&home));
}

/// Another Limen is changing what is installed: nothing is cleared now, and
/// it is at the next start.
#[test]
fn nothing_is_cleared_while_another_limen_holds_the_lock() {
    let home = tmp("leftovers-held");
    let dead = gone();
    file(&home.join(format!(".limen.lock.{dead}.tmp")), "half");
    file(&home.join(format!(".tmp/{dead}-0/x")), "x");
    let held = hold(&home).unwrap();
    let started = std::time::Instant::now();
    assert!(clear_leftovers(&home).is_empty());
    assert!(
        started.elapsed() < std::time::Duration::from_secs(2),
        "it waited"
    );
    assert!(home.join(format!(".limen.lock.{dead}.tmp")).exists());
    assert!(home.join(format!(".tmp/{dead}-0/x")).exists());
    drop(held);
    clear_leftovers(&home);
    assert!(!home.join(format!(".limen.lock.{dead}.tmp")).exists());
    assert!(!home.join(".tmp").exists());
}

/// A module's `tools/` that a killed repair had set aside is the module's
/// own: put back where it was, not deleted — also when the module's folder
/// is gone with the repair. Where it cannot be put back it is left, and
/// that is said. What a running Limen set aside is left to it.
#[test]
fn a_tools_that_was_set_aside_is_put_back() {
    let home = tmp("leftovers-tools");
    let dead = gone();
    let module = home.join("modules/org1/scan/1.0.0");
    file(&module.join("limen.toml"), "[module]\nname = \"scan\"\n");
    let rules = module.join("tools/scanner/rules.db");

    // Its folder is there, without its tools/.
    let aside = set_aside(&home, dead, "org1/scan/1.0.0/tools");
    let notes = clear_leftovers(&home);
    assert!(
        notes.len() == 1
            && notes[0].contains("scan")
            && notes[0].ends_with(
                "its tools/, which a Limen that was stopped had set aside, was put back"
            ),
        "{notes:?}"
    );
    assert_eq!(
        std::fs::read_to_string(&rules).unwrap(),
        "fetched by the module"
    );
    assert!(module.join("limen.toml").is_file());
    assert!(!aside.exists() && !home.join(".tmp").exists());

    // Its folder went with the repair: made again, to hold it.
    std::fs::remove_dir_all(&module).unwrap();
    set_aside(&home, dead, "org1/scan/1.0.0/tools");
    assert_eq!(clear_leftovers(&home).len(), 1);
    assert_eq!(
        std::fs::read_to_string(&rules).unwrap(),
        "fetched by the module"
    );
    assert!(!home.join(".tmp").exists());

    // The module has a tools/ again: what was set aside is not put over
    // it, and not deleted.
    std::fs::write(&rules, "fetched since").unwrap();
    let aside = set_aside(&home, dead, "org1/scan/1.0.0/tools");
    let notes = clear_leftovers(&home);
    assert!(
        notes.len() == 1
            && notes[0].contains("could not be put back (the module has a tools/ again)")
            && notes[0].contains(&aside.display().to_string()),
        "{notes:?}"
    );
    assert_eq!(std::fs::read_to_string(&rules).unwrap(), "fetched since");
    assert_eq!(
        std::fs::read_to_string(aside.join("tools/scanner/rules.db")).unwrap(),
        "fetched by the module"
    );
    std::fs::remove_dir_all(&aside).unwrap();

    // Where it was is a path under modules/ and nothing else: it is put
    // nowhere else, and is left.
    for to in [
        "../outside/tools",
        "/tmp/elsewhere/tools",
        "org1/scan/1.0.0",
        "",
        "org1/../../x/tools",
    ] {
        let aside = set_aside(&home, dead, to);
        let notes = clear_leftovers(&home);
        assert!(
            notes.len() == 1 && notes[0].contains("where it was is not said"),
            "{to:?}: {notes:?}"
        );
        assert!(aside.join("tools/scanner/rules.db").is_file(), "{to:?}");
        assert!(
            !home.join("outside").exists() && !home.join("x").exists(),
            "{to:?}"
        );
        std::fs::remove_dir_all(&aside).unwrap();
    }

    // Killed before it had moved anything: nothing to put back, cleared.
    let aside = home.join(format!(".tmp/{dead}-4-tools"));
    file(&aside.join("where"), "org1/scan/1.0.0/tools");
    assert!(clear_leftovers(&home).is_empty());
    assert!(!home.join(".tmp").exists());

    // A running Limen's: its own to put back.
    let aside = set_aside(&home, std::process::id(), "org1/other/1.0.0/tools");
    assert!(clear_leftovers(&home).is_empty());
    assert!(aside.join("tools/scanner/rules.db").is_file());
    assert!(!home.join("modules/org1/other").exists());
}

/// It is done where a Limen starts.
#[test]
fn it_is_done_at_start() {
    let home = tmp("leftovers-start");
    let dead = gone();
    file(&home.join(format!(".limen.lock.{dead}.tmp")), "half");
    file(&home.join(format!(".tmp/{dead}-0/x")), "x");
    set_aside(&home, dead, "barracuda/scan/2.0.0/tools");
    prepare(&home).unwrap();
    assert!(!home.join(format!(".limen.lock.{dead}.tmp")).exists());
    assert!(!home.join(".tmp").exists());
    assert!(
        home.join("modules/barracuda/scan/2.0.0/tools/scanner/rules.db")
            .is_file()
    );
}
