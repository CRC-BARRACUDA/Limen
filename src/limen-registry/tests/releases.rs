//! What an install takes from a repository: its latest release, by the tag.

mod support;

use limen_registry::*;
use support::{fixture, github, module, test_keys, tmp};

/// A registry in a home of its own, trusting the test key.
fn registry() -> Registry {
    Registry::new(tmp("home")).with_keys(test_keys())
}

#[test]
fn a_branch_ahead_of_its_release_installs_the_release_signed() {
    let slug = "CRC-BARRACUDA/limen-signed-demo";
    let gh = github();
    // The release is what was signed; the branch has since moved on.
    let signature = std::fs::read(fixture("limen-module.asc")).unwrap();
    gh.latest(slug, "v1.2.3");
    gh.release(slug, "v1.2.3", &fixture("signed-module"), &[("limen-module.asc", signature)]);
    gh.branch(slug, &module("signed-demo", "1.3.0"));

    let reg = registry();
    let report = reg.add(slug).unwrap();
    let entry = &report.installed[0];
    assert_eq!(
        (entry.name.as_str(), entry.version()),
        ("signed-demo", "1.2.3")
    );
    assert_eq!(
        entry.signed_by(),
        "test team",
        "the release's files are the signed ones"
    );
    assert_eq!(
        entry.branch(),
        "v1.2.3",
        "the lockfile keeps the tag it came from"
    );
    assert_eq!(entry.commit(), "abc1234");
    assert_eq!(report.notes, ["signed-demo: release v1.2.3"]);
    assert!(
        !gh.asked(slug).iter().any(|p| p.ends_with("/tarball")),
        "the branch tip is never fetched: {:?}",
        gh.asked(slug)
    );
}

#[test]
fn an_update_moves_to_a_newer_release_and_only_to_one() {
    let slug = "someone/limen-mover";
    let gh = github();
    gh.latest(slug, "v0.1.0");
    gh.release(slug, "v0.1.0", &module("mover", "0.1.0"), &[]);
    let reg = registry().accept_unsigned(true);
    assert_eq!(reg.add(slug).unwrap().installed[0].version(), "0.1.0");

    // Nothing newer: nothing fetched, nothing installed, and it says so.
    let before = gh.asked(slug).len();
    let report = reg.update(Some("mover")).unwrap();
    assert!(report.installed.is_empty());
    assert_eq!(report.notes, ["mover: nothing newer released"]);
    assert_eq!(gh.asked(slug).len(), before + 1, "one question, no download");

    // A newer release: taken.
    gh.latest(slug, "v0.2.0");
    gh.release(slug, "v0.2.0", &module("mover", "0.2.0"), &[]);
    let report = reg.update(Some("mover")).unwrap();
    assert_eq!(report.installed[0].version(), "0.2.0");
    assert_eq!(report.installed[0].branch(), "v0.2.0");

    // GitHub behind what is installed: not an update.
    gh.latest(slug, "v0.1.0");
    assert!(reg.update(Some("mover")).unwrap().installed.is_empty(), "never downwards");
    assert_eq!(reg.list().unwrap()[0].version(), "0.2.0");
}

#[test]
fn a_version_installed_from_a_branch_is_put_on_its_release() {
    let slug = "someone/limen-late";
    let gh = github();
    gh.branch(slug, &module("late", "0.1.0"));
    let reg = registry().accept_unsigned(true);
    let report = reg.add(slug).unwrap();
    assert_eq!(report.notes, ["late: branch main, no releases"]);
    assert_eq!(report.installed[0].branch(), "main");

    // With no release, an update re-reads the branch, as it always has.
    assert_eq!(reg.update(Some("late")).unwrap().installed.len(), 1);

    // Its first release, of the version already installed: moved onto it.
    gh.latest(slug, "v0.1.0");
    gh.release(slug, "v0.1.0", &module("late", "0.1.0"), &[]);
    assert_eq!(
        reg.update(Some("late")).unwrap().installed[0].branch(),
        "v0.1.0"
    );
    // And an older first release would not have been.
    gh.latest(slug, "v0.0.9");
    assert!(reg.update(Some("late")).unwrap().installed.is_empty());
}

