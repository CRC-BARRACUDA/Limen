//! A module installed from the website whose files are not the ones
//! installed is not loaded at all — whatever it asks for — and is put
//! right by fetching the same version again.

mod support;

use limen_registry::*;
use limen_sign::testing::Signer;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use support::{
    Bearer, Fake, Org, copy, entry, module, revocation, signed_as, site, team_keys, tmp,
};

const DEV: &str = "id-dev";
const BRANCH: &str = "id-b1";

/// What is loaded of Limen's own folder in `workspace`, as
/// `owner/name/version`.
fn loaded(home: &Path, workspace: Option<&str>) -> Vec<String> {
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

struct Stand {
    web: &'static Fake,
    home: PathBuf,
    org1: Org,
    key: Signer,
}

impl Stand {
    /// A home where a member of Development has the team's `al-plain`
    /// 1.0.0 and org1's private `al-own` 0.3.0.
    fn new(web: &'static Fake, tag: &str) -> Stand {
        let home = tmp(tag);
        set_registry_cache_dir(home.clone());
        set_website(Some(web.site_api()));
        web.open_to_anybody();
        web.members_only("/site/api/v1/workspaces/", "member-token");
        web.revoked(&[]);
        for id in [DEV, BRANCH] {
            web.revoked_in(id, &[]);
        }
        let stand = Stand {
            web,
            home,
            org1: Org::new("org1", "Org One"),
            key: Signer::new("org1"),
        };
        web.keys_of(&stand.org1, &[(&stand.key, "active")]);
        let plain = tmp("al-tree-plain");
        copy(&module("al-plain", "1.0.0"), &plain);
        web.release("al-plain", "", "1.0.0", &plain);
        web.offers("al-plain", &[("1.0.0", None)]);
        web.catalogue(&[("al-plain", "", "1.0.0")]);
        stand.publish(DEV, "al-own", "0.3.0");
        let dev = stand.member(DEV);
        dev.add("al-plain").unwrap();
        dev.add("org1/al-own").unwrap();
        stand
    }

    /// org1 gives the workspace `id` this version of its module.
    fn publish(&self, id: &str, name: &str, version: &str) {
        let dir = tmp(&format!("al-tree-{name}-{version}"));
        copy(&module(name, version), &dir);
        let signature = signed_as(&self.key, "org1", &dir);
        self.web.publish_in(
            id,
            &self.org1,
            name,
            version,
            &dir,
            Some(&signature),
            "private",
        );
        self.web
            .listed_in(id, &[entry(&self.org1.owner(), name, version, "private")]);
    }

    /// A member, working in the workspace `id`.
    fn member(&self, id: &str) -> Registry {
        Registry::new(&self.home)
            .with_keys(team_keys())
            .in_workspace(id, Arc::new(Bearer("member-token")))
            .agreeing(Agreement {
                workspace_id: self.org1.id.clone(),
                fingerprints: vec![self.key.fingerprint.to_string()],
            })
    }

    fn entry(&self, id: &str) -> LockEntry {
        let lock = Lockfile::load(&self.home.join("limen.lock")).unwrap();
        lock.by_id(id).cloned().unwrap()
    }

    fn teams(&self) -> PathBuf {
        self.home.join("modules/barracuda/al-plain/1.0.0")
    }

    fn own(&self) -> PathBuf {
        self.home.join("modules/org1/al-own/0.3.0")
    }

    /// How often the archive of `name` was fetched.
    fn fetched(&self, name: &str) -> usize {
        self.web
            .asked(name)
            .iter()
            .filter(|path| path.ends_with("/source"))
            .count()
    }
}

const BOTH: [&str; 2] = ["barracuda/al-plain/1.0.0", "org1/al-own/0.3.0"];

fn refusal_of(report: &InstallReport, module: &str) -> String {
    report
        .refused
        .iter()
        .find(|(name, _)| name == module)
        .map(|(_, e)| format!("{e:#}"))
        .unwrap_or_default()
}

/// A file changed, a file added, a file deleted: each is a module that is
/// not loaded, with the reason said and the way to put it right — the
/// team's and an organization's alike. `verify` says the same. Fetched
/// again, it is loaded again.
#[test]
fn a_changed_added_or_deleted_file_keeps_a_module_from_loading() {
    let (_held, web) = site();
    let stand = Stand::new(web, "al-files");
    let dev = stand.member(DEV);
    assert_eq!(loaded(&stand.home, Some(DEV)), BOTH);
    assert!(loadable(&stand.home, Some(DEV)).altered.is_empty());

    type Change = fn(&Path);
    let changes: [(&str, Change); 3] = [
        ("changed", |dir| {
            std::fs::write(dir.join("main.py"), "# stub\nimport os\n").unwrap()
        }),
        ("added", |dir| {
            std::fs::write(dir.join("helper.py"), "print('planted')\n").unwrap()
        }),
        ("deleted", |dir| {
            std::fs::remove_file(dir.join("main.py")).unwrap()
        }),
    ];
    for (id, full, dir, other) in [
        ("al-plain", "barracuda/al-plain", stand.teams(), BOTH[1]),
        ("org1/al-own", "org1/al-own", stand.own(), BOTH[0]),
    ] {
        let version = dir.file_name().unwrap().to_string_lossy().into_owned();
        let name = id.rsplit('/').next().unwrap();
        for (what, change) in changes {
            let was = stand.entry(id);
            change(&dir);

            // Not loaded; the other is.
            assert_eq!(loaded(&stand.home, Some(DEV)), [other], "{id} {what}");
            let there = loadable(&stand.home, Some(DEV));
            assert_eq!(there.altered.len(), 1, "{id} {what}");
            assert_eq!(there.altered[0].0, id);
            assert!(there.changed.is_empty(), "no directory was added");
            assert_eq!(
                there.notes,
                [format!(
                    "{id} {version} is installed and not loaded: its files are not the ones \
                     that were installed: one was changed, added or deleted. Fetch it again: \
                     limen-cli update {id}"
                )],
                "{id} {what}"
            );
            assert_eq!(
                dev.not_as_installed(&was),
                Some(NotAsInstalled::Changed),
                "{id} {what}"
            );
            let checked = dev.verify().unwrap();
            let item = checked.iter().find(|i| i.full_name == full).unwrap();
            assert!(
                matches!(item.status, VerifyStatus::Modified { .. }) && item.not_loaded,
                "{id} {what}: {:?}",
                item.status
            );
            assert!(
                checked
                    .iter()
                    .filter(|i| i.full_name != full)
                    .all(|i| i.status == VerifyStatus::Ok && !i.not_loaded)
            );

            // Fetched again: the same version, the same files, the same
            // record — and it is loaded.
            let before = stand.fetched(name);
            let report = dev.update(Some(id)).unwrap();
            assert!(report.refused.is_empty(), "{:?}", report.refused);
            assert_eq!(report.installed.len(), 1, "{id} {what}");
            assert_eq!(
                report.notes[0],
                format!(
                    "{full}: {version} was fetched again and put in place: its files are not \
                     the ones that were installed: one was changed, added or deleted"
                )
            );
            assert_eq!(stand.fetched(name), before + 1, "fetched once");
            assert_eq!(stand.entry(id), was, "the record is as it was");
            assert_eq!(loaded(&stand.home, Some(DEV)), BOTH, "{id} {what}");
            assert_eq!(
                std::fs::read_to_string(dir.join("main.py")).unwrap(),
                "# stub\n"
            );
            assert!(!dir.join("helper.py").exists());
            assert!(loadable(&stand.home, Some(DEV)).notes.is_empty());
            assert_eq!(dev.not_as_installed(&stand.entry(id)), None);
            assert!(!stand.home.join(".tmp").exists(), "nothing left behind");
        }
    }
    // Nothing to repair: an update is an update.
    let report = dev.update(Some("al-plain")).unwrap();
    assert!(report.installed.is_empty());
    assert_eq!(report.notes, ["al-plain: nothing newer released"]);
}

/// `tools/` at the module's root is the module's own: files in it change
/// nothing, and a repair keeps it. A module's folder that cannot be read
/// is not loaded either.
#[test]
fn tools_at_the_root_is_exempt_and_kept_by_a_repair() {
    let (_held, web) = site();
    let stand = Stand::new(web, "al-tools");
    let dev = stand.member(DEV);
    let dir = stand.teams();
    std::fs::create_dir_all(dir.join("tools/scanner")).unwrap();
    std::fs::write(dir.join("tools/scanner/rules.db"), "fetched by the module").unwrap();
    assert_eq!(loaded(&stand.home, Some(DEV)), BOTH);
    assert_eq!(dev.not_as_installed(&stand.entry("al-plain")), None);

    // Changed beside it: not loaded. Repaired: what it fetched is there.
    std::fs::write(dir.join("main.py"), "# another\n").unwrap();
    assert_eq!(loaded(&stand.home, Some(DEV)), [BOTH[1]]);
    let report = dev.update(Some("al-plain")).unwrap();
    assert!(report.refused.is_empty(), "{:?}", report.refused);
    assert_eq!(loaded(&stand.home, Some(DEV)), BOTH);
    assert_eq!(
        std::fs::read_to_string(dir.join("tools/scanner/rules.db")).unwrap(),
        "fetched by the module"
    );
    assert_eq!(
        std::fs::read_to_string(dir.join("main.py")).unwrap(),
        "# stub\n"
    );

    // A file that cannot be read: nobody can say these are the files.
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let file = dir.join("main.py");
        std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o000)).unwrap();
        // Root reads it all the same: then there is nothing to see here.
        if std::fs::read(&file).is_err() {
            assert_eq!(loaded(&stand.home, Some(DEV)), [BOTH[1]]);
            let there = loadable(&stand.home, Some(DEV));
            assert!(
                there.notes[0].contains("its files could not be read"),
                "{:?}",
                there.notes
            );
        }
        std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o644)).unwrap();
    }
}

