//! `--allow-unsigned` is gone: a module from the website that the team did
//! not sign is not installed, whatever is passed. A script that still
//! passes it is told so, in words that say what to do instead — before
//! anybody is asked and before anything changes.

use std::path::PathBuf;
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

fn limen(home: &PathBuf, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_limen-cli"))
        .args(args)
        .env("LIMEN_HOME", home)
        // Nothing listens there: an answer that names the website would
        // mean it was asked.
        .env("LIMEN_WEBSITE_URL", "http://127.0.0.1:9")
        .current_dir(home)
        .output()
        .unwrap()
}

#[test]
fn the_flag_of_an_old_script_is_an_error_that_says_what_to_do() {
    let home = tmp("unsigned-home");
    for args in [
        ["add", "sysinfo", "--allow-unsigned"].as_slice(),
        &["add", "--allow-unsigned", "sysinfo"],
        &["update", "--allow-unsigned"],
        &["update", "sysinfo", "--allow-unsigned"],
    ] {
        let out = limen(&home, args);
        let said = String::from_utf8_lossy(&out.stderr);
        assert!(!out.status.success(), "{args:?}: {said}");
        assert!(
            said.contains("--allow-unsigned is no longer supported, and nothing was done"),
            "{args:?}: {said}"
        );
        assert!(
            said.contains("modules/local/") && said.contains("limen-cli add ./dir"),
            "{args:?}: {said}"
        );
        assert!(!said.contains("website is"), "{args:?}: {said}");
        assert!(!home.join("limen.lock").exists(), "{args:?}");
    }

    // It is not offered any more.
    for command in ["add", "update"] {
        let out = limen(&home, &[command, "--help"]);
        let help = String::from_utf8_lossy(&out.stdout);
        assert!(out.status.success() && !help.contains("unsigned"), "{help}");
    }
}
