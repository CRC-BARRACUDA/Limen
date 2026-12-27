//! What a module is, read from its manifest.

use std::collections::BTreeMap;
use std::path::PathBuf;

use limen_proto::{Language, Permissions};
use limen_host::*;

use crate::runtimes::Runtime;

fn spec(launch: Launch) -> ModuleSpec {
    ModuleSpec {
        name: "m".into(),
        owner: None,
        display_name: None,
        version: "0".into(),
        description: None,
        authors: vec![],
        tags: vec![],
        repo: None,
        os: vec![],
        capabilities: vec![],
        requires: BTreeMap::new(),
        optional: BTreeMap::new(),
        optional_deps: BTreeMap::new(),
        permissions: Permissions::default(),
        language: Language::Native,
        launch,
        cwd: PathBuf::from("."),
    }
}

#[test]
fn is_native_lib_only_for_in_process_libraries() {
    // Only a dynamic library loaded in-process needs a restart to update.
    assert!(spec(Launch::Native("lib.so".into())).is_native_lib());
    // A compiled RPC binary runs as a subprocess — no restart needed.
    assert!(!spec(Launch::Binary("bin".into())).is_native_lib());
    // A scripted module re-runs its source — no restart needed.
    assert!(!spec(Launch::Script {
        runtime: Runtime::Python,
        script: "m.py".into(),
    })
    .is_native_lib());
}

/// Write a module folder holding only a manifest, under a name of its own.
fn manifest_only(test: &str, toml: &str) -> PathBuf {
    let dir = std::env::temp_dir().join("limen-host-tests").join(test);
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("limen.toml"), toml).unwrap();
    dir
}

const WONTSTART: &str = r#"
[module]
name = "wontstart"
version = "0.1.0"
language = "native"
entry = "wontstart"
abi = "native"

[provides]
capabilities = ["wontstart.demo"]
"#;

/// A module whose library was never built is still a module. It used to abort
/// the load: `from_manifest_dir` returned the error, `Host::load` passed it up,
/// and the GUI showed a fatal screen — one un-built folder and the whole app
/// had no modules at all.
#[test]
fn a_module_with_no_library_is_listed_rather_than_fatal() {
    let dir = manifest_only("no_library", WONTSTART);
    let spec = ModuleSpec::from_manifest_dir(&dir).expect("the manifest reads fine");

    assert_eq!(spec.name, "wontstart");
    assert_eq!(spec.capabilities, vec!["wontstart.demo".to_string()]);
    match &spec.launch {
        Launch::Unavailable(why) => {
            assert!(why.contains("could not find native library"), "{why}");
        }
        other => panic!("expected Unavailable, got {other:?}"),
    }
    // It is not a library that can be loaded, so nothing offers to hot-swap it.
    assert!(!spec.is_native_lib());
}

/// And loading a folder of modules survives both ways a module can be broken.
/// This used to return `Err`, which the GUI turns into a fatal screen: an app
/// with no modules at all because one of them was mid-update.
#[test]
fn one_broken_module_does_not_take_the_others_with_it() {
    let unbuilt = manifest_only("isolation_broken", WONTSTART);
    let unreadable = manifest_only("isolation_unreadable", "this is not toml {{{");

    let host = Host::load(&[unbuilt, unreadable]).expect("load must not fail");

    // An unparseable manifest yields no module at all, so it is recorded now,
    // under the only name there is — its folder's.
    let failed = host.failed_modules();
    assert!(
        failed.contains_key("isolation_unreadable"),
        "recorded by folder name: {failed:?}"
    );
    assert!(failed["isolation_unreadable"].contains("TOML parse error"));

    // A manifest that reads but has no library still describes a module, so it
    // is listed — carrying the reason it cannot run, which `start` records.
    let listed = host.module_specs();
    let spec = listed
        .iter()
        .find(|s| s.name == "wontstart")
        .expect("the un-built module is still listed");
    assert!(matches!(spec.launch, Launch::Unavailable(_)));
}

