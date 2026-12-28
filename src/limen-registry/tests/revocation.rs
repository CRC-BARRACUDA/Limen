//! Revoked versions: installed, not loaded, until the user says.

mod support;

use limen_registry::*;
use limen_sign::testing::Signer;
use std::sync::Arc;
use support::{Bearer, Fake, Org, TEAM, copy, module, revocation, signed_as, site, team_keys, tmp};

const DEV: &str = "id-dev";
const BRANCH: &str = "id-b1";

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

/// A home with modules of three kinds in it: the team's `{tag}-plain`,
/// org1's private `{tag}-own` — 0.3.0 in Development, 0.2.34 in Branch 1
/// — and org2's `{tag}-other`, private to Development. The registries of
/// the two workspaces come back, and the keys of the two organizations.
struct Stand {
    home: std::path::PathBuf,
    org1: Org,
    org2: Org,
    key1: Signer,
    key2: Signer,
    tag: &'static str,
}

impl Stand {
    fn new(web: &Fake, tag: &'static str) -> Stand {
        let home = tmp(tag);
        set_registry_cache_dir(home.clone());
        website::let_organizations_through(false);
        web.open_to_anybody();
        web.members_only("/site/api/v1/workspaces/", "member-token");
        let stand = Stand {
            home,
            org1: Org::new("org1", "Org One"),
            org2: Org::new("org2", "Org Two"),
            key1: Signer::new("org1"),
            key2: Signer::new("org2"),
            tag,
        };
        web.keys_of(&stand.org1, &[(&stand.key1, "active")]);
        web.keys_of(&stand.org2, &[(&stand.key2, "active")]);
        // Nothing revoked, anywhere.
        web.revoked(&[]);
        for id in [DEV, BRANCH] {
            web.revoked_in(id, &[]);
        }
        team_releases(web, &stand.name("plain"), &["1.0.0"]);
        stand.publish(web, DEV, "own", "0.3.0");
        stand.publish(web, BRANCH, "own", "0.2.34");
        let dir = tree(&stand.name("other"), "2.0.0", "org2");
        let signature = signed_as(&stand.key2, "org2", &dir);
        let other = stand.name("other");
        web.publish_in(
            DEV,
            &stand.org2,
            &other,
            "2.0.0",
            &dir,
            Some(&signature),
            "private",
        );
        stand.dev().add(&stand.name("plain")).unwrap();
        stand.dev().add(&stand.id("own")).unwrap();
        stand.branch().add(&stand.id("own")).unwrap();
        stand.dev().add(&format!("org2/{other}")).unwrap();
        stand
    }

    /// `rv-own`, by its part of the name.
    fn name(&self, part: &str) -> String {
        format!("{}-{part}", self.tag)
    }

    /// org1's module, as it goes by: `org1/rv-own`.
    fn id(&self, part: &str) -> String {
        format!("org1/{}", self.name(part))
    }

    /// org1's private version of `part`, published for a workspace's
    /// members.
    fn publish(&self, web: &Fake, workspace: &str, part: &str, version: &str) {
        let name = self.name(part);
        let dir = tree(&name, version, "org1");
        let signature = signed_as(&self.key1, "org1", &dir);
        web.publish_in(
            workspace,
            &self.org1,
            &name,
            version,
            &dir,
            Some(&signature),
            "private",
        );
    }

    fn registry(&self, workspace: &str) -> Registry {
        let both = |org: &Org, key: &Signer| Agreement {
            workspace_id: org.id.clone(),
            fingerprints: vec![key.fingerprint.to_string()],
        };
        Registry::new(&self.home)
            .with_keys(team_keys())
            .in_workspace(workspace, Arc::new(Bearer("member-token")))
            .agreeing(both(&self.org1, &self.key1))
            .agreeing(both(&self.org2, &self.key2))
    }

    fn dev(&self) -> Registry {
        self.registry(DEV)
    }

    fn branch(&self) -> Registry {
        self.registry(BRANCH)
    }

    /// With no workspace, and nobody signed in.
    fn nobody(&self) -> Registry {
        Registry::new(&self.home).with_keys(team_keys())
    }

    fn record(&self) -> Revocations {
        Revocations::load(&self.home).unwrap()
    }

    /// What is loaded in `workspace`, with this stand's tag cut off.
    fn loaded(&self, workspace: Option<&str>) -> Vec<String> {
        loaded(&self.home, workspace)
            .into_iter()
            .map(|dir| dir.replace(&format!("{}-", self.tag), ""))
            .collect()
    }
}

