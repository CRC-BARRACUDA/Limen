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

    // One changed, one gone: each said with what it is, and the check fails.
    let a = reg.modules_dir().join("barracuda/ver-a/1.0.0");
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
