//! What is in the folder of a module from the website and was not
//! installed with it: `node_modules`, `target`, `.git`, `__pycache__` at
//! any depth. No digest covers them, and what is in them is used — Node
//! takes `node_modules/limen` before Limen's own SDK. Such a module is not
//! what was installed: modified, and not loaded. `tools/` at its root is
//! the module's own; the user's own copies are as they like.

mod support;

use limen_registry::*;
use limen_sign::testing::Signer;
use std::path::{Path, PathBuf};
use support::{Org, copy, module, signed_as, site, team_keys, tmp};

fn loaded(home: &Path) -> Vec<String> {
    let modules = home.join("modules");
    let mut dirs: Vec<String> = loadable(home, None)
        .dirs
        .iter()
        .map(|dir| {
            dir.strip_prefix(&modules)
                .unwrap()
                .to_string_lossy()
                .replace('\\', "/")
        })
        .collect();
    dirs.sort();
    dirs
}

fn status(reg: &Registry, full: &str) -> VerifyItem {
    let mut all = reg.verify().unwrap();
    let at = all.iter().position(|item| item.full_name == full).unwrap();
    all.remove(at)
}

fn put(file: PathBuf, text: &str) {
    std::fs::create_dir_all(file.parent().unwrap()).unwrap();
    std::fs::write(file, text).unwrap();
}

/// A home with the team's `pl-team` and org1's `pl-org`, both from the
/// website, and the user's own `pl-mine`.
fn home(tag: &str) -> (PathBuf, Registry) {
    let (_held, web) = site();
    let home = tmp(tag);
    set_registry_cache_dir(home.clone());
    set_website(Some(web.site_api()));
    web.open_to_anybody();
    web.revoked(&[]);
    web.catalogue(&[("pl-team", "", "1.0.0")]);
    web.release("pl-team", "", "1.0.0", &module("pl-team", "1.0.0"));
    let org1 = Org::new("org1", "Org One");
    let key = Signer::new("org1");
    web.keys_of(&org1, &[(&key, "active")]);
    let dir = tmp("pl-tree");
    copy(&module("pl-org", "1.0.0"), &dir);
    let signature = signed_as(&key, "org1", &dir);
    web.publish_of(&org1, "pl-org", "1.0.0", &dir, Some(&signature));
    let reg = Registry::new(&home)
        .with_keys(team_keys())
        .agreeing(Agreement {
            workspace_id: org1.id.clone(),
            fingerprints: vec![key.fingerprint.to_string()],
        });
    reg.add("pl-team").unwrap();
    reg.add("org1/pl-org").unwrap();
    let mine = module("pl-mine", "0.1.0");
    reg.add(mine.to_str().unwrap()).unwrap();
    (home, reg)
}

const ALL: [&str; 3] = [
    "barracuda/pl-team/1.0.0",
    "local/pl-mine",
    "org1/pl-org/1.0.0",
];

/// `node_modules/limen` put into a module from the website — Node would
/// load it in place of Limen's SDK: the module is modified, in `verify`
/// and in the list, and is not loaded, whoever's it is. With the directory
/// deleted it is what was installed again. The same for `target`, `.git`,
/// and at any depth.
#[test]
fn a_planted_node_modules_makes_the_module_modified_and_it_is_not_loaded() {
    let (home, reg) = home("pl-node");
    assert_eq!(loaded(&home), ALL);
    let entry_of = |id: &str| {
        reg.list()
            .unwrap()
            .into_iter()
            .find(|e| e.id() == id)
            .unwrap()
    };
    assert_eq!(reg.standing(&entry_of("pl-team")), Standing::Official);

    for (full, id, dir) in [
        ("barracuda/pl-team", "pl-team", "barracuda/pl-team/1.0.0"),
        ("org1/pl-org", "org1/pl-org", "org1/pl-org/1.0.0"),
    ] {
        let dir = home.join("modules").join(dir);
        for planted in [
            "node_modules/limen/index.js",
            "lib/deep/node_modules/x/index.js",
            "target/debug/x",
            ".git/config",
            "src/.git/config",
        ] {
            let what = planted.split_inclusive('/').take_while(|part| {
                !["limen/", "x/", "debug/"].contains(part) && part.ends_with('/')
            });
            let what: String = what.collect();
            put(dir.join(planted), "module.exports = {}");
            let top = dir.join(planted.split('/').next().unwrap());

            let there = loadable(&home, None);
            assert!(
                !loaded(&home).iter().any(|d| d.starts_with(full)),
                "{planted}"
            );
            assert_eq!(there.changed, [(id.to_string(), what.clone())]);
            assert!(
                there.notes.iter().any(|note| note
                    == &format!(
                        "{id} 1.0.0 is installed and not loaded: its folder holds {what}, \
                         which was not installed with it. Delete that directory, and the \
                         module is loaded again"
                    )),
                "{:?}",
                there.notes
            );
            assert_eq!(
                status(&reg, full).status,
                VerifyStatus::Added { what: what.clone() }
            );
            assert_eq!(reg.standing(&entry_of(id)), Standing::Modified);
            // The others are as they were.
            assert_eq!(loaded(&home).len(), 2);

            std::fs::remove_dir_all(&top).unwrap();
            assert_eq!(loaded(&home), ALL);
            assert_eq!(status(&reg, full).status, VerifyStatus::Ok);
        }
    }
    assert_eq!(reg.standing(&entry_of("pl-team")), Standing::Official);
    assert_eq!(reg.standing(&entry_of("org1/pl-org")), Standing::ThirdParty);
}

