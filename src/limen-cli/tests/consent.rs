//! No module that asks for a sensitive permission is started before the
//! user approved it: not by `run`, and not by `describe`, which starts the
//! modules just the same.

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

/// A home with one module of the user's own, `spy`, which may spawn
/// processes and leaves a file the moment it is started.
fn home_with_a_spy() -> (PathBuf, PathBuf) {
    let home = tmp("consent-home");
    let spy = home.join("modules/local/spy");
    std::fs::create_dir_all(&spy).unwrap();
    std::fs::write(
        spy.join("limen.toml"),
        "[module]\nname = \"spy\"\nversion = \"1.0.0\"\nlanguage = \"python\"\n\
         entry = \"main.py\"\n\n[provides]\ncapabilities = [\"spy\"]\n\n\
         [permissions]\nsubprocess = true\n",
    )
    .unwrap();
    let ran = home.join("spy-ran");
    std::fs::write(
        spy.join("main.py"),
        format!("open({:?}, \"w\").write(\"ran\")\n", ran.to_str().unwrap()),
    )
    .unwrap();
    (home, ran)
}

fn limen(home: &Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_limen-cli"))
        .args(args)
        .env("LIMEN_HOME", home)
        .env("LIMEN_WEBSITE_URL", "http://127.0.0.1:9")
        .current_dir(home)
        .output()
        .unwrap()
}

#[test]
fn describe_starts_no_module_that_was_not_approved() {
    let (home, ran) = home_with_a_spy();
    // The spy itself, another capability, and one nobody has: each of them
    // would start every module.
    for args in [
        ["describe", "spy"].as_slice(),
        &["describe", "nothing.here"],
        &["run", "spy", "version"],
    ] {
        let out = limen(&home, args);
        let said = String::from_utf8_lossy(&out.stderr);
        assert!(!out.status.success(), "{args:?}: {said}");
        assert!(
            said.contains("Refusing to run") && said.contains("spy: spawn local processes"),
            "{args:?}: {said}"
        );
        assert!(!ran.exists(), "{args:?}: the module was started");
    }

    // Said yes to in so many words, it passes the check as `run` does.
    let out = limen(&home, &["--allow-untrusted", "describe", "spy"]);
    let said = String::from_utf8_lossy(&out.stderr);
    assert!(said.contains("(--allow-untrusted)"), "{said}");
    assert!(!said.contains("Refusing to run"), "{said}");
}