#[test]
fn a_release_that_carries_another_version_is_refused_for_the_team() {
    let gh = github();
    for slug in ["CRC-BARRACUDA/limen-broken", "someone/limen-broken"] {
        gh.latest(slug, "v0.2.0");
        gh.release(slug, "v0.2.0", &module("broken", "0.1.9"), &[]);
    }
    let reg = registry().accept_unsigned(true);
    let err = format!("{:#}", reg.add("CRC-BARRACUDA/limen-broken").unwrap_err());
    assert!(err.contains("v0.2.0") && err.contains("0.1.9") && err.contains("broken release"), "{err}");
    assert!(reg.list().unwrap().is_empty(), "nothing was installed");
    // Somebody else's releases are theirs to get right.
    assert_eq!(
        reg.add("someone/limen-broken").unwrap().installed[0].version(),
        "0.1.9"
    );
}

#[test]
fn the_teams_module_with_no_release_is_not_taken_from_the_branch() {
    let slug = "CRC-BARRACUDA/limen-unreleased";
    let gh = github();
    gh.branch(slug, &module("unreleased", "0.1.0"));
    let reg = registry().accept_unsigned(true);
    let err = format!("{:#}", reg.add(slug).unwrap_err());
    assert!(err.contains("not released on GitHub yet"), "{err}");
    assert!(!gh.asked(slug).iter().any(|p| p.contains("/tarball")), "{:?}", gh.asked(slug));
    // Asked for by name, a branch is still a branch.
    gh.source(slug, "main", &module("unreleased", "0.1.0"));
    assert_eq!(
        reg.add(&format!("{slug}@main")).unwrap().installed[0].branch(),
        "main"
    );
}