/// A repair that cannot be made changes nothing and says why: the website
/// away, files that are not the ones installed given under the same
/// version, a revoked version, access that ended. The module stays not
/// loaded, with its folder as it was.
#[test]
fn a_repair_that_cannot_be_made_says_why_and_changes_nothing() {
    let (_held, web) = site();
    let stand = Stand::new(web, "al-norepair");
    let dev = stand.member(DEV);
    let teams = stand.teams();
    let own = stand.own();
    for dir in [&teams, &own] {
        std::fs::write(dir.join("main.py"), "# edited\n").unwrap();
        std::fs::create_dir_all(dir.join("tools")).unwrap();
        std::fs::write(dir.join("tools/kept"), "kept").unwrap();
    }
    let as_it_was = |when: &str| {
        assert!(loaded(&stand.home, Some(DEV)).is_empty(), "{when}");
        for dir in [&teams, &own] {
            assert_eq!(
                std::fs::read_to_string(dir.join("main.py")).unwrap(),
                "# edited\n",
                "{when}"
            );
            assert_eq!(
                std::fs::read_to_string(dir.join("tools/kept")).unwrap(),
                "kept",
                "{when}"
            );
        }
        assert!(!stand.home.join(".tmp").exists(), "{when}");
    };
    let records = (stand.entry("al-plain"), stand.entry("org1/al-own"));

    // The website away.
    set_website(Some("http://127.0.0.1:9/site/api/v1".into()));
    let report = dev.update(None).unwrap();
    set_website(Some(web.site_api()));
    assert!(report.installed.is_empty());
    // The first one tried says so; the next is not tried at all.
    let said = refusal_of(&report, "org1/al-own");
    assert!(
        said.contains("org1/al-own 0.3.0 was not fetched again: the website cannot be asked now")
            && said.contains("It stays as it is, and is not loaded"),
        "{said}"
    );
    assert_eq!(
        report.notes,
        ["barracuda/al-plain: not tried: the website cannot be asked now"]
    );
    as_it_was("the website away");

    // Other files under the same version: not what was installed.
    let other = tmp("al-tree-other");
    copy(&module("al-plain", "1.0.0"), &other);
    std::fs::write(other.join("main.py"), "# not the release\n").unwrap();
    web.release("al-plain", "", "1.0.0", &other);
    let report = dev.update(Some("al-plain")).unwrap();
    let said = refusal_of(&report, "barracuda/al-plain");
    assert!(
        said.contains(
            "the files the website gives as al-plain 1.0.0 are not the ones that were \
             installed: nothing was replaced"
        ),
        "{said}"
    );
    as_it_was("other files under the same version");

    // The version was revoked: it is not fetched again.
    web.revoked_in(
        DEV,
        &[revocation(
            &stand.org1.owner(),
            "al-own",
            "0.3.0",
            "revoked",
            "it leaks",
        )],
    );
    dev.check_revocations(Wait::No).unwrap();
    let report = dev.update(Some("org1/al-own")).unwrap();
    let said = refusal_of(&report, "org1/al-own");
    assert!(
        said.contains("org1/al-own 0.3.0 is not fetched again")
            && said.contains("it leaks")
            && said.contains("limen-cli update org1/al-own --revoked"),
        "{said}"
    );
    as_it_was("revoked");
    web.revoked_in(DEV, &[]);
    dev.check_revocations(Wait::No).unwrap();

    // No access to it now: no longer a member of the workspace.
    let stranger = Registry::new(&stand.home)
        .with_keys(team_keys())
        .in_workspace(DEV, Arc::new(Bearer("another-token")));
    let report = stranger.update(Some("org1/al-own")).unwrap();
    let said = refusal_of(&report, "org1/al-own");
    assert!(
        said.contains(
            "org1/al-own 0.3.0 is not fetched again: you no longer have access to the \
             workspace it came through"
        ),
        "{said}"
    );
    as_it_was("no access");
    // The version is no longer given to the workspace.
    web.put(
        &format!("/site/api/v1/workspaces/{DEV}/modules/org1/al-own/versions/0.3.0"),
        404,
        r#"{"error":"version_not_found","error_description":"gone"}"#,
    );
    let report = dev.update(Some("org1/al-own")).unwrap();
    let said = refusal_of(&report, "org1/al-own");
    assert!(
        said.contains(
            "org1/al-own 0.3.0 is not fetched again: the website no longer gives you this \
             version"
        ),
        "{said}"
    );
    as_it_was("taken back");
    // Nobody signed in.
    let nobody = Registry::new(&stand.home)
        .with_keys(team_keys())
        .of_workspace(DEV);
    let report = nobody.update(Some("org1/al-own")).unwrap();
    assert!(
        refusal_of(&report, "org1/al-own").contains("nobody is signed in"),
        "{:?}",
        report.refused
    );
    as_it_was("signed out");
    assert_eq!(
        (stand.entry("al-plain"), stand.entry("org1/al-own")),
        records,
        "the record is as it was"
    );
}

