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

impl Stand {
    /// The version of org1's `part` that `workspace` runs.
    fn runs(&self, part: &str, workspace: Option<&str>) -> Option<String> {
        let lock = Lockfile::load(&self.home.join("limen.lock")).unwrap();
        let entry = lock.by_id(&self.id(part))?;
        entry.active_version(workspace).map(str::to_string)
    }

    /// The revoked version `version` of the module `id`, as `registry`
    /// is told of it.
    fn shown(&self, registry: &Registry, id: &str, version: &str, ask: bool) -> RevokedShown {
        registry
            .revoked_shown(ask)
            .unwrap()
            .into_iter()
            .find(|shown| shown.revoked.module == id && shown.revoked.version == version)
            .expect("on record")
    }

    /// How many downloads were asked for so far.
    fn downloads(&self, web: &Fake) -> usize {
        web.requests("/source").len()
    }

    fn on_disk(&self, at: &str) -> bool {
        self.home
            .join("modules")
            .join(at.replace("{tag}", self.tag))
            .join("limen.toml")
            .is_file()
    }
}

/// Rolling back is chosen for each workspace separately: the newest
/// earlier version, not revoked itself, that this workspace may have. A
/// version on the disk that came through another workspace is not used
/// where it was never available. With nothing suitable on the disk the
/// earlier version is downloaded for the current workspace alone; the
/// others stay stopped until Limen works there.
#[test]
fn rolling_back_is_for_each_workspace_what_it_may_have() {
    let (_held, web) = site();
    let stand = Stand::new(web, "rb");
    let (own, id) = (stand.name("own"), stand.id("own"));
    let org1 = stand.org1.owner();
    let (dev, branch) = (stand.dev(), stand.branch());

    // Development's 0.3.0 is revoked. Branch 1 runs 0.2.34, which is on
    // this disk — and is Branch 1's, not Development's.
    web.revoked_in(
        DEV,
        &[revocation(&org1, &own, "0.3.0", "revoked", "it leaks")],
    );
    assert_eq!(dev.check_revocations(Wait::No).unwrap().new.len(), 1);
    assert_eq!(
        stand.loaded(Some(DEV)),
        ["barracuda/plain/1.0.0", "org2/other/2.0.0"]
    );
    assert_eq!(
        stand.loaded(Some(BRANCH)),
        ["barracuda/plain/1.0.0", "org1/own/0.2.34"]
    );
    let shown = stand.shown(&dev, &id, "0.3.0", false);
    assert_eq!(shown.runs_in, [Some(DEV.to_string())]);
    assert!(shown.here && shown.revoked.unanswered());
    assert_eq!(
        shown.roll_back, None,
        "Branch 1's version is not one of Development's"
    );
    // Told in Branch 1: it does not run it, and has nothing to roll back.
    let there = stand.shown(&branch, &id, "0.3.0", true);
    assert!(!there.here && there.roll_back.is_none());
    assert_eq!(there.runs_in, [Some(DEV.to_string())]);
    // The website offers Development an earlier one: that is what
    // rolling back would bring, once asked.
    stand.publish(web, DEV, "own", "0.2.0");
    web.offers_in(DEV, &stand.org1, &own, &["0.2.0", "0.3.0"]);
    let shown = stand.shown(&dev, &id, "0.3.0", true);
    assert_eq!(
        shown.roll_back,
        Some(RollBackTo {
            version: "0.2.0".into(),
            on_disk: false
        })
    );

    // Rolled back: downloaded for Development. Branch 1 is not touched.
    let had = stand.downloads(web);
    let answered = dev.answer_revoked(&id, "0.3.0", Answer::RollBack).unwrap();
    assert_eq!(
        answered.rolled_back,
        [(Some(DEV.to_string()), "0.2.0".to_string())]
    );
    assert!(answered.left.is_empty() && !answered.removed && answered.removed_from.is_empty());
    assert_eq!(stand.downloads(web), had + 1);
    assert_eq!(stand.runs("own", Some(DEV)).as_deref(), Some("0.2.0"));
    assert_eq!(stand.runs("own", Some(BRANCH)).as_deref(), Some("0.2.34"));
    assert_eq!(
        stand.loaded(Some(DEV)),
        [
            "barracuda/plain/1.0.0",
            "org1/own/0.2.0",
            "org2/other/2.0.0"
        ]
    );
    assert_eq!(
        stand.loaded(Some(BRANCH)),
        ["barracuda/plain/1.0.0", "org1/own/0.2.34"]
    );
    // The revoked version is not installed anew, asked for as it is.
    let refused = dev.add(&format!("{id}@0.3.0")).unwrap_err();
    assert!(
        format!("{refused:#}").contains("it was revoked"),
        "{refused:#}"
    );
    assert_eq!(stand.runs("own", Some(DEV)).as_deref(), Some("0.2.0"));

    // Branch 1's 0.2.34 is revoked, and answered from Development, which
    // does not run it. What is on the disk — 0.2.0 — came through
    // Development and is not Branch 1's: Branch 1 stays stopped, and
    // nothing is downloaded for a workspace Limen does not work in.
    web.revoked_in(BRANCH, &[revocation(&org1, &own, "0.2.34", "revoked", "")]);
    assert_eq!(dev.check_revocations(Wait::No).unwrap().new.len(), 1);
    stand.publish(web, BRANCH, "own", "0.2.30");
    web.offers_in(BRANCH, &stand.org1, &own, &["0.2.30", "0.2.34"]);
    let had = stand.downloads(web);
    let answered = dev.answer_revoked(&id, "0.2.34", Answer::RollBack).unwrap();
    assert!(answered.rolled_back.is_empty());
    assert_eq!(answered.left, [Some(BRANCH.to_string())]);
    assert_eq!(stand.downloads(web), had);
    assert_eq!(stand.runs("own", Some(BRANCH)).as_deref(), Some("0.2.34"));
    assert_eq!(stand.loaded(Some(BRANCH)), ["barracuda/plain/1.0.0"]);
    // In Branch 1 it is the rest of that answer: not a question again,
    // and rolling back is there to finish.
    let there = stand.shown(&branch, &id, "0.2.34", true);
    assert!(there.here && !there.revoked.unanswered());
    assert_eq!(there.revoked.choice, Some(Choice::RollBack));
    assert_eq!(
        there.roll_back,
        Some(RollBackTo {
            version: "0.2.30".into(),
            on_disk: false
        })
    );
    let answered = branch
        .answer_revoked(&id, "0.2.34", Answer::RollBack)
        .unwrap();
    assert_eq!(
        answered.rolled_back,
        [(Some(BRANCH.to_string()), "0.2.30".to_string())]
    );
    assert!(answered.left.is_empty());
    assert_eq!(
        stand.loaded(Some(BRANCH)),
        ["barracuda/plain/1.0.0", "org1/own/0.2.30"]
    );
    assert_eq!(stand.runs("own", Some(DEV)).as_deref(), Some("0.2.0"));

    // A version kept on the disk that the workspace may have: rolling
    // back takes it, and downloads nothing.
    stand.publish(web, DEV, "own", "0.4.0");
    assert_eq!(dev.update(Some(&id)).unwrap().installed.len(), 1);
    assert_eq!(stand.runs("own", Some(DEV)).as_deref(), Some("0.4.0"));
    web.revoked_in(
        DEV,
        &[
            revocation(&org1, &own, "0.3.0", "revoked", "it leaks"),
            revocation(&org1, &own, "0.4.0", "revoked", "this one too"),
        ],
    );
    assert_eq!(dev.check_revocations(Wait::No).unwrap().new.len(), 1);
    let shown = stand.shown(&dev, &id, "0.4.0", false);
    assert_eq!(
        shown.roll_back,
        Some(RollBackTo {
            version: "0.2.0".into(),
            on_disk: true
        })
    );
    let had = stand.downloads(web);
    let answered = dev.answer_revoked(&id, "0.4.0", Answer::RollBack).unwrap();
    assert_eq!(
        answered.rolled_back,
        [(Some(DEV.to_string()), "0.2.0".to_string())]
    );
    assert_eq!(stand.downloads(web), had);
    assert_eq!(
        stand.loaded(Some(DEV)),
        [
            "barracuda/plain/1.0.0",
            "org1/own/0.2.0",
            "org2/other/2.0.0"
        ]
    );
    assert_eq!(
        stand.loaded(Some(BRANCH)),
        ["barracuda/plain/1.0.0", "org1/own/0.2.30"]
    );
}

