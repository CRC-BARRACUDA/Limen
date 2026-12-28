//! Revoked versions: installed, not loaded, until the user says.

mod support;

use limen_registry::*;
use limen_sign::testing::Signer;
use std::sync::Arc;
use support::{Bearer, Fake, Org, copy, module, signed_as, site, team_keys, tmp};

const DEV: &str = "id-dev";

/// A module's tree whose one file says what it is.
fn tree(name: &str, version: &str, whose: &str) -> std::path::PathBuf {
    let dir = tmp(&format!("rv-tree-{whose}-{name}-{version}"));
    copy(&module(name, version), &dir);
    std::fs::write(
        dir.join("main.py"),
        format!("# {whose}'s {name} {version}\n"),
    )
    .unwrap();
    dir
}

/// A registry in `home` that works in the workspace `id` as the one whose
/// token is `token`, having agreed to `org`'s key.
fn member_in(
    home: &std::path::Path,
    id: &str,
    token: &'static str,
    org: &Org,
    key: &Signer,
) -> Registry {
    Registry::new(home)
        .with_keys(team_keys())
        .in_workspace(id, Arc::new(Bearer(token)))
        .agreeing(Agreement {
            workspace_id: org.id.clone(),
            fingerprints: vec![key.fingerprint.to_string()],
        })
}

/// The team's releases of `name`, oldest first; the catalogue has the last.
fn team_releases(web: &Fake, name: &str, versions: &[&str]) {
    for version in versions {
        web.release(name, "", version, &tree(name, version, "team"));
    }
    let offered: Vec<(&str, Option<&str>)> = versions.iter().map(|v| (*v, None)).collect();
    web.offers(name, &offered);
    web.catalogue(&[(name, "", versions.last().unwrap())]);
}