/// A module that asks for a newer Limen than this one is listed, never
/// started, and says which Limen it needs.
#[test]
fn a_module_for_another_limen_is_not_loaded_and_says_which_it_needs() {
    limen_proto::set_limen_version(Some("1.0.0"));
    let of = |test: &str, limen: &str| {
        let dir = manifest_only(
            test,
            &format!(
                "[module]\nname = \"{test}\"\nversion = \"3.1.0\"\nlanguage = \"python\"\nentry = \"main.py\"\n{limen}"
            ),
        );
        std::fs::write(dir.join("main.py"), "").unwrap();
        dir
    };
    let newer = of("limen-newer", "limen = \">=1.2.0\"\n");
    let this = of("limen-this", "limen = \">=1.0.0\"\n");
    let any = of("limen-any", "");

    let spec = ModuleSpec::from_manifest_dir(&newer).unwrap();
    let Launch::Unavailable(why) = &spec.launch else {
        panic!("it would be started: {:?}", spec.launch)
    };
    assert_eq!(
        why,
        "limen-newer 3.1.0 needs Limen >=1.2.0; this is Limen 1.0.0. It was not loaded; update Limen to use it"
    );
    for dir in [&this, &any] {
        let spec = ModuleSpec::from_manifest_dir(dir).unwrap();
        assert!(
            matches!(spec.launch, Launch::Script { .. }),
            "{:?}",
            spec.launch
        );
    }

    // Through the host: it is there to be seen, with the reason, and is
    // not running.
    let mut host = Host::load(std::slice::from_ref(&newer)).unwrap();
    host.set_logger(std::sync::Arc::new(|_: &str| {}));
    host.start().unwrap();
    assert_eq!(host.module_specs().len(), 1);
    assert!(
        host.failed_modules()["limen-newer"].contains("needs Limen >=1.2.0; this is Limen 1.0.0"),
        "{:?}",
        host.failed_modules()
    );
    assert!(host.capabilities().is_empty());
    host.shutdown();

    // The Limen it asks for, or a pre-release of it: started as any other.
    limen_proto::set_limen_version(Some("1.2.0-beta.2"));
    let spec = ModuleSpec::from_manifest_dir(&newer).unwrap();
    assert!(
        matches!(spec.launch, Launch::Script { .. }),
        "{:?}",
        spec.launch
    );
    limen_proto::set_limen_version(None);
}

/// A native module's library is looked for in its build output only when
/// the module is the user's own. In one Limen installed, `target/` is in no
/// digest and under no signature: what is there is not loaded.
#[test]
fn a_library_in_target_is_loaded_only_for_the_users_own_module() {
    let home = std::env::temp_dir().join(format!("limen-host-target-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&home);
    let lib = format!(
        "{}nat{}",
        std::env::consts::DLL_PREFIX,
        std::env::consts::DLL_SUFFIX
    );
    // A module with a library in its build output and none beside its manifest.
    let built = |dir: PathBuf, profile: &str| {
        let out = dir.join("target").join(profile);
        std::fs::create_dir_all(&out).unwrap();
        std::fs::write(dir.join("limen.toml"), "").unwrap();
        std::fs::write(out.join(&lib), b"built here").unwrap();
        dir
    };

    // Installed by Limen: the team's, and an older Limen's from a repository.
    for (place, profile) in [
        ("modules/barracuda/nat/1.0.0", "release"),
        ("modules/barracuda/nat/1.0.0", "debug"),
        ("modules/github/nat/1.0.0", "release"),
    ] {
        let dir = built(home.join(place), profile);
        let err = native_library(&dir, "nat", &home).unwrap_err().to_string();
        assert!(
            err.contains("is not loaded from a module Limen installed"),
            "{place} {profile}: {err}"
        );
        // The file the website published is beside the manifest: that one.
        std::fs::write(dir.join(&lib), b"published").unwrap();
        let found = native_library(&dir, "nat", &home).unwrap();
        assert_eq!(PathBuf::from(found), dir.join(&lib), "{place} {profile}");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    // The user's own: in `local/`, and anywhere outside Limen's modules.
    for place in ["modules/local/nat", "work/nat"] {
        let dir = built(home.join(place), "release");
        let found = native_library(&dir, "nat", &home).unwrap();
        assert_eq!(
            PathBuf::from(found),
            dir.join("target/release").join(&lib),
            "{place}"
        );
    }
    let _ = std::fs::remove_dir_all(&home);
}