/// The version that runs in another workspace is another folder: it is
/// unaffected, and runs there.
#[test]
fn another_workspaces_version_is_unaffected() {
    let (_held, web) = site();
    let stand = Stand::new(web, "al-elsewhere");
    stand.publish(BRANCH, "al-own", "0.4.0");
    let branch = stand.member(BRANCH);
    branch.add("org1/al-own").unwrap();
    assert_eq!(
        loaded(&stand.home, Some(BRANCH)),
        ["barracuda/al-plain/1.0.0", "org1/al-own/0.4.0"]
    );

    // Development's version is changed.
    std::fs::write(stand.own().join("main.py"), "# edited\n").unwrap();
    assert_eq!(loaded(&stand.home, Some(DEV)), [BOTH[0]]);
    // Branch 1 runs its own, and has nothing to say or to repair.
    let there = loadable(&stand.home, Some(BRANCH));
    assert!(
        there.altered.is_empty() && there.notes.is_empty(),
        "{:?}",
        there.notes
    );
    assert_eq!(
        loaded(&stand.home, Some(BRANCH)),
        ["barracuda/al-plain/1.0.0", "org1/al-own/0.4.0"]
    );
    assert_eq!(branch.not_as_installed(&stand.entry("org1/al-own")), None);
    assert!(
        branch
            .verify()
            .unwrap()
            .iter()
            .all(|item| item.status == VerifyStatus::Ok && !item.not_loaded)
    );
    let before = stand.fetched("al-own");
    let report = branch.update(Some("org1/al-own")).unwrap();
    assert!(report.installed.is_empty() && report.refused.is_empty());
    assert_eq!(stand.fetched("al-own"), before, "nothing was fetched");
    // With no workspace it has no version: nothing of it is looked at.
    assert_eq!(loaded(&stand.home, None), [BOTH[0]]);
    assert!(loadable(&stand.home, None).notes.is_empty());
    // And Development's is put right from Development.
    let dev = stand.member(DEV);
    stand.publish(DEV, "al-own", "0.3.0");
    let report = dev.update(Some("org1/al-own")).unwrap();
    assert!(report.refused.is_empty(), "{:?}", report.refused);
    assert_eq!(loaded(&stand.home, Some(DEV)), BOTH);
    assert_eq!(
        stand.entry("org1/al-own").version_in(Some(BRANCH)),
        "0.4.0",
        "Branch 1 runs what it ran"
    );
}