/// What is loaded of Limen's own folder in `workspace`, as
/// `owner/name/version`.
fn loaded(home: &std::path::Path, workspace: Option<&str>) -> Vec<String> {
    let modules = home.join("modules");
    let mut dirs: Vec<String> = loadable(home, workspace)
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

fn line(module: &str, version: &str, choice: Option<Choice>) -> Revoked {
    Revoked {
        module: module.into(),
        version: version.into(),
        by: "platform".into(),
        reason: REVOKED.into(),
        note: "it sends what it reads elsewhere".into(),
        at: "2026-12-28T10:00:00Z".into(),
        from: vec!["public".into()],
        choice,
        undone: false,
    }
}

/// The state itself: a version on the record of revoked ones is
/// installed and not loaded — its files and its place in the lockfile as
/// they were — until the user says to keep it. It is read from the disk,
/// and nothing is asked of anybody for it.
#[test]
fn a_revoked_version_is_installed_and_not_loaded() {
    let (_held, web) = site();
    let home = tmp("rv-state");
    set_registry_cache_dir(home.clone());
    website::let_organizations_through(false);
    web.open_to_anybody();
    web.members_only("/site/api/v1/workspaces/", "member-token");
    let org1 = Org::new("org1", "Org One");
    let key = Signer::new("org1");
    web.keys_of(&org1, &[(&key, "active")]);
    team_releases(web, "rv-plain", &["1.0.0"]);
    let dir = tree("rv-own", "0.3.0", "org1");
    let signature = signed_as(&key, "org1", &dir);
    web.publish_in(
        DEV,
        &org1,
        "rv-own",
        "0.3.0",
        &dir,
        Some(&signature),
        "private",
    );
    let dev = member_in(&home, DEV, "member-token", &org1, &key);
    let nowhere = Registry::new(&home).with_keys(team_keys());
    dev.add("rv-plain").unwrap();
    dev.add("org1/rv-own").unwrap();
    let both = ["barracuda/rv-plain/1.0.0", "org1/rv-own/0.3.0"];
    assert_eq!(loaded(&home, Some(DEV)), both);
    let lock_was = std::fs::read_to_string(home.join("limen.lock")).unwrap();
    let entry = |id: &str| {
        let lock = Lockfile::load(&home.join("limen.lock")).unwrap();
        lock.by_id(id).cloned().unwrap()
    };
    let asked = web.requests("").len();

    // Nothing on record: nothing is stopped.
    assert_eq!(Revocations::load(&home).unwrap(), Revocations::default());
    assert!(dev.revoked(&entry("rv-plain")).is_none() && dev.stopped(&entry("rv-plain")).is_none());

    // The team's module, revoked and not answered about: not loaded, in
    // a workspace and with none. The other module is.
    let mut record = Revocations::default();
    record.revoked.push(line("rv-plain", "1.0.0", None));
    record.save(&home).unwrap();
    assert_eq!(Revocations::load(&home).unwrap(), record);
    assert_eq!(loaded(&home, Some(DEV)), ["org1/rv-own/0.3.0"]);
    assert_eq!(loaded(&home, None), Vec::<String>::new());
    let kept = loadable(&home, Some(DEV));
    assert_eq!(
        kept.stopped,
        [("rv-plain".to_string(), "1.0.0".to_string())]
    );
    assert!(
        kept.notes.iter().any(|n| n
            == "rv-plain 1.0.0 is installed and not loaded: it was revoked: it sends what it \
                reads elsewhere"),
        "{:?}",
        kept.notes
    );
    // Installed: its files are where they were, and so is the lockfile.
    assert!(
        home.join("modules/barracuda/rv-plain/1.0.0/limen.toml")
            .is_file()
    );
    assert_eq!(
        std::fs::read_to_string(home.join("limen.lock")).unwrap(),
        lock_was
    );
    let stopped = dev.stopped(&entry("rv-plain")).expect("stopped");
    assert!(stopped.unanswered() && stopped.stops());
    assert!(nowhere.stopped(&entry("rv-plain")).is_some());
    assert!(dev.stopped(&entry("org1/rv-own")).is_none());
    // Nothing is wrong with the files: it is not "modified" or "missing".
    assert!(!dev.missing(&entry("rv-plain")));

    // "Wait" and an unfinished roll back stop it too. "Keep" does not:
    // it runs, and is still known to be revoked.
    for choice in [Choice::Wait, Choice::RollBack] {
        record.revoked[0].choice = Some(choice);
        record.save(&home).unwrap();
        assert_eq!(loaded(&home, Some(DEV)), ["org1/rv-own/0.3.0"]);
    }
    record.revoked[0].choice = Some(Choice::Keep);
    record.save(&home).unwrap();
    assert_eq!(loaded(&home, Some(DEV)), both);
    assert!(loadable(&home, Some(DEV)).stopped.is_empty());
    let kept = dev.revoked(&entry("rv-plain")).expect("still marked");
    assert!(!kept.stops() && !kept.unanswered());
    assert!(dev.stopped(&entry("rv-plain")).is_none());

    // It is a version that is revoked: another version of the module, or
    // a module of the same name of another owner, is not stopped by it.
    let mut record = Revocations::default();
    record.revoked.push(line("rv-plain", "0.9.0", None));
    record.revoked.push(line("rv-own", "0.3.0", None));
    record.revoked.push(line("org2/rv-own", "0.3.0", None));
    record.save(&home).unwrap();
    assert_eq!(loaded(&home, Some(DEV)), both);
    // An organization's private version: stopped in the workspace that
    // runs it. Where nothing of it runs there is nothing to stop.
    record.revoked.push(line("org1/rv-own", "0.3.0", None));
    record.save(&home).unwrap();
    assert_eq!(loaded(&home, Some(DEV)), ["barracuda/rv-plain/1.0.0"]);
    assert!(dev.stopped(&entry("org1/rv-own")).is_some());
    assert!(nowhere.stopped(&entry("org1/rv-own")).is_none());
    assert!(loadable(&home, None).stopped.is_empty());

    // A record that cannot be read is an error for whoever would change
    // it, and stops nothing: it is not written over as "nothing revoked".
    std::fs::write(home.join("revocations.json"), "{ not json").unwrap();
    assert!(Revocations::load(&home).is_err());
    assert_eq!(loaded(&home, Some(DEV)), both);
    assert_eq!(
        std::fs::read_to_string(home.join("revocations.json")).unwrap(),
        "{ not json"
    );

    // All of that from the disk: the website was not asked once.
    assert_eq!(web.requests("").len(), asked);
}
