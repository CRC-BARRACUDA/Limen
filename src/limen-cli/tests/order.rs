//! Of two copies of one module the first in this order runs, never the
//! first by the alphabet: `--modules-dir` as given; or `modules/local/`,
//! the settings' `module_dirs` in their order, what Limen installed; and
//! `./modules` of the current directory last. Limen says which copy runs in
//! place of which.
//!
//! The directories are named so that the alphabet would choose the other
//! copy wherever it can: where it cannot — `./modules` is a relative path,
//! and sorts after every whole one — that is said at the pair.

#[path = "../../limen-registry/tests/support/mod.rs"]
mod support;

use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use limen_registry::Registry;
use support::{site, team_keys, tmp};

/// A copy of the module `dup`, at `version`, in `dir`.
fn copy_at(dir: &Path, version: &str) {
    std::fs::create_dir_all(dir).unwrap();
    std::fs::write(
        dir.join("limen.toml"),
        format!(
            "[module]\nname = \"dup\"\nversion = \"{version}\"\nlanguage = \"python\"\n\
             entry = \"main.py\"\n\n[provides]\ncapabilities = [\"dup\"]\n"
        ),
    )
    .unwrap();
    std::fs::write(dir.join("main.py"), "").unwrap();
}

struct Out {
    ok: bool,
    stdout: String,
    stderr: String,
}

fn limen(home: &Path, cwd: &Path, args: &[&str]) -> Out {
    let out: Output = Command::new(env!("CARGO_BIN_EXE_limen-cli"))
        .args(args)
        .env("LIMEN_HOME", home)
        .env("LIMEN_WEBSITE_URL", "http://127.0.0.1:9")
        .current_dir(cwd)
        .output()
        .unwrap();
    Out {
        ok: out.status.success(),
        stdout: String::from_utf8_lossy(&out.stdout).into_owned(),
        stderr: String::from_utf8_lossy(&out.stderr).into_owned(),
    }
}

/// The version of `dup` that `modules` shows: the copy that runs.
fn runs(out: &Out) -> String {
    assert!(out.ok, "{}", out.stderr);
    let row = out
        .stdout
        .lines()
        .find(|l| l.starts_with("dup "))
        .unwrap_or_else(|| panic!("{}", out.stdout));
    row.split_whitespace().nth(1).unwrap().to_string()
}

/// A base directory with Limen's home `b-home` in it and an empty
/// directory to start Limen in.
fn base(tag: &str) -> (PathBuf, PathBuf, PathBuf) {
    let base = tmp(tag);
    let (home, cwd) = (base.join("b-home"), base.join("cwd"));
    std::fs::create_dir_all(home.join("modules")).unwrap();
    std::fs::create_dir_all(&cwd).unwrap();
    (base, home, cwd)
}

fn settings(home: &Path, dirs: &[&Path]) {
    let dirs: Vec<String> = dirs
        .iter()
        .map(|d| format!("{:?}", d.to_str().unwrap()))
        .collect();
    std::fs::write(
        home.join("settings.json"),
        format!("{{\"module_dirs\":[{}]}}", dirs.join(",")),
    )
    .unwrap();
}

/// 2 before 3: the user's own in `local/` before a directory of the
/// settings. By the alphabet `a-settings` came before `b-home`.
#[test]
fn local_runs_before_a_directory_of_the_settings() {
    let (base, home, cwd) = base("order-2-3");
    let extra = base.join("a-settings");
    copy_at(&extra.join("dup"), "3.0.0");
    copy_at(&home.join("modules/local/dup"), "2.0.0");
    settings(&home, &[&extra]);
    let out = limen(&home, &cwd, &["modules"]);
    assert_eq!(runs(&out), "2.0.0");
    assert!(
        out.stderr.contains(&format!(
            "dup: local/dup (2.0.0) runs in place of {} (3.0.0)",
            extra.join("dup").display()
        )),
        "{}",
        out.stderr
    );
}

/// 3 before 3: the settings' directories in their order. By the alphabet
/// `y-second` came before `z-first`.
#[test]
fn the_settings_directories_run_in_their_order() {
    let (base, home, cwd) = base("order-3-3");
    let (first, second) = (base.join("z-first"), base.join("y-second"));
    copy_at(&first.join("dup"), "3.1.0");
    copy_at(&second.join("dup"), "3.2.0");
    settings(&home, &[&first, &second]);
    let out = limen(&home, &cwd, &["modules"]);
    assert_eq!(runs(&out), "3.1.0");
    assert!(
        out.stderr.contains("(3.1.0) runs in place of"),
        "{}",
        out.stderr
    );
}

