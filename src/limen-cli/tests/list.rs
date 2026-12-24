//! `list` shows what is installed as it is: a module whose files are gone
//! is missing, not modified, with the way to get it back; and a module the
//! user put into `local/` by hand is listed, since it runs.

#[path = "../../limen-registry/tests/support/mod.rs"]
mod support;

use std::process::Command;

use limen_registry::Registry;
use support::{copy, module, site, team_keys, tmp};

fn list(home: &std::path::Path) -> String {
    let out = Command::new(env!("CARGO_BIN_EXE_limen-cli"))
        .arg("list")
        .env("LIMEN_HOME", home)
        .env("LIMEN_WEBSITE_URL", "http://127.0.0.1:9")
        .current_dir(home)
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8_lossy(&out.stdout).into_owned()
}

#[test]
fn list_shows_a_missing_module_and_one_put_into_local_by_hand() {
    let (_held, web) = site();
    let home = tmp("cli-list");

    // Nothing on record, one module by hand: it is listed.
    copy(
        &module("by-hand", "0.3.0"),
        &home.join("modules/local/mine"),
    );
    let said = list(&home);
    assert!(!said.contains("no modules installed"), "{said}");
    let row = said
        .lines()
        .find(|l| l.starts_with("local/mine "))
        .expect(&said);
    assert!(
        row.contains("0.3.0") && row.contains("local") && row.contains("its name is by-hand"),
        "{said}"
    );

    web.catalogue(&[("lst-a", "", "1.0.0")]);
    let reg = Registry::new(&home).with_keys(team_keys());
    web.release("lst-a", "", "1.0.0", &module("lst-a", "1.0.0"));
    reg.add("lst-a").unwrap();
    let said = list(&home);
    let row = said
        .lines()
        .find(|l| l.starts_with("barracuda/lst-a "))
        .expect(&said);
    assert!(!row.contains("missing"), "{said}");
    assert!(said.lines().any(|l| l.starts_with("local/mine ")), "{said}");

    // Its files gone: missing, and how to get them back.
    std::fs::remove_dir_all(reg.modules_dir().join("barracuda/lst-a")).unwrap();
    let said = list(&home);
    let row = said
        .lines()
        .find(|l| l.starts_with("barracuda/lst-a "))
        .expect(&said);
    assert!(
        row.contains(" missing ") && !row.contains("modified"),
        "{said}"
    );
    assert!(
        said.contains(
            "barracuda/lst-a: its files are gone. Fetch them again: limen-cli update lst-a"
        ),
        "{said}"
    );
}