/// The check asks for what was revoked in every workspace that has a
/// version installed through it and for the keys of every owner of an
/// installed module — not in the current workspace alone — and puts on
/// record the installed versions the lists name. The sign-in goes with
/// the workspaces' own lists and nowhere else.
#[test]
fn the_check_reads_the_lists_of_every_workspace_and_owner() {
    let (_held, web) = site();
    let stand = Stand::new(web, "rc");
    let all = [
        "barracuda/plain/1.0.0",
        "org1/own/0.3.0",
        "org2/other/2.0.0",
    ];
    assert_eq!(stand.loaded(Some(DEV)), all);
    assert_eq!(
        stand.loaded(Some(BRANCH)),
        ["barracuda/plain/1.0.0", "org1/own/0.2.34"]
    );

    // Nothing revoked: every list is asked for, nothing is found, and no
    // record is made.
    let asked = web.requests("").len();
    let checked = stand.dev().check_revocations(Wait::No).unwrap();
    assert!(
        checked.new.is_empty() && checked.not_read.is_empty(),
        "{:?}",
        checked.not_read
    );
    assert_eq!(
        checked.asked,
        [
            "public",
            "workspace:id-b1",
            "workspace:id-dev",
            "keys:id-of-org1",
            "keys:id-of-org2"
        ]
    );
    assert!(!stand.home.join("revocations.json").exists());
    assert_eq!(stand.loaded(Some(DEV)), all);
    // The lists, and nothing else: no module, no version, no download.
    let heads: Vec<String> = web.requests("").split_off(asked);
    assert!(
        heads
            .iter()
            .all(|head| head.contains("/revocations") || head.contains("/keys")),
        "{heads:?}"
    );
    // The sign-in goes to the workspaces' lists; what anybody is shown is
    // asked for as anybody.
    for head in &heads {
        let first = head.lines().next().unwrap_or_default();
        let members = first.contains("/workspaces/");
        assert_eq!(
            head.contains("Authorization"),
            members && (first.contains("/revocations") || head.contains("member-token")),
            "{head}"
        );
    }
    assert!(
        heads
            .iter()
            .any(|head| head.starts_with("GET /site/api/v1/revocations "))
    );

    // Revoked in Branch 1, found from Development: the version Branch 1
    // runs is stopped there. Development's own version is another one.
    let own = stand.name("own");
    let other = stand.name("other");
    web.revoked_in(
        BRANCH,
        &[
            revocation(&stand.org1.owner(), &own, "0.2.34", "revoked", "it leaks"),
            // Not installed here, and another owner's module of the name:
            // nothing of ours.
            revocation(&stand.org1.owner(), &own, "0.1.0", "revoked", ""),
            revocation(&stand.org2.owner(), &own, "0.3.0", "revoked", ""),
            revocation(TEAM, &own, "0.3.0", "revoked", ""),
        ],
    );
    let checked = stand.dev().check_revocations(Wait::No).unwrap();
    assert_eq!(checked.new.len(), 1, "{:?}", checked.new);
    let found = &checked.new[0];
    assert_eq!(
        (
            found.module.as_str(),
            found.version.as_str(),
            found.by.as_str(),
            found.reason.as_str()
        ),
        (stand.id("own").as_str(), "0.2.34", "platform", REVOKED)
    );
    assert_eq!(found.note, "it leaks");
    assert_eq!(found.from, ["workspace:id-b1"]);
    assert!(found.unanswered());
    assert_eq!(stand.record().revoked, checked.new);
    assert_eq!(stand.loaded(Some(BRANCH)), ["barracuda/plain/1.0.0"]);
    assert_eq!(stand.loaded(Some(DEV)), all);
    // Stopped, and nothing else: its files and the lockfile's word on it
    // are as they were.
    assert!(
        stand
            .home
            .join("modules/org1")
            .join(&own)
            .join("0.2.34/limen.toml")
            .is_file()
    );
    let lock = Lockfile::load(&stand.home.join("limen.lock")).unwrap();
    assert_eq!(
        lock.by_id(&stand.id("own"))
            .unwrap()
            .version_in(Some(BRANCH)),
        "0.2.34"
    );

    // Asked again, it is known: nothing new, and the record as it was.
    let was = std::fs::read_to_string(stand.home.join("revocations.json")).unwrap();
    let checked = stand.branch().check_revocations(Wait::No).unwrap();
    assert!(checked.new.is_empty());
    assert_eq!(
        std::fs::read_to_string(stand.home.join("revocations.json")).unwrap(),
        was
    );

    // org2 marks its key compromised: what that key signed is stopped,
    // by the key list alone.
    web.keys_of(&stand.org2, &[(&stand.key2, "compromised")]);
    let checked = stand.branch().check_revocations(Wait::No).unwrap();
    assert_eq!(checked.new.len(), 1, "{:?}", checked.new);
    let found = &checked.new[0];
    assert_eq!(
        (
            found.module.as_str(),
            found.version.as_str(),
            found.by.as_str(),
            found.reason.as_str()
        ),
        (
            format!("org2/{other}").as_str(),
            "2.0.0",
            "publisher",
            KEY_COMPROMISED
        )
    );
    assert_eq!(found.from, ["keys:id-of-org2"]);
    assert_eq!(
        stand.loaded(Some(DEV)),
        ["barracuda/plain/1.0.0", "org1/own/0.3.0"]
    );
    // A retired key is not a compromised one: what it signed stays.
    web.keys_of(&stand.org1, &[(&stand.key1, "retired")]);
    assert!(
        stand
            .dev()
            .check_revocations(Wait::No)
            .unwrap()
            .new
            .is_empty()
    );
    assert_eq!(
        stand.loaded(Some(DEV)),
        ["barracuda/plain/1.0.0", "org1/own/0.3.0"]
    );

    // Nobody signed in: the workspaces' lists are not read, and that is
    // said. What anybody is shown is still asked for.
    let checked = stand.nobody().check_revocations(Wait::No).unwrap();
    assert!(checked.new.is_empty());
    let not_read: Vec<&str> = checked
        .not_read
        .iter()
        .map(|(from, _)| from.as_str())
        .collect();
    assert_eq!(
        not_read,
        [
            "workspace:id-b1",
            "workspace:id-dev",
            "keys:id-of-org1",
            "keys:id-of-org2"
        ]
    );
    assert!(checked.asked.contains(&"public".to_string()));
}
