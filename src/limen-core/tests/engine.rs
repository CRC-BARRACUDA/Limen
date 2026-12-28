//! Finding modules on disk.

use std::path::PathBuf;
use limen_core::engine::*;
fn tmpdir(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("limen-test-{}-{tag}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn write_module(root: &std::path::Path, name: &str) {
    let dir = root.join(name);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(
        dir.join("limen.toml"),
        format!(
            "[module]\nname = \"{name}\"\nversion = \"0.1.0\"\nlanguage = \"python\"\nentry = \"main.py\"\n"
        ),
    )
    .unwrap();
}

#[test]
fn discovers_module_subdirs_and_skips_missing_roots() {
    let root = tmpdir("root");
    write_module(&root, "alpha");
    write_module(&root, "beta");

    let dirs = collect_module_dirs(&[root.clone(), PathBuf::from("/no/such/dir")]).unwrap();
    assert_eq!(dirs.len(), 2);
    assert!(dirs.iter().all(|d| d.join("limen.toml").is_file()));

    std::fs::remove_dir_all(&root).ok();
}

#[test]
fn treats_a_root_that_is_itself_a_module_as_one_module() {
    let root = tmpdir("single");
    // The root itself holds the manifest.
    std::fs::write(
        root.join("limen.toml"),
        "[module]\nname = \"solo\"\nversion = \"0.1.0\"\nlanguage = \"lua\"\nentry = \"m.lua\"\n",
    )
    .unwrap();

    let dirs = collect_module_dirs(std::slice::from_ref(&root)).unwrap();
    assert_eq!(dirs, vec![root.clone()]);

    std::fs::remove_dir_all(&root).ok();
}

/// In Limen's own `modules/`, what it installed is a directory of versions,
/// and the one that is loaded is the one the lockfile says runs.
#[test]
fn of_an_installed_module_only_the_version_that_runs_is_loaded() {
    use limen_registry::{Installed, LockEntry, LockOwner, Lockfile};
    let home = std::env::temp_dir().join(format!("limen-engine-versions-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&home);
    let modules = home.join("modules");
    let module = |at: &str, name: &str, version: &str| {
        let dir = modules.join(at);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            dir.join("limen.toml"),
            format!("[module]\nname = \"{name}\"\nversion = \"{version}\"\n"),
        )
        .unwrap();
        dir
    };
    let entry = |name: &str, source: &str, active: Option<&str>, versions: &[&str]| LockEntry {
        name: name.into(),
        source: source.into(),
        repo: String::new(),
        path: if source == "path" {
            "/somewhere".into()
        } else {
            String::new()
        },
        active: active.map(str::to_string),
        owner: (source == "website").then_some(LockOwner::Team),
        active_in: [("ws-1".to_string(), "2.0.0".to_string())]
            .into_iter()
            .filter(|_| name == "elsewhere")
            .collect(),
        installed: versions
            .iter()
            .map(|v| Installed {
                version: v.to_string(),
                // The files that are there are the ones installed.
                digest: limen_registry::digest_dir(&modules.join(name).join(v))
                    .unwrap_or_else(|_| "sha256:0".into()),
                signed_by: String::new(),
                fingerprint: String::new(),
                commit: String::new(),
                branch: String::new(),
                only_in: Vec::new(),
            })
            .collect(),
    };

    // Two versions on the disk — an update that could not delete the old
    // one — and the newer is the one that runs.
    module("two/1.0.0", "two", "1.0.0");
    let runs = module("two/1.1.0", "two", "1.1.0");
    // A local copy, and one put there by hand: one level, as ever.
    let local = module("local", "local", "0.1.0");
    let byhand = module("byhand", "byhand", "0.1.0");
    // On the disk, and not in the lockfile: nobody said it runs.
    module("stray/3.0.0", "stray", "3.0.0");
    // Runs in some workspace only: not loaded with none.
    module("elsewhere/2.0.0", "elsewhere", "2.0.0");
    // On record, and its files gone.
    std::fs::create_dir_all(modules.join("gone")).unwrap();
    let mut lock = Lockfile::default();
    lock.upsert(entry("two", "website", Some("1.1.0"), &["1.1.0"]));
    lock.upsert(entry("local", "path", Some("0.1.0"), &["0.1.0"]));
    lock.upsert(entry("elsewhere", "website", None, &["2.0.0"]));
    lock.upsert(entry("gone", "website", Some("1.0.0"), &["1.0.0"]));
    lock.save(&home.join("limen.lock")).unwrap();

    let roots = [modules.clone()];
    let mut expected = vec![byhand.clone(), local.clone(), runs.clone()];
    expected.sort();
    assert_eq!(collect_module_dirs_in(&roots, &home).unwrap(), expected);

    // The same directory given as somebody's extra one — another Limen's
    // home — is read one level deep: the lockfile here says nothing of it.
    let elsewhere =
        std::env::temp_dir().join(format!("limen-engine-other-home-{}", std::process::id()));
    assert_eq!(
        collect_module_dirs_in(&roots, &elsewhere).unwrap(),
        [byhand.clone(), local.clone()]
    );

    // A lockfile this Limen cannot read — a newer one's — names no version:
    // what Limen installed is not loaded, and the rest is.
    std::fs::write(home.join("limen.lock"), "version = 9\n").unwrap();
    assert_eq!(
        collect_module_dirs_in(&roots, &home).unwrap(),
        [byhand, local]
    );
    let _ = std::fs::remove_dir_all(&home);
}