/// 3 before 4, and 4 before 5: a directory of the settings before what
/// Limen installed, and that before `./modules`. By the alphabet
/// `b-home/modules/barracuda` came before `c-settings`. (`./modules` is a
/// relative path, which the alphabet put last too: for that pair it cannot
/// be made to disagree.)
#[test]
fn a_settings_directory_runs_before_what_limen_installed_and_that_before_the_current_directory() {
    let (_held, web) = site();
    let (base, home, cwd) = base("order-3-4-5");
    web.catalogue(&[("dup", "", "4.0.0")]);
    let tree = base.join("published");
    copy_at(&tree, "4.0.0");
    web.release("dup", "", "4.0.0", &tree);
    let reg = Registry::new(&home).with_keys(team_keys());
    reg.add("dup").unwrap();
    copy_at(&cwd.join("modules/dup"), "5.0.0");

    // Installed, and a copy in the directory Limen is started in.
    let out = limen(&home, &cwd, &["modules"]);
    assert_eq!(runs(&out), "4.0.0");
    assert!(
        out.stderr
            .contains("dup: barracuda/dup (4.0.0) runs in place of modules/dup (5.0.0)"),
        "{}",
        out.stderr
    );
    let listed = limen(&home, &cwd, &["list"]);
    assert!(!listed.stdout.contains("not run"), "{}", listed.stdout);

    // And a directory of the settings with a copy.
    let extra = base.join("c-settings");
    copy_at(&extra.join("dup"), "3.0.0");
    settings(&home, &[&extra]);
    let out = limen(&home, &cwd, &["modules"]);
    assert_eq!(runs(&out), "3.0.0");
    let said = format!(
        "{} (3.0.0) runs in place of barracuda/dup (4.0.0)",
        extra.join("dup").display()
    );
    assert!(out.stderr.contains(&said), "{}", out.stderr);
    // `list` marks the installed one that does not run.
    let listed = limen(&home, &cwd, &["list"]);
    let row = listed
        .stdout
        .lines()
        .find(|l| l.starts_with("barracuda/dup "))
        .unwrap_or_else(|| panic!("{}", listed.stdout));
    assert!(
        row.contains(&format!(
            "[not run: {} runs in place of it]",
            extra.join("dup").display()
        )),
        "{}",
        listed.stdout
    );
}

/// 1 before 1, and 1 before 5: the directories of `--modules-dir` in the
/// order given, and before `./modules`. By the alphabet `a-two` came
/// before `z-one`. Nothing else is looked in: not `local/`, not the
/// settings' directories.
#[test]
fn the_directories_given_run_in_the_order_given() {
    let (base, home, cwd) = base("order-1-1-5");
    let (one, two, extra) = (
        base.join("z-one"),
        base.join("a-two"),
        base.join("a-settings"),
    );
    copy_at(&one.join("dup"), "1.1.0");
    copy_at(&two.join("dup"), "1.2.0");
    copy_at(&cwd.join("modules/dup"), "5.0.0");
    copy_at(&home.join("modules/local/dup"), "2.0.0");
    copy_at(&extra.join("dup"), "3.0.0");
    settings(&home, &[&extra]);
    let given = [
        "--modules-dir",
        one.to_str().unwrap(),
        "--modules-dir",
        two.to_str().unwrap(),
        "modules",
    ];
    let out = limen(&home, &cwd, &given);
    assert_eq!(runs(&out), "1.1.0");
    for hidden in ["(1.2.0)", "modules/dup (5.0.0)"] {
        assert!(
            out.stderr
                .lines()
                .any(|l| l.contains("(1.1.0) runs in place of") && l.contains(hidden)),
            "{hidden}: {}",
            out.stderr
        );
    }
    assert!(
        !out.stderr.contains("2.0.0") && !out.stderr.contains("3.0.0"),
        "{}",
        out.stderr
    );

    // One that is not there is said, and nothing is done.
    let nowhere = base.join("nowhere");
    let out = limen(
        &home,
        &cwd,
        &["--modules-dir", nowhere.to_str().unwrap(), "modules"],
    );
    assert!(!out.ok);
    assert!(
        out.stderr.contains("--modules-dir") && out.stderr.contains("there is no such directory"),
        "{}",
        out.stderr
    );
}