/// `__pycache__` that an earlier Limen let Python write beside the
/// sources is in every home it left: it is removed from the modules that
/// came from the website, at any depth, and nothing is said of it. A
/// compiled file planted there goes the same way, and is never run.
#[test]
fn an_old_pycache_is_removed_and_not_reported() {
    let (home, reg) = home("pl-pyc");
    let team = home.join("modules/barracuda/pl-team/1.0.0");
    let org = home.join("modules/org1/pl-org/1.0.0");
    for dir in [&team, &org] {
        put(dir.join("__pycache__/main.cpython-313.pyc"), "compiled");
        put(dir.join("pkg/__pycache__/x.cpython-313.pyc"), "compiled");
    }
    let there = loadable(&home, None);
    assert_eq!(loaded(&home), ALL);
    assert!(
        there.changed.is_empty() && there.notes.is_empty(),
        "{:?}",
        there.notes
    );
    for dir in [&team, &org] {
        assert!(!dir.join("__pycache__").exists());
        assert!(!dir.join("pkg/__pycache__").exists());
    }
    // By `verify` alone, too, with nothing loaded before it.
    put(team.join("__pycache__/main.cpython-313.pyc"), "compiled");
    assert_eq!(status(&reg, "barracuda/pl-team").status, VerifyStatus::Ok);
    assert!(!team.join("__pycache__").exists());
    // And by the list.
    put(team.join("__pycache__/main.cpython-313.pyc"), "compiled");
    let entry = reg
        .list()
        .unwrap()
        .into_iter()
        .find(|e| e.id() == "pl-team")
        .unwrap();
    assert_eq!(reg.standing(&entry), Standing::Official);
    assert!(!team.join("__pycache__").exists());
}

/// `tools/` at the module's root is where it keeps what it fetches for
/// itself: not a change, and `verify` says that Limen does not check it.
/// A `tools` anywhere deeper is like the rest.
#[test]
fn tools_at_the_root_is_the_modules_own_and_deeper_is_not() {
    let (home, reg) = home("pl-tools");
    let team = home.join("modules/barracuda/pl-team/1.0.0");
    assert!(!status(&reg, "barracuda/pl-team").fetched_tools);
    // Empty: nothing to say.
    std::fs::create_dir_all(team.join("tools")).unwrap();
    assert!(!status(&reg, "barracuda/pl-team").fetched_tools);
    // With files — whatever they are, and whatever is among them.
    put(team.join("tools/loki/loki.bin"), "fetched");
    put(team.join("tools/node_modules/x/index.js"), "fetched");
    put(team.join("tools/__pycache__/x.pyc"), "fetched");
    let item = status(&reg, "barracuda/pl-team");
    assert_eq!(item.status, VerifyStatus::Ok);
    assert!(item.fetched_tools);
    assert_eq!(loaded(&home), ALL);
    assert!(loadable(&home, None).notes.is_empty());
    assert!(
        team.join("tools/__pycache__/x.pyc").is_file(),
        "not looked into"
    );

    // Deeper: not the module's own place.
    put(team.join("lib/tools/x.bin"), "planted");
    assert_eq!(
        status(&reg, "barracuda/pl-team").status,
        VerifyStatus::Added {
            what: "lib/tools/".into()
        }
    );
    assert_eq!(
        loaded(&home),
        ["local/pl-mine", "org1/pl-org/1.0.0"],
        "not loaded"
    );
    std::fs::remove_dir_all(team.join("lib")).unwrap();
    assert_eq!(loaded(&home), ALL);
}

/// The user's own copy is theirs: `node_modules` and `__pycache__` are
/// what a developer has there. Nothing is removed, and it is loaded.
#[test]
fn the_users_own_module_keeps_its_node_modules_and_pycache() {
    let (home, reg) = home("pl-own");
    let mine = home.join("modules/local/pl-mine");
    put(mine.join("node_modules/limen/index.js"), "mine");
    put(mine.join("__pycache__/main.cpython-313.pyc"), "mine");
    put(mine.join(".git/config"), "mine");
    put(mine.join("target/x"), "mine");
    let there = loadable(&home, None);
    assert_eq!(loaded(&home), ALL);
    assert!(
        there.changed.is_empty() && there.notes.is_empty(),
        "{:?}",
        there.notes
    );
    assert_eq!(status(&reg, "local/pl-mine").status, VerifyStatus::Ok);
    let entry = reg
        .list()
        .unwrap()
        .into_iter()
        .find(|e| e.name == "pl-mine")
        .unwrap();
    assert_eq!(reg.standing(&entry), Standing::Local);
    for kept in [
        "node_modules/limen/index.js",
        "__pycache__/main.cpython-313.pyc",
        ".git/config",
        "target/x",
    ] {
        assert!(mine.join(kept).is_file(), "{kept}");
    }
}