/// What an older Limen installed from the team's repository — on record
/// with the tag it was taken from — and the user's own copy keep the rules
/// they had: a changed file does not stop them.
#[test]
fn an_older_limens_install_and_the_users_own_keep_their_rules() {
    let (_held, web) = site();
    let stand = Stand::new(web, "al-older");
    let dev = stand.member(DEV);
    // As an older Limen left it, and the website took it over since.
    let path = stand.home.join("limen.lock");
    let mut lock = Lockfile::load(&path).unwrap();
    for entry in &mut lock.modules {
        if entry.name == "al-plain" {
            entry.installed[0].branch = "v1.0.0".into();
        }
    }
    lock.save(&path).unwrap();
    std::fs::write(stand.teams().join("topology.db"), "written by the module").unwrap();
    assert_eq!(loaded(&stand.home, Some(DEV)), BOTH);
    assert_eq!(dev.not_as_installed(&stand.entry("al-plain")), None);
    assert!(loadable(&stand.home, Some(DEV)).notes.is_empty());
    // A directory that the archive could not hold stops it, as it did.
    std::fs::create_dir_all(stand.teams().join("node_modules/limen")).unwrap();
    assert_eq!(loaded(&stand.home, Some(DEV)), [BOTH[1]]);
    std::fs::remove_dir_all(stand.teams().join("node_modules")).unwrap();

    // The user's own copy: theirs to edit.
    let mine = tmp("al-mine");
    copy(&module("al-mine", "0.1.0"), &mine);
    dev.add(mine.to_str().unwrap()).unwrap();
    let copied = stand.home.join("modules/local/al-mine");
    std::fs::write(copied.join("main.py"), "# edited by its developer\n").unwrap();
    std::fs::write(copied.join("notes.txt"), "mine").unwrap();
    assert!(
        loaded(&stand.home, Some(DEV)).contains(&"local/al-mine".to_string()),
        "{:?}",
        loaded(&stand.home, Some(DEV))
    );
    assert!(loadable(&stand.home, Some(DEV)).notes.is_empty());
}
