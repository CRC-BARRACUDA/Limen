//! `update` over several modules: one that cannot be updated does not stop
//! the others, what became of each is said, and the command fails so that a
//! script sees that something was refused.

#[path = "../../limen-registry/tests/support/mod.rs"]
mod support;

use std::process::Command;

use limen_registry::Registry;
use support::{module, site, team_keys, tmp};

#[test]
fn update_goes_on_past_a_refused_module_says_so_and_fails() {
    let (_held, web) = site();
    web.catalogue(&[("cli-a", "", "1.0.0"), ("cli-b", "", "1.0.0")]);
    let home = tmp("cli-update");
    // Installed as the team's, by a registry that trusts the test's key.
    let reg = Registry::new(&home).with_keys(team_keys());
    for name in ["cli-a", "cli-b"] {
        web.release(name, "", "1.0.0", &module(name, "1.0.0"));
        reg.add(name).unwrap();
    }
    let lock = std::fs::read(reg.lock_path()).unwrap();

    // A newer `cli-a` that the team — whose key the real `limen-cli`
    // trusts, and the test's is not it — did not sign. Nothing newer of
    // `cli-b`.
    web.catalogue(&[("cli-a", "", "2.0.0"), ("cli-b", "", "1.0.0")]);
    web.publish("cli-a", "", "2.0.0", &module("cli-a", "2.0.0"), None, &[]);
    let out = Command::new(env!("CARGO_BIN_EXE_limen-cli"))
        .arg("update")
        .env("LIMEN_HOME", &home)
        .env("LIMEN_WEBSITE_URL", web.site_api())
        .current_dir(&home)
        .output()
        .unwrap();
    let (said, errors) = (
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr),
    );
    assert!(!out.status.success(), "{said}\n{errors}");
    // The other module was gone on with, and what was done is said.
    assert!(said.contains("updated 0 module(s)"), "{said}\n{errors}");
    assert!(
        said.contains("cli-b: nothing newer released"),
        "{said}\n{errors}"
    );
    // The refused one, with why and what to do with a module of one's own.
    assert!(
        errors.contains("not updated: 1 module(s); each is left as it was"),
        "{errors}"
    );
    assert!(
        errors.contains("cli-a: refused: not signed by the Barracuda team"),
        "{errors}"
    );
    assert!(errors.contains("limen-cli add ./dir"), "{errors}");
    assert!(
        errors.contains("1 module(s) could not be updated"),
        "{errors}"
    );
    assert!(!errors.contains("nothing was installed"), "{errors}");
    assert_eq!(std::fs::read(reg.lock_path()).unwrap(), lock);
}