/// Removing removes the module from the workspaces that run the revoked
/// version, and from no other: a workspace on another version keeps the
/// module. It goes whole only when no workspace runs any version of it.
/// Keeping and waiting are remembered for the version.
#[test]
fn removing_leaves_the_workspaces_that_run_another_version() {
    let (_held, web) = site();
    let stand = Stand::new(web, "rm");
    let (own, id) = (stand.name("own"), stand.id("own"));
    let other = format!("org2/{}", stand.name("other"));
    let org1 = stand.org1.owner();
    let (dev, branch) = (stand.dev(), stand.branch());
    web.revoked_in(
        DEV,
        &[revocation(&org1, &own, "0.3.0", "revoked", "it leaks")],
    );
    web.keys_of(&stand.org2, &[(&stand.key2, "compromised")]);
    assert_eq!(dev.check_revocations(Wait::No).unwrap().new.len(), 2);
    assert_eq!(stand.loaded(Some(DEV)), ["barracuda/plain/1.0.0"]);

    // Waiting: installed, not loaded, and no longer a question. Keeping:
    // it runs, and is still marked. One answer for the version.
    dev.answer_revoked(&other, "2.0.0", Answer::Wait).unwrap();
    let shown = stand.shown(&dev, &other, "2.0.0", false);
    assert_eq!(shown.revoked.choice, Some(Choice::Wait));
    assert!(!shown.revoked.unanswered() && shown.revoked.stops());
    assert_eq!(stand.loaded(Some(DEV)), ["barracuda/plain/1.0.0"]);
    dev.answer_revoked(&other, "2.0.0", Answer::Keep).unwrap();
    let shown = stand.shown(&dev, &other, "2.0.0", false);
    assert_eq!(shown.revoked.choice, Some(Choice::Keep));
    assert_eq!(shown.revoked.reason, KEY_COMPROMISED);
    assert_eq!(
        stand.loaded(Some(DEV)),
        ["barracuda/plain/1.0.0", "org2/other/2.0.0"]
    );
    // Still known at the next check: kept, and not asked about again.
    assert!(dev.check_revocations(Wait::No).unwrap().new.is_empty());
    assert_eq!(
        stand.shown(&dev, &other, "2.0.0", false).revoked.choice,
        Some(Choice::Keep)
    );
    // Not a version that was revoked: nothing to answer.
    assert!(dev.answer_revoked(&id, "0.2.34", Answer::Keep).is_err());
    assert!(
        dev.answer_revoked("org9/none", "1.0.0", Answer::Remove)
            .is_err()
    );

    // Removed from Development, which runs the revoked 0.3.0. Branch 1
    // runs 0.2.34 and keeps the module.
    let answered = dev.answer_revoked(&id, "0.3.0", Answer::Remove).unwrap();
    assert_eq!(answered.removed_from, [Some(DEV.to_string())]);
    assert!(!answered.removed);
    assert_eq!(stand.runs("own", Some(DEV)), None);
    assert_eq!(stand.runs("own", Some(BRANCH)).as_deref(), Some("0.2.34"));
    assert_eq!(
        stand.loaded(Some(BRANCH)),
        ["barracuda/plain/1.0.0", "org1/own/0.2.34"]
    );
    assert_eq!(
        stand.loaded(Some(DEV)),
        ["barracuda/plain/1.0.0", "org2/other/2.0.0"]
    );
    assert!(!stand.on_disk("org1/{tag}-own/0.3.0") && stand.on_disk("org1/{tag}-own/0.2.34"));
    let lock = Lockfile::load(&stand.home.join("limen.lock")).unwrap();
    let versions: Vec<&str> = lock
        .by_id(&id)
        .unwrap()
        .installed
        .iter()
        .map(|i| i.version.as_str())
        .collect();
    assert_eq!(versions, ["0.2.34"]);
    // Nothing is left to say of the version that is gone.
    assert!(stand.record().of(&id, "0.3.0").is_none());
    assert!(
        branch
            .verify()
            .unwrap()
            .iter()
            .all(|item| item.status == VerifyStatus::Ok)
    );

    // Branch 1's is revoked too, and removed: no workspace runs any
    // version of the module, and it goes whole.
    web.revoked_in(BRANCH, &[revocation(&org1, &own, "0.2.34", "revoked", "")]);
    assert_eq!(branch.check_revocations(Wait::No).unwrap().new.len(), 1);
    let answered = branch
        .answer_revoked(&id, "0.2.34", Answer::Remove)
        .unwrap();
    assert!(answered.removed);
    assert_eq!(answered.removed_from, [Some(BRANCH.to_string())]);
    let lock = Lockfile::load(&stand.home.join("limen.lock")).unwrap();
    assert!(lock.by_id(&id).is_none());
    assert!(!stand.home.join("modules/org1").join(&own).exists());
    assert!(stand.record().of(&id, "0.2.34").is_none());
    assert_eq!(stand.loaded(Some(BRANCH)), ["barracuda/plain/1.0.0"]);
}