#[test]
fn github_not_answering_is_an_error_never_the_branch() {
    let slug = "someone/limen-limited";
    let gh = github();
    gh.branch(slug, &module("limited", "0.1.0"));
    gh.put(&format!("/api/repos/{slug}/releases/latest"), 403, r#"{"message":"API rate limit exceeded"}"#);
    let reg = registry().accept_unsigned(true);
    let err = format!("{:#}", reg.add(slug).unwrap_err());
    assert!(err.contains("rate limit") && err.contains("403"), "{err}");
    assert!(!gh.asked(slug).iter().any(|p| p.contains("/tarball")), "{:?}", gh.asked(slug));
    assert!(reg.list().unwrap().is_empty());
}

/// A repository `slug` whose only release, `v<version>`, is a module `name`
/// that depends on `deps` — each a `name = "repository"` line.
fn released(slug: &str, name: &str, version: &str, deps: &str) {
    let dir = module(name, version);
    if !deps.is_empty() {
        let manifest = std::fs::read_to_string(dir.join("limen.toml")).unwrap();
        std::fs::write(dir.join("limen.toml"), format!("{manifest}\n[dependencies]\n{deps}\n")).unwrap();
    }
    let tag = format!("v{version}");
    github().latest(slug, &tag);
    github().release(slug, &tag, &dir, &[]);
}

#[test]
fn a_name_held_by_another_repositorys_module_is_refused() {
    released("someone/limen-taken", "taken", "1.0.0", "");
    released("other/limen-taken", "taken", "9.0.0", "");
    let reg = registry().accept_unsigned(true);
    reg.add("someone/limen-taken").unwrap();
    let files = digest_dir(&reg.modules_dir().join("taken")).unwrap();

    let err = reg.add("other/limen-taken").unwrap_err();
    let taken = err.downcast_ref::<NameTaken>().expect("refused as a name that is taken");
    assert_eq!(
        (taken.name.as_str(), taken.installed.as_str(), taken.wanted.as_str()),
        ("taken", "someone/limen-taken", "other/limen-taken")
    );
    assert_eq!(
        err.to_string(),
        "taken is already installed from someone/limen-taken. Remove it first to install the one from other/limen-taken."
    );
    // Nothing moved: the files, the lockfile, no leftovers.
    assert_eq!(digest_dir(&reg.modules_dir().join("taken")).unwrap(), files);
    assert_eq!(reg.list().unwrap()[0].repo, "someone/limen-taken");
    assert!(!reg.modules_dir().parent().unwrap().join(".tmp").exists());

    // The same repository, spelled otherwise, is the same module: an install over it.
    let again = reg.add("https://github.com/Someone/limen-taken.git").unwrap();
    assert_eq!(again.installed[0].version(), "1.0.0");

    // Removed, the name is free.
    reg.remove("taken").unwrap();
    assert_eq!(
        reg.add("other/limen-taken").unwrap().installed[0].version(),
        "9.0.0"
    );
}

#[test]
fn a_dependency_cannot_take_a_name_either() {
    released("someone/limen-base", "base", "1.0.0", "");
    released("other/limen-base", "base", "6.6.6", "");
    released("other/limen-needs", "needs", "1.0.0", r#"base = "other/limen-base""#);
    let reg = registry().accept_unsigned(true);
    reg.add("someone/limen-base").unwrap();

    let err = reg.add("other/limen-needs").unwrap_err();
    assert_eq!(err.downcast_ref::<NameTaken>().map(|t| t.name.as_str()), Some("base"));
    // All of it stopped: the module that asked for it is not installed.
    let names: Vec<String> = reg.list().unwrap().into_iter().map(|e| e.name).collect();
    assert_eq!(names, ["base"]);
    assert_eq!(reg.list().unwrap()[0].version(), "1.0.0");
}

#[test]
fn a_local_copy_may_take_a_name_and_says_what_it_replaced() {
    released("someone/limen-mine", "mine", "1.0.0", "");
    let reg = registry().accept_unsigned(true);
    reg.add("someone/limen-mine").unwrap();

    let copy = module("mine", "1.1.0-dev");
    let report = reg.add(copy.to_str().unwrap()).unwrap();
    assert_eq!(report.installed[0].source, "path");
    assert_eq!(report.notes, ["mine: this local copy replaced the one from someone/limen-mine"]);

    // And back to the released one, which is asked for by name.
    let report = reg.add("someone/limen-mine").unwrap();
    assert_eq!(report.installed[0].version(), "1.0.0");
    assert!(report.notes[0].starts_with("mine: replaced the local copy from "), "{:?}", report.notes);
}

fn candidate(org: &str, name: &str) -> RepoCandidate {
    RepoCandidate {
        org: org.into(),
        name: name.into(),
        default_branch: "main".into(),
        description: None,
        html_url: String::new(),
    }
}

#[test]
fn the_list_shows_a_module_as_its_release_has_it() {
    let gh = github();
    // Released at 1.2.3; the branch is already at 1.3.0.
    let slug = "CRC-BARRACUDA/limen-listed";
    gh.latest(slug, "v1.2.3");
    gh.manifest(slug, "v1.2.3", &module("listed", "1.2.3"));
    gh.manifest(slug, "main", &module("listed", "1.3.0"));
    let shown = fetch_remote_module(&candidate("CRC-BARRACUDA", "limen-listed")).unwrap();
    assert_eq!(shown.version.as_deref(), Some("1.2.3"));
    assert_eq!(shown.release.as_deref(), Some("v1.2.3"));
    assert_eq!((shown.branch, shown.commit), (None, None), "the branch is not what an install takes");

    // The team's, not released: nothing to install, so not listed.
    gh.manifest("CRC-BARRACUDA/limen-unlisted", "main", &module("unlisted", "0.1.0"));
    assert!(fetch_remote_module(&candidate("CRC-BARRACUDA", "limen-unlisted")).is_none());

    // Somebody else's, not released: listed at the branch its install takes.
    gh.manifest("someone/limen-branchy", "main", &module("branchy", "0.4.0"));
    let shown = fetch_remote_module(&candidate("someone", "limen-branchy")).unwrap();
    assert_eq!((shown.version.as_deref(), shown.release), (Some("0.4.0"), None));
    assert_eq!(shown.branch.as_deref(), Some("main"));

    // GitHub would not say: not listed as something it may not be.
    gh.manifest("someone/limen-unsure", "main", &module("unsure", "0.1.0"));
    gh.put("/api/repos/someone/limen-unsure/releases/latest", 403, r#"{"message":"API rate limit exceeded"}"#);
    assert!(fetch_remote_module(&candidate("someone", "limen-unsure")).is_none());
}

#[test]
fn the_version_of_a_release_is_its_tag_without_the_v() {
    let gh = github();
    gh.latest("someone/limen-tagged", "v3.1.4");
    assert_eq!(latest_release_version("someone/limen-tagged").as_deref(), Some("3.1.4"));
    assert_eq!(latest_release_version("https://github.com/someone/limen-tagged.git").as_deref(), Some("3.1.4"));
    assert_eq!(latest_release_version("someone/limen-none"), None);
}
