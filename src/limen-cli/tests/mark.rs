//! "not checked" is for a module of one of the team's repositories that the
//! website has not been asked about yet. Once it has answered, the mark is
//! what the answer makes it — from the command line as in the window.

#[path = "../../limen-registry/tests/support/mod.rs"]
mod support;

use std::path::Path;
use std::process::Command;

use support::{site, tmp};

fn limen(home: &Path, website: &str, args: &[&str]) -> String {
    let out = Command::new(env!("CARGO_BIN_EXE_limen-cli"))
        .args(args)
        .env("LIMEN_HOME", home)
        .env("LIMEN_WEBSITE_URL", website)
        .current_dir(home)
        .output()
        .unwrap();
    String::from_utf8_lossy(&out.stdout).into_owned()
}

fn mark(listed: &str) -> String {
    let line = listed
        .lines()
        .find(|l| l.starts_with("barracuda/oldmod "))
        .unwrap_or_else(|| panic!("{listed}"));
    line.split_whitespace().collect::<Vec<_>>()[3..].join(" ")
}

#[test]
fn not_checked_goes_once_the_website_has_answered() {
    let (_held, web) = site();
    // As 0.36.0 left it: a module from one of the team's repositories.
    let home = tmp("cli-mark");
    let module = home.join("modules/oldmod");
    std::fs::create_dir_all(&module).unwrap();
    std::fs::write(
        module.join("limen.toml"),
        "[module]\nname = \"oldmod\"\nversion = \"0.4.0\"\nlanguage = \"python\"\n\
         entry = \"main.py\"\n\n[provides]\ncapabilities = [\"oldmod\"]\n",
    )
    .unwrap();
    std::fs::write(module.join("main.py"), "# stub\n").unwrap();
    std::fs::write(
        home.join("limen.lock"),
        "version = 1\n\n[[module]]\nname = \"oldmod\"\nversion = \"0.4.0\"\nsource = \"git\"\n\
         reference = \"CRC-BARRACUDA/limen-oldmod\"\ndigest = \"sha256:00\"\nbranch = \"v0.4.0\"\n\
         commit = \"abc1234\"\n",
    )
    .unwrap();

    // Nobody has been asked: not checked.
    let listed = limen(&home, "http://127.0.0.1:9", &["list"]);
    assert!(mark(&listed).starts_with("not checked"), "{listed}");

    // The website answers, and its catalogue has no `oldmod`.
    web.catalogue(&[("another", "", "1.0.0")]);
    let _ = limen(&home, &web.site_api(), &["update"]);
    let listed = limen(&home, &web.site_api(), &["list"]);
    assert!(mark(&listed).starts_with("from GitHub"), "{listed}");
}