/// The team's own modules can be revoked too: on the list anybody is
/// shown, with nobody signed in and no workspace. Such a module is the
/// same version everywhere, and is stopped everywhere. The user's own
/// module is on nobody's list, whatever it is called.
#[test]
fn the_teams_own_module_is_revoked_like_any_other() {
    let (_held, web) = site();
    let home = tmp("rt");
    set_registry_cache_dir(home.clone());
    web.open_to_anybody();
    web.revoked(&[]);
    let nobody = Registry::new(&home).with_keys(team_keys());
    // The team's module, updated twice: 1.2.0 runs, 1.1.0 is kept.
    team_releases(web, "rt-plain", &["1.0.0"]);
    nobody.add("rt-plain").unwrap();
    for versions in [&["1.0.0", "1.1.0"][..], &["1.0.0", "1.1.0", "1.2.0"][..]] {
        team_releases(web, "rt-plain", versions);
        assert_eq!(nobody.update(Some("rt-plain")).unwrap().installed.len(), 1);
    }
    // The user's own module, and two an older Limen installed from a
    // repository: the team's, and a stranger's.
    nobody
        .add(&module("rt-mine", "1.0.0").display().to_string())
        .unwrap();
    let from_repo = |name: &str, repo: &str, owner: &str| {
        let dir = home.join("modules").join(owner).join(name).join("0.5.0");
        copy(&module(name, "0.5.0"), &dir);
        let mut lock = Lockfile::load(&home.join("limen.lock")).unwrap();
        lock.upsert(LockEntry {
            name: name.into(),
            source: "git".into(),
            repo: repo.into(),
            path: String::new(),
            active: Some("0.5.0".into()),
            owner: None,
            active_in: Default::default(),
            installed: vec![Installed {
                version: "0.5.0".into(),
                digest: digest_dir(&dir).unwrap(),
                signed_by: String::new(),
                fingerprint: String::new(),
                commit: "abc1234".into(),
                branch: "v0.5.0".into(),
                only_in: Vec::new(),
            }],
        });
        lock.save(&home.join("limen.lock")).unwrap();
    };
    from_repo("rt-old", "CRC-BARRACUDA/rt-old", "barracuda");
    from_repo("rt-odd", "somebody/rt-odd", "github");
    let all = [
        "barracuda/rt-old/0.5.0",
        "barracuda/rt-plain/1.2.0",
        "github/rt-odd/0.5.0",
        "local/rt-mine",
    ];
    assert_eq!(loaded(&home, None), all);

    // Nobody signed in, no workspace's version, no organization's
    // module: the one list anybody is shown is all there is to ask for.
    let checked = nobody.check_revocations(Wait::No).unwrap();
    assert_eq!(checked.asked, ["public"]);
    assert!(checked.new.is_empty() && checked.not_read.is_empty());

    // The team's versions are revoked — the one that runs and the one
    // kept beside it — and so are, by name, modules that are not the
    // team's here: the user's own, and a stranger's from a repository.
    web.revoked(&[
        revocation(
            TEAM,
            "rt-plain",
            "1.2.0",
            "revoked",
            "it sends what it reads elsewhere",
        ),
        revocation(TEAM, "rt-plain", "1.1.0", "revoked", ""),
        revocation(TEAM, "rt-old", "0.5.0", "revoked", ""),
        revocation(TEAM, "rt-mine", "1.0.0", "revoked", ""),
        revocation(TEAM, "rt-odd", "0.5.0", "revoked", ""),
    ]);
    let checked = nobody.check_revocations(Wait::No).unwrap();
    let mut found: Vec<String> = checked
        .new
        .iter()
        .map(|r| format!("{} {}", r.module, r.version))
        .collect();
    found.sort();
    assert_eq!(found, ["rt-old 0.5.0", "rt-plain 1.1.0", "rt-plain 1.2.0"]);
    assert!(
        checked
            .new
            .iter()
            .all(|r| r.by == "platform" && r.from == ["public"])
    );
    // Stopped with no workspace and in every workspace: it is the same
    // version everywhere.
    assert_eq!(
        loaded(&home, None),
        ["github/rt-odd/0.5.0", "local/rt-mine"]
    );
    assert_eq!(
        loaded(&home, Some(DEV)),
        ["github/rt-odd/0.5.0", "local/rt-mine"]
    );
    let told = nobody.revoked_shown(false).unwrap();
    let of = |version: &str| {
        told.iter()
            .find(|s| s.revoked.module == "rt-plain" && s.revoked.version == version)
            .unwrap()
    };
    assert_eq!(of("1.2.0").runs_in, [None]);
    assert!(of("1.2.0").here);
    // The version kept beside it runs nowhere, and is not one to roll
    // back to: it is revoked itself.
    assert!(of("1.1.0").runs_in.is_empty() && !of("1.1.0").here);
    assert_eq!(of("1.2.0").roll_back, None);
    // The website has an earlier one that is not revoked.
    let told = nobody.revoked_shown(true).unwrap();
    let running = told
        .iter()
        .find(|s| s.revoked.module == "rt-plain" && s.revoked.version == "1.2.0")
        .unwrap();
    assert_eq!(
        running.roll_back,
        Some(RollBackTo {
            version: "1.0.0".into(),
            on_disk: false
        })
    );
    let answered = nobody
        .answer_revoked("rt-plain", "1.2.0", Answer::RollBack)
        .unwrap();
    assert_eq!(answered.rolled_back, [(None, "1.0.0".to_string())]);
    assert!(answered.left.is_empty());
    assert_eq!(
        loaded(&home, None),
        [
            "barracuda/rt-plain/1.0.0",
            "github/rt-odd/0.5.0",
            "local/rt-mine"
        ]
    );
    assert_eq!(loaded(&home, Some(DEV)), loaded(&home, None));
    // What it rolled back to is the team's, as signed.
    let lock = Lockfile::load(&home.join("limen.lock")).unwrap();
    assert_eq!(
        nobody.standing(lock.by_id("rt-plain").unwrap()),
        Standing::Official
    );
    // Not updated back to a revoked version, should the website's
    // catalogue still name it.
    let report = nobody.update(Some("rt-plain")).unwrap();
    assert!(report.installed.is_empty(), "{:?}", report.notes);
    assert_eq!(lock.by_id("rt-plain").unwrap().version(), "1.0.0");
    let lock = Lockfile::load(&home.join("limen.lock")).unwrap();
    assert_eq!(lock.by_id("rt-plain").unwrap().version(), "1.0.0");
}

