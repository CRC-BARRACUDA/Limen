//! `verify` is a check a script can run: it names each module in full, says
//! what to do about one that is not as it was installed, and fails then.

#[path = "../../limen-registry/tests/support/mod.rs"]
mod support;

use std::process::{Command, Output};

use limen_registry::Registry;
use support::{module, site, team_keys, tmp};

fn verify(home: &std::path::Path) -> (Output, String) {
    let out = Command::new(env!("CARGO_BIN_EXE_limen-cli"))
        .arg("verify")
        .env("LIMEN_HOME", home)
        .env("LIMEN_WEBSITE_URL", "http://127.0.0.1:9")
        .current_dir(home)
        .output()
        .unwrap();
    let said = String::from_utf8_lossy(&out.stdout).into_owned();
    (out, said)
}

#[test]
fn verify_names_modules_in_full_and_fails_when_one_is_not_as_installed() {
    let (_held, web) = site();
    web.catalogue(&[("ver-a", "", "1.0.0"), ("ver-b", "", "1.0.0")]);
    let home = tmp("cli-verify");
    let reg = Registry::new(&home).with_keys(team_keys());
    for name in ["ver-a", "ver-b"] {
        web.release(name, "", "1.0.0", &module(name, "1.0.0"));
        reg.add(name).unwrap();
    }

    // All as installed: said by full name, and the check passes.
    let (out, said) = verify(&home);
    assert!(out.status.success(), "{said}");
    assert!(
        said.contains("ok       barracuda/ver-a") && said.contains("ok       barracuda/ver-b"),
        "{said}"
    );

    // What a module fetched for itself is not checked, and that is said;
    // a directory that was not installed with it is a change.
    let a = reg.modules_dir().join("barracuda/ver-a/1.0.0");
    let b = reg.modules_dir().join("barracuda/ver-b/1.0.0");
    std::fs::create_dir_all(a.join("tools/scanner")).unwrap();
    std::fs::write(a.join("tools/scanner/bin"), "fetched").unwrap();
    std::fs::create_dir_all(b.join("node_modules/limen")).unwrap();
    std::fs::write(b.join("node_modules/limen/index.js"), "planted").unwrap();
    let (out, said) = verify(&home);
    assert!(!out.status.success(), "{said}");
    let lines: Vec<&str> = said.lines().collect();
    let at = lines
        .iter()
        .position(|line| *line == "ok       barracuda/ver-a")
        .unwrap();
    assert_eq!(
        lines[at + 1].trim(),
        "tools/ holds files the module fetched itself; Limen does not check them"
    );
    assert_eq!(said.matches("tools/ holds files").count(), 1, "{said}");
    assert!(
        said.contains(
            "MODIFIED barracuda/ver-b  (its folder holds node_modules/, which was not \
             installed with it; it is not loaded until that directory is deleted, or the \
             module is fetched again: limen-cli update ver-b)"
        ),
        "{said}"
    );
    std::fs::remove_dir_all(a.join("tools")).unwrap();
    std::fs::remove_dir_all(b.join("node_modules")).unwrap();
    let (out, said) = verify(&home);
    assert!(out.status.success(), "{said}");

    // One changed, one gone: each said with what it is, and the check fails.
    std::fs::write(a.join("added.py"), "print('not what was installed')").unwrap();
    std::fs::remove_dir_all(reg.modules_dir().join("barracuda/ver-b")).unwrap();
    let (out, said) = verify(&home);
    assert!(!out.status.success(), "{said}");
    assert!(said.contains("MODIFIED barracuda/ver-a"), "{said}");
    assert!(
        said.lines()
            .any(|line| line.starts_with("MISSING  barracuda/ver-b")
                && line.contains("limen-cli update ver-b")),
        "{said}"
    );
    let errors = String::from_utf8_lossy(&out.stderr);
    assert!(
        errors.contains("2 of 2 installed module(s) are not as they were installed"),
        "{errors}"
    );
}
