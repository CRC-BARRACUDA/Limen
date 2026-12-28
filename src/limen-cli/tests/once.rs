//! A module that is installed and not loaded is said so once by a command,
//! whatever the command.

#[path = "../../limen-registry/tests/support/mod.rs"]
mod support;

use std::path::Path;
use std::process::Command;

use limen_registry::Registry;
use support::{module, revocation, site, team_keys, tmp};

fn limen(home: &Path, args: &[&str]) -> String {
    let out = Command::new(env!("CARGO_BIN_EXE_limen-cli"))
        .args(args)
        .env("LIMEN_HOME", home)
        .env("LIMEN_WEBSITE_URL", "http://127.0.0.1:9")
        .env_remove("LIMEN_TOKEN")
        .current_dir(home)
        .stdin(std::process::Stdio::null())
        .output()
        .unwrap();
    let said = [out.stdout.as_slice(), out.stderr.as_slice()].concat();
    String::from_utf8_lossy(&said).into_owned()
}

const COMMANDS: [&[&str]; 7] = [
    &["list"],
    &["modules"],
    &["permissions"],
    &["describe", "plain"],
    &["run", "plain", "anything"],
    &["prefer"],
    &["trust", "other"],
];

#[test]
fn a_module_that_is_not_loaded_is_said_so_once() {
    let (_held, web) = site();
    let home = tmp("cli-once");
    web.revoked(&[]);
    let reg = Registry::new(&home).with_keys(team_keys());
    for name in ["plain", "other", "gone"] {
        web.catalogue(&[(name, "", "1.0.0")]);
        web.release(name, "", "1.0.0", &module(name, "1.0.0"));
        reg.add(name).unwrap();
    }
    // One with a file edited, one with a directory that was not installed
    // with it, one whose version was revoked.
    std::fs::write(
        home.join("modules/barracuda/plain/1.0.0/main.py"),
        "# edited\n",
    )
    .unwrap();
    std::fs::create_dir_all(home.join("modules/barracuda/other/1.0.0/node_modules/x")).unwrap();
    web.revoked(&[revocation(
        support::TEAM,
        "gone",
        "1.0.0",
        "revoked",
        "it leaks",
    )]);
    reg.check_revocations(limen_registry::Wait::No).unwrap();

    for args in COMMANDS {
        let said = limen(&home, args);
        for told in [
            "plain 1.0.0 is installed and not loaded",
            "other 1.0.0 is installed and not loaded",
            "gone 1.0.0 is installed and not loaded",
        ] {
            assert_eq!(said.matches(told).count(), 1, "{args:?}: {told}\n{said}");
        }
    }
    // `verify` loads nothing and says it in its own words: once, too.
    let said = limen(&home, &["verify"]);
    for told in ["MODIFIED barracuda/plain", "MODIFIED barracuda/other"] {
        assert_eq!(said.matches(told).count(), 1, "{told}\n{said}");
    }
    assert!(!said.contains("is installed and not loaded"), "{said}");
}