/// Only the lists disable. A `404` — for a list, a module, a version, a
/// workspace — an answer that is not a list, and a website that is not
/// there disable nothing, and undo nothing either. A revocation that was
/// undone drops the mark; a module the user had turned off because of it
/// is offered again, and is not turned on by itself.
#[test]
fn an_undone_revocation_offers_the_module_again_and_a_404_never_disables() {
    let (_held, web) = site();
    let stand = Stand::new(web, "ru");
    let (own, id) = (stand.name("own"), stand.id("own"));
    let (plain, other) = (stand.name("plain"), stand.name("other"));
    let other_id = format!("org2/{other}");
    let (org1, org2) = (stand.org1.owner(), stand.org2.owner());
    let dev = stand.dev();
    let all = [
        "barracuda/plain/1.0.0",
        "org1/own/0.3.0",
        "org2/other/2.0.0",
    ];
    let gone = |code: &str| format!(r#"{{"error":"{code}","error_description":"gone"}}"#);
    let lists = [
        "/site/api/v1/revocations".to_string(),
        format!("/site/api/v1/workspaces/{DEV}/revocations"),
        format!("/site/api/v1/workspaces/{BRANCH}/revocations"),
    ];
    let nothing_read = |checked: &Checked| {
        assert!(checked.new.is_empty() && checked.undone.is_empty());
        let not_read: Vec<&str> = checked
            .not_read
            .iter()
            .map(|(from, _)| from.as_str())
            .collect();
        for from in ["public", "workspace:id-dev", "workspace:id-b1"] {
            assert!(not_read.contains(&from), "{not_read:?}");
        }
    };

    // The lists answer "not found", each in a way the website has: no
    // such thing, no such workspace for this user. Nothing is concluded.
    for code in ["not_found", "workspace_not_found", "module_not_found"] {
        for list in &lists {
            web.put(list, 404, gone(code));
        }
        nothing_read(&dev.check_revocations(Wait::No).unwrap());
    }
    // An answer that is not a list — nothing in it, a page, an error.
    for (status, body) in [
        (200, "{}"),
        (200, "<html>maintenance</html>"),
        (503, "{}"),
        (200, ""),
    ] {
        for list in &lists {
            web.put(list, status, body);
        }
        nothing_read(&dev.check_revocations(Wait::No).unwrap());
    }
    // The module and its versions answer "not found" — taken back, or
    // access ended, or never there: an update finds nothing, and stops
    // nothing.
    let module = format!("/site/api/v1/workspaces/{DEV}/modules/org1/{own}");
    let was = web.document(&format!("{module}/versions/latest"));
    for at in [module.clone(), format!("{module}/versions/latest")] {
        web.put(&at, 404, gone("version_not_found"));
    }
    let report = dev.update(Some(&id)).unwrap();
    assert!(report.installed.is_empty());
    web.put(&format!("{module}/versions/latest"), 200, was);
    // The website off.
    limen_registry::set_website(Some("http://127.0.0.1:9/site/api/v1".into()));
    nothing_read(&dev.check_revocations(Wait::No).unwrap());
    limen_registry::set_website(Some(web.site_api()));
    // On record: that the lists were not read, and no version.
    let record = limen_registry::Revocations::load(&stand.home).unwrap();
    assert!(record.revoked.is_empty() && !record.not_read.is_empty());
    assert_eq!(stand.loaded(Some(DEV)), all);

    // Three revoked: the team's, on the list anybody is shown; org1's
    // and org2's, on Development's.
    web.revoked(&[revocation(TEAM, &plain, "1.0.0", "revoked", "")]);
    web.revoked_in(
        DEV,
        &[
            revocation(&org1, &own, "0.3.0", "revoked", "it leaks"),
            revocation(&org2, &other, "2.0.0", "revoked", ""),
        ],
    );
    web.revoked_in(BRANCH, &[]);
    assert_eq!(dev.check_revocations(Wait::No).unwrap().new.len(), 3);
    assert_eq!(stand.loaded(Some(DEV)), Vec::<String>::new());
    // The team's is left unanswered; org1's is turned off by the user;
    // org2's is kept.
    dev.answer_revoked(&id, "0.3.0", Answer::Wait).unwrap();
    dev.answer_revoked(&other_id, "2.0.0", Answer::Keep)
        .unwrap();
    assert_eq!(stand.loaded(Some(DEV)), ["org2/other/2.0.0"]);

    // With the website off nothing is undone: what was stopped stays
    // stopped, from what is on the disk.
    limen_registry::set_website(Some("http://127.0.0.1:9/site/api/v1".into()));
    nothing_read(&dev.check_revocations(Wait::No).unwrap());
    limen_registry::set_website(Some(web.site_api()));
    assert_eq!(stand.loaded(Some(DEV)), ["org2/other/2.0.0"]);
    assert_eq!(stand.record().revoked.len(), 3);

    // The list anybody is shown no longer names the team's version;
    // Development's list is not read. The team's module, never answered
    // about, runs again. The other two were on the list that was not
    // read: nothing is said of them.
    web.revoked(&[]);
    web.put(&lists[1], 404, gone("workspace_not_found"));
    let checked = dev.check_revocations(Wait::No).unwrap();
    assert_eq!(checked.undone.len(), 1, "{:?}", checked.undone);
    assert_eq!(checked.undone[0].module, plain);
    assert!(!checked.undone[0].undone);
    assert_eq!(
        stand.loaded(Some(DEV)),
        ["barracuda/plain/1.0.0", "org2/other/2.0.0"]
    );
    assert_eq!(stand.record().revoked.len(), 2);

    // Development's list is read again, and names neither. The kept one
    // loses its mark. The one the user turned off is still off: it is
    // offered again, not turned on.
    web.revoked_in(DEV, &[]);
    let checked = dev.check_revocations(Wait::No).unwrap();
    assert_eq!(checked.undone.len(), 2, "{:?}", checked.undone);
    assert_eq!(
        stand.loaded(Some(DEV)),
        ["barracuda/plain/1.0.0", "org2/other/2.0.0"]
    );
    let lock = Lockfile::load(&stand.home.join("limen.lock")).unwrap();
    assert!(dev.revoked(lock.by_id(&other_id).unwrap()).is_none());
    let shown = stand.shown(&dev, &id, "0.3.0", false);
    assert!(shown.revoked.undone && shown.here && !shown.revoked.unanswered());
    assert!(
        shown.revoked.why().contains("no longer is"),
        "{}",
        shown.revoked.why()
    );
    // Said once: the next check has nothing new to say of it.
    let checked = dev.check_revocations(Wait::No).unwrap();
    assert!(checked.undone.is_empty() && checked.new.is_empty());
    // "Not now" leaves it off, and offered.
    dev.answer_revoked(&id, "0.3.0", Answer::Wait).unwrap();
    assert!(stand.shown(&dev, &id, "0.3.0", false).revoked.undone);
    assert_eq!(
        stand.loaded(Some(DEV)),
        ["barracuda/plain/1.0.0", "org2/other/2.0.0"]
    );

    // Revoked again before it was turned on: it is revoked, and what the
    // user said of it then still stands — it is not asked about anew.
    web.revoked_in(
        DEV,
        &[revocation(
            &org1,
            &own,
            "0.3.0",
            "revoked",
            "it leaks again",
        )],
    );
    let checked = dev.check_revocations(Wait::No).unwrap();
    assert!(checked.new.is_empty() && checked.undone.is_empty());
    let shown = stand.shown(&dev, &id, "0.3.0", false);
    assert!(!shown.revoked.undone);
    assert_eq!(shown.revoked.choice, Some(Choice::Wait));
    assert_eq!(shown.revoked.note, "it leaks again");
    // Undone once more, and turned on: it runs, with nothing on record.
    web.revoked_in(DEV, &[]);
    assert_eq!(dev.check_revocations(Wait::No).unwrap().undone.len(), 1);
    let answered = dev.answer_revoked(&id, "0.3.0", Answer::Keep).unwrap();
    assert!(!answered.revoked);
    assert_eq!(stand.loaded(Some(DEV)), all);
    assert!(stand.record().revoked.is_empty());
}

/// Nobody is signed in. A public version of an organization's module is
/// revoked: it is stopped by the list anybody is shown, with no token
/// sent anywhere. Rolling back passes over an earlier version that is
/// revoked too — the one kept on the disk — and takes the newest that is
/// not; with none that is not, the module stays stopped.
#[test]
fn a_public_version_is_revoked_for_nobody_signed_in_and_rolled_back_past_a_revoked_one() {
    let (_held, web) = site();
    let home = tmp("rv-public");
    set_registry_cache_dir(home.clone());
    // Whatever another test left closed: here everything is anybody's.
    web.open_to_anybody();
    let org1 = Org::new("org1", "Org One");
    let key = Signer::new("org1");
    web.keys_of(&org1, &[(&key, "active")]);
    web.revoked(&[]);
    let publish = |name: &str, version: &str| {
        let theirs = tree(name, version, "org1");
        web.publish_of(
            &org1,
            name,
            version,
            &theirs,
            Some(&signed_as(&key, "org1", &theirs)),
        );
    };
    let offers = |name: &str, versions: &[&str]| {
        let listed: Vec<String> = versions
            .iter()
            .map(|version| format!(r#"{{"version":"{version}","platforms":[]}}"#))
            .collect();
        web.put(
            &format!("/site/api/v1/modules/org1/{name}"),
            200,
            format!(
                r#"{{"name":"{name}","owner":{},"repo":"","latest":"{}","versions":[{}]}}"#,
                org1.owner(),
                versions.last().unwrap(),
                listed.join(",")
            ),
        );
    };
    let reg = || {
        Registry::new(&home)
            .with_keys(team_keys())
            .agreeing(Agreement {
                workspace_id: org1.id.clone(),
                fingerprints: vec![key.fingerprint.to_string()],
            })
    };
    let shown = |module: &str, version: &str| {
        let all = reg().revoked_shown(true).unwrap();
        all.into_iter()
            .find(|s| s.revoked.module == module && s.revoked.version == version)
            .unwrap_or_else(|| panic!("{module} {version} is not shown as revoked"))
    };
    let revoke = |which: &[(&str, &str)]| {
        let lines: Vec<String> = which
            .iter()
            .map(|(name, version)| revocation(&org1.owner(), name, version, "revoked", ""))
            .collect();
        web.revoked(&lines);
        reg().check_revocations(Wait::No).unwrap()
    };

    // Three versions of one, two of another; the last of each runs, and
    // the one before it is kept on the disk.
    for (name, versions) in [
        ("pub-open", &["1.0.0", "1.1.0", "1.2.0"][..]),
        ("pub-only", &["1.0.0", "1.1.0"][..]),
    ] {
        publish(name, versions[0]);
        reg().add(&format!("org1/{name}")).unwrap();
        for version in &versions[1..] {
            publish(name, version);
            let report = reg().update(Some(&format!("org1/{name}"))).unwrap();
            assert_eq!(report.installed.len(), 1, "{:?}", report.notes);
        }
        offers(name, versions);
    }
    assert_eq!(
        loaded(&home, None),
        ["org1/pub-only/1.1.0", "org1/pub-open/1.2.0"]
    );
    assert!(home.join("modules/org1/pub-open/1.1.0").is_dir());
    assert!(!home.join("modules/org1/pub-open/1.0.0").exists());

    // Revoked: stopped, the other module is not. The version before it
    // is on the disk, and is what rolling back would take.
    assert_eq!(revoke(&[("pub-open", "1.2.0")]).new.len(), 1);
    assert_eq!(loaded(&home, None), ["org1/pub-only/1.1.0"]);
    let asked = shown("org1/pub-open", "1.2.0");
    assert!(asked.here && asked.revoked.unanswered());
    assert_eq!(asked.runs_in, [None]);
    assert_eq!(
        asked.roll_back,
        Some(RollBackTo {
            version: "1.1.0".into(),
            on_disk: true
        })
    );

    // The one before it is revoked too: it is not what is rolled back
    // to, on the disk as it is. The newest that is not revoked is.
    assert_eq!(
        revoke(&[("pub-open", "1.2.0"), ("pub-open", "1.1.0")])
            .new
            .len(),
        1
    );
    assert_eq!(
        shown("org1/pub-open", "1.2.0").roll_back,
        Some(RollBackTo {
            version: "1.0.0".into(),
            on_disk: false
        })
    );
    let answered = reg()
        .answer_revoked("org1/pub-open", "1.2.0", Answer::RollBack)
        .unwrap();
    assert_eq!(answered.rolled_back, [(None, "1.0.0".to_string())]);
    assert!(answered.left.is_empty() && !answered.removed);
    assert_eq!(
        loaded(&home, None),
        ["org1/pub-only/1.1.0", "org1/pub-open/1.0.0"]
    );
    // An update does not bring a revoked version back, and fails nothing.
    let report = reg().update(Some("org1/pub-open")).unwrap();
    assert!(report.installed.is_empty() && report.refused.is_empty());
    assert_eq!(
        loaded(&home, None),
        ["org1/pub-only/1.1.0", "org1/pub-open/1.0.0"]
    );
    for version in ["1.1.0", "1.2.0"] {
        let no = reg().add(&format!("org1/pub-open@{version}")).unwrap_err();
        assert!(format!("{no:#}").contains("it was revoked"), "{no:#}");
    }

    // Every version there is of the other is revoked: nothing to roll
    // back to. It stays installed and stopped, and that is said.
    let all = [
        ("pub-open", "1.2.0"),
        ("pub-open", "1.1.0"),
        ("pub-only", "1.1.0"),
        ("pub-only", "1.0.0"),
    ];
    assert_eq!(revoke(&all).new.len(), 2);
    assert_eq!(loaded(&home, None), ["org1/pub-open/1.0.0"]);
    assert_eq!(shown("org1/pub-only", "1.1.0").roll_back, None);
    let answered = reg()
        .answer_revoked("org1/pub-only", "1.1.0", Answer::RollBack)
        .unwrap();
    assert!(answered.rolled_back.is_empty());
    assert_eq!(answered.left, [None]);
    assert_eq!(loaded(&home, None), ["org1/pub-open/1.0.0"]);
    assert!(home.join("modules/org1/pub-only/1.1.0").is_dir());

    // Nobody was signed in, and nothing of these was asked as somebody.
    assert!(
        web.requests("/pub-o")
            .iter()
            .all(|head| !head.contains("Authorization")),
        "no sign-in was sent"
    );
}

/// A later answer replaces an earlier one: after "keep" or "wait" all
/// four are open still, and each says what it replaced. One that cannot
/// be applied — rolling back with nothing to go back to — is an error,
/// and the answer there was stands.
#[test]
fn a_later_answer_replaces_an_earlier_one() {
    let (_held, web) = site();
    let home = tmp("rv-later");
    set_registry_cache_dir(home.clone());
    web.open_to_anybody();
    web.revoked(&[]);
    let reg = Registry::new(&home).with_keys(team_keys());
    // `la-two`: 1.1.0 runs, 1.0.0 is kept. `la-one`: one version ever.
    team_releases(web, "la-one", &["1.0.0"]);
    reg.add("la-one").unwrap();
    team_releases(web, "la-two", &["1.0.0"]);
    reg.add("la-two").unwrap();
    team_releases(web, "la-two", &["1.0.0", "1.1.0"]);
    assert_eq!(reg.update(Some("la-two")).unwrap().installed.len(), 1);
    web.revoked(&[
        revocation(TEAM, "la-two", "1.1.0", "revoked", ""),
        revocation(TEAM, "la-one", "1.0.0", "revoked", ""),
    ]);
    assert_eq!(reg.check_revocations(Wait::No).unwrap().new.len(), 2);
    assert!(loaded(&home, None).is_empty(), "both are off");
    let choice = |module: &str, version: &str| {
        Revocations::load(&home)
            .unwrap()
            .of(module, version)
            .and_then(|known| known.choice)
    };
    let two = "barracuda/la-two/1.1.0";
    let one = "barracuda/la-one/1.0.0";

    // Keep, then wait, then keep again: each replaces the one before.
    let answered = reg.answer_revoked("la-two", "1.1.0", Answer::Keep).unwrap();
    assert_eq!(answered.was, None);
    assert_eq!(loaded(&home, None), [two]);
    let answered = reg.answer_revoked("la-two", "1.1.0", Answer::Wait).unwrap();
    assert_eq!(answered.was, Some(Choice::Keep));
    assert_eq!(choice("la-two", "1.1.0"), Some(Choice::Wait));
    assert!(loaded(&home, None).is_empty(), "off again, at once");
    let answered = reg.answer_revoked("la-two", "1.1.0", Answer::Keep).unwrap();
    assert_eq!(answered.was, Some(Choice::Wait));
    assert_eq!(loaded(&home, None), [two]);
    // All four are offered still.
    let shown = reg.revoked_shown(false).unwrap();
    let shown = shown.iter().find(|s| s.revoked.module == "la-two").unwrap();
    assert!(shown.here && shown.roll_back.is_some());

    // Rolling back with nothing to go back to cannot be applied: an
    // error, and the module is kept as it was.
    reg.answer_revoked("la-one", "1.0.0", Answer::Keep).unwrap();
    assert_eq!(loaded(&home, None), [one, two]);
    let no = reg
        .answer_revoked("la-one", "1.0.0", Answer::RollBack)
        .unwrap_err();
    assert!(
        format!("{no:#}").contains("there is no earlier version to go back to"),
        "{no:#}"
    );
    assert_eq!(choice("la-one", "1.0.0"), Some(Choice::Keep));
    assert_eq!(loaded(&home, None), [one, two]);
    // The same after "wait": it stays off, and waiting.
    reg.answer_revoked("la-one", "1.0.0", Answer::Wait).unwrap();
    assert!(
        reg.answer_revoked("la-one", "1.0.0", Answer::RollBack)
            .is_err()
    );
    assert_eq!(choice("la-one", "1.0.0"), Some(Choice::Wait));
    assert_eq!(loaded(&home, None), [two]);

    // Kept, then rolled back; left off, then removed.
    let answered = reg
        .answer_revoked("la-two", "1.1.0", Answer::RollBack)
        .unwrap();
    assert_eq!(answered.was, Some(Choice::Keep));
    assert_eq!(answered.rolled_back, [(None, "1.0.0".to_string())]);
    assert_eq!(loaded(&home, None), ["barracuda/la-two/1.0.0"]);
    let answered = reg
        .answer_revoked("la-one", "1.0.0", Answer::Remove)
        .unwrap();
    assert_eq!(answered.was, Some(Choice::Wait));
    assert!(answered.removed);
    assert!(!home.join("modules/barracuda/la-one").exists());
    // Gone from the record: there is nothing left to answer about.
    assert!(reg.answer_revoked("la-one", "1.0.0", Answer::Keep).is_err());
}

/// Rolling back takes the newest suitable version on the disk, and
/// downloads nothing for it. When the website offers a newer earlier
/// version, that one is named — and an update brings it, never the
/// revoked one, though the website still calls that the newest.
#[test]
fn rolled_back_to_what_the_disk_has_and_updated_past_the_revoked_one() {
    let (_held, web) = site();
    let home = tmp("rv-disk");
    set_registry_cache_dir(home.clone());
    web.open_to_anybody();
    web.revoked(&[]);
    let reg = Registry::new(&home).with_keys(team_keys());
    // 1.0.0, then straight to 1.2.0: 1.1.0 was never on this disk.
    team_releases(web, "rd-mod", &["1.0.0"]);
    reg.add("rd-mod").unwrap();
    team_releases(web, "rd-mod", &["1.0.0", "1.1.0", "1.2.0"]);
    assert_eq!(reg.update(Some("rd-mod")).unwrap().installed.len(), 1);
    assert_eq!(loaded(&home, None), ["barracuda/rd-mod/1.2.0"]);
    web.revoked(&[revocation(TEAM, "rd-mod", "1.2.0", "revoked", "")]);
    reg.check_revocations(Wait::No).unwrap();

    let shown = reg.revoked_shown(true).unwrap();
    let to = shown[0].roll_back.clone().unwrap();
    assert_eq!((to.version.as_str(), to.on_disk), ("1.0.0", true));
    let fetched = web.asked("/source").len();
    let answered = reg
        .answer_revoked("rd-mod", "1.2.0", Answer::RollBack)
        .unwrap();
    assert_eq!(answered.rolled_back, [(None, "1.0.0".to_string())]);
    assert_eq!(answered.newer_with_update.as_deref(), Some("1.1.0"));
    assert_eq!(
        web.asked("/source").len(),
        fetched,
        "nothing was downloaded"
    );
    assert_eq!(loaded(&home, None), ["barracuda/rd-mod/1.0.0"]);

    // The update: 1.1.0, and not 1.2.0.
    let report = reg.update(Some("rd-mod")).unwrap();
    assert!(report.refused.is_empty(), "{:?}", report.refused);
    assert_eq!(report.installed.len(), 1);
    assert_eq!(loaded(&home, None), ["barracuda/rd-mod/1.1.0"]);
    // And again: there is nothing newer that is not revoked.
    let report = reg.update(Some("rd-mod")).unwrap();
    assert!(report.installed.is_empty() && report.refused.is_empty());
    assert!(
        report
            .notes
            .iter()
            .any(|note| note.contains("1.2.0 is not installed: it was revoked")),
        "{:?}",
        report.notes
    );
    assert_eq!(loaded(&home, None), ["barracuda/rd-mod/1.1.0"]);

    // With nothing newer offered below the revoked one, nothing is named.
    team_releases(web, "rd-flat", &["1.0.0"]);
    reg.add("rd-flat").unwrap();
    team_releases(web, "rd-flat", &["1.0.0", "1.1.0"]);
    reg.update(Some("rd-flat")).unwrap();
    web.revoked(&[
        revocation(TEAM, "rd-mod", "1.2.0", "revoked", ""),
        revocation(TEAM, "rd-flat", "1.1.0", "revoked", ""),
    ]);
    reg.check_revocations(Wait::No).unwrap();
    let answered = reg
        .answer_revoked("rd-flat", "1.1.0", Answer::RollBack)
        .unwrap();
    assert_eq!(answered.rolled_back, [(None, "1.0.0".to_string())]);
    assert_eq!(answered.newer_with_update, None);
}
