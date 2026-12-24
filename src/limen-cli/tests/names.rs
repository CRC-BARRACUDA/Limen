//! A module is named to a command as the listings name it: by its name, or
//! by its full name; and a parameter that cannot be used is refused, not
//! dropped.

use std::path::{Path, PathBuf};
use std::process::{Command, Output};

fn tmp(tag: &str) -> PathBuf {
    static N: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let dir = std::env::temp_dir().join(format!(
        "limen-cli-{}-{tag}-{}",
        std::process::id(),
        N.fetch_add(1, std::sync::atomic::Ordering::SeqCst)
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn limen(home: &Path, args: &[&str]) -> (Output, String) {
    let out = Command::new(env!("CARGO_BIN_EXE_limen-cli"))
        .args(args)
        .env("LIMEN_HOME", home)
        .env("LIMEN_WEBSITE_URL", "http://127.0.0.1:9")
        .current_dir(home)
        .output()
        .unwrap();
    let said = [out.stdout.as_slice(), out.stderr.as_slice()].concat();
    (out, String::from_utf8_lossy(&said).into_owned())
}

/// A home with the user's own module `name-b` in `local/dir-a`, which may
/// spawn processes.
fn home() -> PathBuf {
    let home = tmp("names");
    let dir = home.join("modules/local/dir-a");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(
        dir.join("limen.toml"),
        "[module]\nname = \"name-b\"\nversion = \"1.0.0\"\nlanguage = \"python\"\n\
         entry = \"main.py\"\n\n[provides]\ncapabilities = [\"name-b\"]\n\n\
         [permissions]\nsubprocess = true\n",
    )
    .unwrap();
    std::fs::write(dir.join("main.py"), "").unwrap();
    home
}

#[test]
fn a_module_in_a_directory_of_another_name_is_removed_by_the_directory() {
    let home = home();
    // By the name inside it: told which directory it is, and nothing goes.
    let (out, said) = limen(&home, &["remove", "name-b"]);
    assert!(!out.status.success(), "{said}");
    assert!(
        said.contains("name-b is your own module in local/dir-a")
            && said.contains("limen-cli remove local/dir-a"),
        "{said}"
    );
    assert!(home.join("modules/local/dir-a/limen.toml").is_file());
    // By what it was told.
    let (out, said) = limen(&home, &["remove", "local/dir-a"]);
    assert!(
        out.status.success() && said.contains("removed local/dir-a"),
        "{said}"
    );
    assert!(!home.join("modules/local/dir-a").exists());
}

#[test]
fn trust_takes_a_full_name() {
    let home = home();
    let (out, said) = limen(&home, &["trust", "local/name-b"]);
    assert!(
        out.status.success() && said.contains("trusted name-b"),
        "{said}"
    );
    let (_, said) = limen(&home, &["permissions"]);
    assert!(
        said.lines()
            .any(|l| l.starts_with("name-b") && l.contains("trusted")),
        "{said}"
    );
    // Another owner's module of that name is not this one.
    let (out, said) = limen(&home, &["trust", "barracuda/name-b"]);
    assert!(
        !out.status.success() && said.contains("not found"),
        "{said}"
    );
    let (out, said) = limen(&home, &["untrust", "local/name-b"]);
    assert!(
        out.status.success() && said.contains("untrusted name-b"),
        "{said}"
    );
}

#[test]
fn parameters_that_are_not_an_object_are_refused() {
    let home = home();
    for args in [
        ["run", "name-b", "x", "--params", "[1]", "--target", "a"].as_slice(),
        &["run", "name-b", "x", "--params", "7"],
    ] {
        let (out, said) = limen(&home, args);
        assert!(!out.status.success(), "{said}");
        assert!(
            said.contains("--params must be a JSON object") && said.contains("nothing was run"),
            "{args:?}: {said}"
        );
    }
}
