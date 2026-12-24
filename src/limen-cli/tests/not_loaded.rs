//! A module that is here and cannot be loaded is said to be so, with the
//! reason: by the commands that list the modules, and by the one that was
//! asked to run it.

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

fn limen(home: &Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_limen-cli"))
        .args(args)
        .env("LIMEN_HOME", home)
        .env("LIMEN_WEBSITE_URL", "http://127.0.0.1:9")
        .current_dir(home)
        .output()
        .unwrap()
}

fn module(home: &Path, name: &str, manifest: &str) {
    let dir = home.join("modules/local").join(name);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("limen.toml"), manifest).unwrap();
    std::fs::write(dir.join("main.py"), "").unwrap();
}

#[test]
fn a_module_that_cannot_be_loaded_is_named_with_the_reason() {
    let home = tmp("not-loaded");
    // A manifest that is no manifest, and a module that needs a capability
    // nobody here provides.
    module(&home, "broken", "[module");
    module(
        &home,
        "nocap",
        "[module]\nname = \"nocap\"\nversion = \"1.0.0\"\nlanguage = \"python\"\n\
         entry = \"main.py\"\n\n[provides]\ncapabilities = [\"nocap\"]\n\n\
         [requires]\ncapabilities = { \"absent.cap\" = \"*\" }\n",
    );
    module(
        &home,
        "fine",
        "[module]\nname = \"fine\"\nversion = \"1.0.0\"\nlanguage = \"python\"\n\
         entry = \"main.py\"\n\n[provides]\ncapabilities = [\"fine\"]\n",
    );

    for command in ["modules", "permissions"] {
        let out = limen(&home, &[command]);
        let said = String::from_utf8_lossy(&out.stdout);
        assert!(out.status.success(), "{command}: {said}");
        assert!(said.contains("not loaded (2):"), "{command}: {said}");
        assert!(said.contains("  broken: "), "{command}: {said}");
        assert!(
            said.lines()
                .any(|line| line.starts_with("  nocap: ") && line.contains("absent.cap")),
            "{command}: {said}"
        );
        assert!(!said.contains("  fine: "), "{command}: {said}");
    }

    // Asked to run it: why there is no such capability.
    for args in [
        ["run", "broken", "x"].as_slice(),
        &["run", "nocap", "version"],
        &["describe", "nocap"],
    ] {
        let out = limen(&home, args);
        let said = String::from_utf8_lossy(&out.stderr);
        assert!(!out.status.success(), "{args:?}");
        assert!(
            said.contains("not loaded")
                && said.contains("  broken: ")
                && said.contains("absent.cap"),
            "{args:?}: {said}"
        );
    }

    // Asked to trust it: that it is there, and why it is not a module.
    let out = limen(&home, &["trust", "broken"]);
    let said = String::from_utf8_lossy(&out.stderr);
    assert!(!out.status.success());
    assert!(
        said.contains("module broken is here and cannot be loaded"),
        "{said}"
    );

    // With nothing wrong, nothing is added.
    let clean = tmp("all-loaded");
    module(
        &clean,
        "fine",
        "[module]\nname = \"fine\"\nversion = \"1.0.0\"\nlanguage = \"python\"\n\
         entry = \"main.py\"\n\n[provides]\ncapabilities = [\"fine\"]\n",
    );
    let out = limen(&clean, &["modules"]);
    let said = String::from_utf8_lossy(&out.stdout);
    assert!(
        out.status.success() && !said.contains("not loaded"),
        "{said}"
    );
}
