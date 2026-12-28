//! The window's workspace switcher: what it shows, what a pick means, and
//! the worker asking the website for the user's workspaces with the
//! window's sign-in — and with nobody's once they sign out.
//!
//! The worker's test is alone in pointing `LIMEN_HOME`, the keychain's
//! stand-in file (debug builds only) and the platform somewhere else for
//! the whole process; the others read none of them.

use std::time::Duration;

use limen_core::workspace::CurrentWorkspace;
use limen_gui::app::{picked, switcher};
use limen_gui::i18n;
use limen_gui::worker::{Command, Event, Worker};
use limen_registry::MemberError;
use limen_registry::website::Workspace;

#[path = "../../limen-core/tests/support/platform.rs"]
mod platform;
#[path = "../../limen-registry/tests/support/mod.rs"]
mod support;

fn workspace(id: &str, slug: &str, name: &str) -> Workspace {
    serde_json::from_value(
        serde_json::json!({"id": id, "slug": slug, "name": name, "role": "member"}),
    )
    .unwrap()
}

fn current(id: &str, slug: &str, name: &str) -> CurrentWorkspace {
    CurrentWorkspace {
        id: id.into(),
        slug: slug.into(),
        name: name.into(),
    }
}

/// The language is the whole process's: the tests that say something in
/// one hold this while they do.
static LANGUAGE: std::sync::Mutex<()> = std::sync::Mutex::new(());

#[test]
fn the_switcher_lists_the_workspaces_with_no_workspace_first() {
    let _language = LANGUAGE.lock().unwrap_or_else(|e| e.into_inner());
    i18n::set_locale(i18n::Lang::En);
    let list = [
        workspace("id-dev", "dev", "Development"),
        workspace("id-b1", "branch-1", "Branch"),
        workspace("id-b2", "branch-2", "Branch"),
        workspace("id-odd", "odd", "No workspace"),
    ];
    let shown = switcher(&list, None);
    // Two of one name, and one named as "no workspace" is: told apart by
    // the short name.
    assert_eq!(
        shown.options,
        [
            "No workspace",
            "Development",
            "Branch (branch-1)",
            "Branch (branch-2)",
            "No workspace (odd)"
        ]
    );
    assert_eq!(shown.value, "No workspace");
    // The current one is what it says, by its id — whatever it was called
    // when it was chosen.
    let shown = switcher(&list, Some(&current("id-b2", "old-slug", "Old name")));
    assert_eq!(shown.value, "Branch (branch-2)");
    // One that is no longer listed is still what it says, and no option.
    let gone = current("id-gone", "gone", "Gone");
    let shown = switcher(&list, Some(&gone));
    assert_eq!(shown.value, "Gone");
    assert!(!shown.options.contains(&shown.value));
    assert_eq!(switcher(&[], Some(&gone)).options, ["No workspace"]);

    // A pick is the workspace of that option, with its id.
    assert_eq!(picked(&list, "No workspace"), Some(None));
    assert_eq!(
        picked(&list, "Development"),
        Some(Some(current("id-dev", "dev", "Development")))
    );
    assert_eq!(
        picked(&list, "Branch (branch-2)"),
        Some(Some(current("id-b2", "branch-2", "Branch")))
    );
    assert_eq!(
        picked(&list, "No workspace (odd)").unwrap().unwrap().id,
        "id-odd"
    );
    assert_eq!(picked(&list, "Gone"), None);
    assert_eq!(
        picked(&list, "Branch"),
        None,
        "which of the two is not guessed"
    );

    // A workspace that modules are installed under stays when the
    // website no longer lists it, after the listed ones and marked: no
    // access, or — with nobody signed in — signed out. While the website
    // has not said, it is not marked: that is not "no access".
    use limen_gui::app::{Unreachable, picked_among, switcher_with, unlisted};
    let remembered = |id: &str, slug: &str, name: &str, ended: bool| limen_registry::Remembered {
        id: id.into(),
        slug: slug.into(),
        name: name.into(),
        ended,
    };
    let known = [
        remembered("id-dev", "dev", "Development", false),
        remembered("id-old", "old", "Old Team", true),
        remembered("id-b3", "branch-3", "Branch", false),
    ];
    let kept = unlisted(&known, &list, true);
    assert_eq!(
        kept.iter()
            .map(|k| (k.workspace.id.as_str(), k.why))
            .collect::<Vec<_>>(),
        [("id-old", Some(Unreachable::NoAccess)), ("id-b3", None)],
        "one that is listed is not kept twice"
    );
    let shown = switcher_with(&list, &kept, Some(&current("id-old", "old", "Old Team")));
    assert_eq!(
        shown.options[5..],
        ["Old Team (no access)", "Branch (branch-3)"]
    );
    assert_eq!(shown.options.len(), 7);
    assert_eq!(shown.value, "Old Team (no access)");
    // It is a workspace to work in: picked, it is that one.
    assert_eq!(
        picked_among(&list, &kept, "Old Team (no access)"),
        Some(Some(current("id-old", "old", "Old Team")))
    );
    assert_eq!(picked_among(&list, &kept, "No workspace"), Some(None));
    assert_eq!(
        picked_among(&list, &kept, "Development"),
        Some(Some(current("id-dev", "dev", "Development")))
    );
    assert_eq!(picked_among(&list, &kept, "Old Team"), None);
    // Nobody signed in: there is no list, and each of them stays, marked
    // as that — the one Limen works in among them.
    let kept = unlisted(&known, &[], false);
    assert!(kept.iter().all(|k| k.why == Some(Unreachable::SignedOut)));
    let shown = switcher_with(&[], &kept, Some(&current("id-dev", "dev", "Development")));
    assert_eq!(
        shown.options,
        [
            "No workspace",
            "Development (signed out)",
            "Old Team (signed out)",
            "Branch (signed out)"
        ]
    );
    assert_eq!(shown.value, "Development (signed out)");
    // Nothing installed under any: nothing is kept.
    assert!(unlisted(&[], &list, true).is_empty());

    i18n::set_locale(i18n::Lang::Uk);
    let uk_kept = switcher_with(&[], &kept, None);
    assert!(
        !uk_kept.options[1].contains("workspace.") && uk_kept.options[1] != shown.options[1],
        "{:?}",
        uk_kept.options
    );
    let uk = switcher(&list, None);
    assert_ne!(uk.options[0], "workspace.none");
    assert_ne!(uk.options[0], "No workspace");
    assert_ne!(i18n::t("workspace.hint"), "workspace.hint");
    i18n::set_locale(i18n::Lang::En);
}

fn wait<T>(worker: &Worker, mut want: impl FnMut(Event) -> Option<T>) -> T {
    loop {
        let evt = worker
            .rx
            .recv_timeout(Duration::from_secs(60))
            .expect("the worker answers");
        if let Event::Fatal(e) = &evt {
            panic!("the engine stopped: {e}");
        }
        if let Some(found) = want(evt) {
            return found;
        }
    }
}

/// What one asking for the list of modules brought: the modules, and
/// why the workspace's own were not among them, if they were not.
fn modules(
    worker: &Worker,
) -> (
    Vec<limen_registry::RemoteModule>,
    Option<(String, MemberError)>,
) {
    worker.send(Command::ListRemote);
    let (mut found, mut no) = (Vec::new(), None);
    wait(worker, |e| match e {
        Event::RemoteFound(m) => {
            found.push(m);
            None
        }
        Event::NoWorkspaceList { workspace, why } => {
            no = Some((workspace, why));
            None
        }
        Event::RemoteDone(end) => Some(end),
        _ => None,
    })
    .expect("the list");
    (found, no)
}

fn listed(worker: &Worker) -> Result<Vec<Workspace>, MemberError> {
    worker.send(Command::ListWorkspaces);
    wait(worker, |e| match e {
        Event::Workspaces(answer) => Some(answer),
        _ => None,
    })
}

#[test]
fn the_worker_asks_for_the_workspaces_with_the_windows_sign_in() {
    let home = std::env::temp_dir().join(format!("limen-gui-workspaces-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&home);
    std::fs::create_dir_all(home.join("modules")).unwrap();
    let (api, state) = platform::rotating_platform("rt-0");
    let keychain = home.join("keychain.json");
    std::fs::write(&keychain, serde_json::json!({ &api: "rt-0" }).to_string()).unwrap();
    // The only test in this binary that reads them.
    unsafe {
        std::env::set_var("LIMEN_HOME", &home);
        std::env::set_var("LIMEN_KEYCHAIN_FILE", &keychain);
        std::env::set_var("LIMEN_PLATFORM_URL", &api);
        std::env::set_var("LIMEN_PLATFORM_CLIENT_ID", "limen-test");
    }
    limen_registry::set_registry_cache_dir(home.clone());
    let (_held, web) = support::site();
    web.put(
        "/site/api/v1/workspaces",
        200,
        r#"{"workspaces":[{"id":"id-dev","name":"Development","slug":"dev","role":"admin"}]}"#,
    );
    let worker = Worker::spawn_bare(vec![home.join("modules")]);
    wait(&worker, |e| matches!(e, Event::Ready(_)).then_some(()));
    let bearers = || -> Vec<String> {
        web.requests("/site/api/v1/workspaces")
            .iter()
            .filter(|head| head.starts_with("GET /site/api/v1/workspaces HTTP"))
            .filter_map(|head| {
                head.lines()
                    .find_map(|l| l.strip_prefix("Authorization: Bearer "))
                    .map(|t| t.trim().to_string())
            })
            .collect()
    };
    let before = bearers().len();

    // Listed, with the sign-in the keychain holds; and again with the
    // same token: one sign-in is kept, not one fetched per question.
    let list = listed(&worker).expect("listed");
    assert_eq!(list.len(), 1);
    assert_eq!(
        (list[0].slug.as_str(), list[0].name.as_str()),
        ("dev", "Development")
    );
    listed(&worker).expect("listed again");
    let used = bearers()[before..].to_vec();
    assert_eq!(used.len(), 2);
    assert_eq!(used[0], used[1]);
    assert_eq!(state.lock().unwrap().given, 1, "one refresh");

    // With no workspace the list is the one anybody is shown, asked with
    // no sign-in. In a workspace it is that workspace's: its private
    // modules among them, each marked, with the workspace it is through.
    use support::{Org, TEAM, entry};
    let org1 = Org::new("org1", "Org One");
    web.catalogue(&[("sysinfo", "", "1.0.0")]);
    web.members_only("/site/api/v1/workspaces/id-dev/", "*");
    web.listed_in(
        "id-dev",
        &[
            entry(TEAM, "sysinfo", "1.0.0", "public"),
            entry(&org1.owner(), "secret-probe", "0.3.0", "private"),
        ],
    );
    let names = |found: &[limen_registry::RemoteModule]| -> Vec<String> {
        found.iter().map(|m| m.name.clone()).collect()
    };
    let (found, no) = modules(&worker);
    assert_eq!(names(&found), ["sysinfo"]);
    assert!(no.is_none() && found[0].through.is_none());
    assert!(
        web.requests("/site/api/v1/modules")
            .iter()
            .all(|head| !head.contains("Authorization"))
    );
    worker.send(Command::Workspace(Some(current(
        "id-dev",
        "dev",
        "Development",
    ))));
    let (found, no) = modules(&worker);
    assert!(no.is_none(), "{no:?}");
    assert_eq!(names(&found), ["org1/secret-probe", "sysinfo"]);
    let private = &found[0];
    assert!(private.private);
    assert_eq!(private.owner.as_ref().unwrap().name, "Org One");
    assert_eq!(private.through.as_deref(), Some("Development"));
    assert!(!found[1].private && found[1].owner.is_none());
    // A workspace this user has no access to: said, and the list is the
    // one anybody is shown.
    web.members_only("/site/api/v1/workspaces/id-other/", "nobody-has-this");
    worker.send(Command::Workspace(Some(current(
        "id-other", "other", "Other",
    ))));
    let (found, no) = modules(&worker);
    assert_eq!(names(&found), ["sysinfo"]);
    assert_eq!(no, Some(("Other".to_string(), MemberError::AccessEnded)));
    worker.send(Command::Workspace(Some(current(
        "id-dev",
        "dev",
        "Development",
    ))));

    // In the workspace the private module is installed — asked first, as
    // any organization's — shown as having an update when there is one,
    // and updated.
    use limen_sign::testing::Signer;
    let key = Signer::new("org1");
    web.keys_of(&org1, &[(&key, "active")]);
    let publish = |version: &str| {
        let dir = support::tmp(&format!("gui-ws-tree-{version}"));
        support::copy(&support::module("secret-probe", version), &dir);
        let signature = support::signed_as(&key, "org1", &dir);
        web.publish_in(
            "id-dev",
            &org1,
            "secret-probe",
            version,
            &dir,
            Some(&signature),
            "private",
        );
        web.listed_in(
            "id-dev",
            &[
                entry(TEAM, "sysinfo", "1.0.0", "public"),
                entry(&org1.owner(), "secret-probe", version, "private"),
            ],
        );
    };
    publish("0.3.0");
    let ended = |worker: &Worker, word: &str| {
        wait(worker, |e| match e {
            Event::Status(status) if status.contains(word) => Some(status),
            _ => None,
        })
    };
    let has = || {
        let lock = limen_registry::Lockfile::load(&home.join("limen.lock")).unwrap_or_default();
        lock.by_id("org1/secret-probe")
            .map(|e| e.version_in(Some("id-dev")).to_string())
    };
    worker.send(Command::AddModule {
        name: "org1/secret-probe".into(),
    });
    let question = wait(&worker, |e| match e {
        Event::OrganizationQuestion { question, .. } => Some(question),
        _ => None,
    });
    assert!(question.first && has().is_none());
    ended(&worker, "install");
    worker.send(Command::AddAgreed {
        name: "org1/secret-probe".into(),
        agreed: limen_registry::Agreement {
            workspace_id: org1.id.clone(),
            fingerprints: vec![key.fingerprint.to_string()],
        },
    });
    assert_eq!(ended(&worker, "install"), "installed 1 module(s)");
    assert_eq!(has().as_deref(), Some("0.3.0"));
    publish("0.4.0");
    worker.send(Command::CheckModules);
    let updates = wait(&worker, |e| match e {
        Event::ModuleUpdates(map) if !map.is_empty() => Some(map),
        _ => None,
    });
    assert_eq!(
        updates.get("org1/secret-probe").map(String::as_str),
        Some("0.4.0")
    );
    worker.send(Command::UpdateModule {
        name: "org1/secret-probe".into(),
    });
    assert_eq!(ended(&worker, "updat"), "updated 1 module(s)");
    assert_eq!(has().as_deref(), Some("0.4.0"));

    // A module that needs another organization's: the user is asked about
    // each in turn, and the first yes still stands when the second is
    // given — the two are installed.
    let (third, fourth) = (
        Org::new("third", "Org Three"),
        Org::new("fourth", "Org Four"),
    );
    let (key3, key4) = (Signer::new("third"), Signer::new("fourth"));
    web.keys_of(&third, &[(&key3, "active")]);
    web.keys_of(&fourth, &[(&key4, "active")]);
    let chained = |org: &Org, key: &Signer, name: &str, more: &str| {
        let dir = support::tmp(&format!("gui-chain-{name}"));
        support::copy(&support::module(name, "1.0.0"), &dir);
        let manifest = std::fs::read_to_string(dir.join("limen.toml")).unwrap();
        std::fs::write(dir.join("limen.toml"), format!("{manifest}{more}")).unwrap();
        let signature = support::signed_as(key, &org.slug, &dir);
        web.publish_in(
            "id-dev",
            org,
            name,
            "1.0.0",
            &dir,
            Some(&signature),
            "private",
        );
        web.offers_in("id-dev", org, name, &["1.0.0"]);
    };
    chained(&fourth, &key4, "chain-tool", "");
    chained(
        &third,
        &key3,
        "chain-panel",
        "\n[dependencies]\n\"fourth/chain-tool\" = \">=1\"\n",
    );
    let asked_about = |worker: &Worker, cmd: Command| {
        worker.send(cmd);
        let question = wait(worker, |e| match e {
            Event::OrganizationQuestion { question, .. } => Some(question),
            _ => None,
        });
        ended(worker, "install");
        question.slug
    };
    let yes = |org: &Org, key: &Signer| Command::AddAgreed {
        name: "third/chain-panel".into(),
        agreed: limen_registry::Agreement {
            workspace_id: org.id.clone(),
            fingerprints: vec![key.fingerprint.to_string()],
        },
    };
    let first = asked_about(
        &worker,
        Command::AddModule {
            name: "third/chain-panel".into(),
        },
    );
    assert_eq!(first, "third");
    assert_eq!(asked_about(&worker, yes(&third, &key3)), "fourth");
    worker.send(yes(&fourth, &key4));
    assert_eq!(ended(&worker, "install"), "installed 2 module(s)");
    let lock = limen_registry::Lockfile::load(&home.join("limen.lock")).unwrap();
    assert!(lock.by_id("third/chain-panel").is_some() && lock.by_id("fourth/chain-tool").is_some());

    // Each module runs the version of the workspace: what is private to
    // Development is not loaded in another workspace, nor with none, and
    // is loaded again on the way back — from the disk, with nothing asked
    // of the website for it.
    let running = |worker: &Worker, to: Option<CurrentWorkspace>| -> Vec<String> {
        let id = to.as_ref().map(|w| w.id.clone());
        worker.send(Command::Workspace(to));
        wait(worker, |e| match e {
            Event::InWorkspace(now) => (now.map(|w| w.id) == id).then_some(()),
            _ => None,
        });
        worker.send(Command::Refresh);
        let (mut names, mut installed): (Vec<String>, Vec<String>) = wait(worker, |e| match e {
            Event::Modules(snap) => Some((
                snap.specs.iter().map(|m| m.name.clone()).collect(),
                snap.git_installed.clone(),
            )),
            _ => None,
        });
        names.sort();
        installed.sort();
        // What is not loaded here is not "installed" here either: the
        // window offers it, where the website does, as one to install.
        assert_eq!(installed, names);
        names
    };
    let fetched = || web.requests("/source").len();
    let had = fetched();
    let theirs = [
        "fourth/chain-tool",
        "org1/secret-probe",
        "third/chain-panel",
    ];
    assert_eq!(
        running(&worker, Some(current("id-other", "other", "Other"))),
        Vec::<String>::new()
    );
    assert_eq!(running(&worker, None), Vec::<String>::new());
    assert_eq!(
        running(&worker, Some(current("id-dev", "dev", "Development"))),
        theirs
    );
    assert_eq!(fetched(), had, "switching downloads nothing");

    // A version revoked while its module runs: at the check the module is
    // stopped — it is among the modules still, as one that is installed
    // and not loaded — and then the user is told, with what there is to
    // roll back to. The earlier version is on the disk, and is this
    // workspace's.
    web.revoked(&[]);
    web.revoked_in(
        "id-dev",
        &[support::revocation(
            &org1.owner(),
            "secret-probe",
            "0.4.0",
            "revoked",
            "it leaks",
        )],
    );
    worker.send(Command::CheckModules);
    let snap = wait(&worker, |e| match e {
        Event::Modules(snap) if !snap.stopped.is_empty() => Some(snap),
        _ => None,
    });
    assert_eq!(
        snap.stopped.keys().collect::<Vec<_>>(),
        ["org1/secret-probe"]
    );
    assert!(snap.specs.iter().any(|m| m.name == "org1/secret-probe"));
    assert!(
        snap.failed["org1/secret-probe"]
            .contains("installed, not loaded: it was revoked: it leaks"),
        "{:?}",
        snap.failed
    );
    assert!(
        snap.git_installed
            .contains(&"org1/secret-probe".to_string())
    );
    assert!(
        !snap.loaded.iter().any(|c| c.contains("secret-probe")),
        "{:?}",
        snap.loaded
    );
    let told = wait(&worker, |e| match e {
        Event::Revoked(shown) => Some(shown),
        _ => None,
    });
    assert_eq!(told.len(), 1);
    let shown = &told[0];
    assert_eq!(
        (
            shown.revoked.module.as_str(),
            shown.revoked.version.as_str()
        ),
        ("org1/secret-probe", "0.4.0")
    );
    assert!(shown.here && shown.revoked.unanswered());
    assert_eq!(shown.runs_in, [Some("id-dev".to_string())]);
    assert_eq!(
        shown.roll_back,
        Some(limen_registry::RollBackTo {
            version: "0.3.0".into(),
            on_disk: true
        })
    );
    assert_eq!(
        limen_gui::app::revocation_needs(shown),
        Some(limen_gui::app::RevocationNeeds::Answer)
    );
    // Nothing was removed, and nothing changed but that it does not run.
    assert_eq!(has().as_deref(), Some("0.4.0"));
    assert!(
        home.join("modules/org1/secret-probe/0.4.0/limen.toml")
            .is_file()
    );
    // Kept: it runs again. Then left off instead — a later answer
    // replaces an earlier one — and the running module stops at once.
    let answer = |answer: limen_registry::Answer| {
        worker.send(Command::AnswerRevoked {
            module: "org1/secret-probe".into(),
            version: "0.4.0".into(),
            answer,
        });
    };
    answer(limen_registry::Answer::Keep);
    assert_eq!(
        ended(&worker, "is kept"),
        "org1/secret-probe 0.4.0 is kept, though it was revoked"
    );
    let snap = wait(&worker, |e| match e {
        Event::Modules(snap) => Some(snap),
        _ => None,
    });
    assert!(snap.stopped.is_empty() && !snap.failed.contains_key("org1/secret-probe"));
    let told = wait(&worker, |e| match e {
        Event::Revoked(shown) => Some(shown),
        _ => None,
    });
    assert!(limen_gui::app::revocation_needs(&told[0]).is_none());
    assert!(
        limen_gui::app::revocation_reopens(&told[0]),
        "and can be changed"
    );
    answer(limen_registry::Answer::Wait);
    assert_eq!(
        ended(&worker, "stays installed"),
        "was: keep, now: wait. org1/secret-probe 0.4.0 stays installed and is not loaded"
    );
    let snap = wait(&worker, |e| match e {
        Event::Modules(snap) => Some(snap),
        _ => None,
    });
    assert_eq!(
        snap.stopped.keys().collect::<Vec<_>>(),
        ["org1/secret-probe"],
        "stopped at once"
    );
    assert!(
        !snap.loaded.iter().any(|c| c.contains("secret-probe")),
        "{:?}",
        snap.loaded
    );
    let told = wait(&worker, |e| match e {
        Event::Revoked(shown) => Some(shown),
        _ => None,
    });
    assert!(limen_gui::app::revocation_reopens(&told[0]));
    // Rolled back: the earlier version runs, from the disk.
    let had = fetched();
    answer(limen_registry::Answer::RollBack);
    assert_eq!(
        ended(&worker, "rolled back"),
        "was: wait, now: rollback. org1/secret-probe was rolled back to 0.3.0"
    );
    let snap = wait(&worker, |e| match e {
        Event::Modules(snap) => Some(snap),
        _ => None,
    });
    assert!(snap.stopped.is_empty() && !snap.failed.contains_key("org1/secret-probe"));
    assert_eq!(
        snap.specs
            .iter()
            .find(|m| m.name == "org1/secret-probe")
            .map(|m| m.version.as_str()),
        Some("0.3.0")
    );
    assert_eq!(has().as_deref(), Some("0.3.0"));
    assert_eq!(fetched(), had, "rolled back to what was kept");
    let told = wait(&worker, |e| match e {
        Event::Revoked(shown) => Some(shown),
        _ => None,
    });
    assert!(
        told.iter()
            .all(|shown| limen_gui::app::revocation_needs(shown).is_none())
    );
    // The revocation is undone: at the next check there is nothing left
    // to say of that version.
    web.revoked_in("id-dev", &[]);
    worker.send(Command::CheckModules);
    let told = wait(&worker, |e| match e {
        Event::Revoked(shown) => Some(shown),
        _ => None,
    });
    assert!(told.is_empty(), "{told:?}");
    assert!(
        limen_registry::Revocations::load(&home)
            .unwrap()
            .revoked
            .is_empty()
    );

    // Removed from the workspace while Limen is open: at the next check
    // its modules are marked as not updated — and nothing else happens
    // to them. They run, the versions they were.
    use limen_registry::NotUpdated;
    let dev = || Some(current("id-dev", "dev", "Development"));
    let before_it = running(&worker, dev());
    assert!(before_it.contains(&"org1/secret-probe".to_string()));
    let marks_of = |worker: &Worker, want: Option<NotUpdated>| {
        wait(worker, |e| match e {
            Event::NotUpdated(marks) if marks.get("org1/secret-probe").copied() == want => {
                Some(marks)
            }
            _ => None,
        })
    };
    web.members_only("/site/api/v1/workspaces/id-dev/", "nobody-has-this");
    worker.send(Command::CheckModules);
    let marks = marks_of(&worker, Some(NotUpdated::NoAccess));
    assert!(!marks.contains_key("sysinfo"), "{marks:?}");
    worker.send(Command::Refresh);
    let snap = wait(&worker, |e| match e {
        Event::Modules(snap) => Some(snap),
        _ => None,
    });
    let mut still: Vec<String> = snap.specs.iter().map(|m| m.name.clone()).collect();
    still.sort();
    assert_eq!(still, before_it);
    assert_eq!(
        snap.not_updated.get("org1/secret-probe"),
        Some(&NotUpdated::NoAccess)
    );
    // Not stopped: it is among the modules as one that runs, and is not
    // one that is installed and not loaded.
    assert!(snap.stopped.is_empty(), "{:?}", snap.stopped);
    assert!(
        !snap
            .failed
            .values()
            .any(|why| why.contains("installed, not loaded")),
        "{:?}",
        snap.failed
    );
    assert_eq!(has().as_deref(), Some("0.3.0"));
    assert!(
        limen_registry::Revocations::load(&home)
            .unwrap()
            .revoked
            .is_empty()
    );
    // The mark, in the user's words. A publisher that is gone is said
    // by its own name, not as "not updated".
    let (said, why) = limen_gui::app::not_updated_said(NotUpdated::NoAccess);
    assert!(
        !said.contains("module.") && !why.contains("module."),
        "{said}: {why}"
    );
    let (gone, why_gone) = limen_gui::app::not_updated_said(NotUpdated::PublisherGone);
    assert!(
        !gone.contains("module.") && !why_gone.contains("module.") && gone != said,
        "{gone}: {why_gone}"
    );
    // The website away says nothing of it: the mark stays as it was.
    limen_registry::set_website(Some("http://127.0.0.1:9/site/api/v1".into()));
    worker.send(Command::CheckModules);
    marks_of(&worker, Some(NotUpdated::NoAccess));
    limen_registry::set_website(Some(web.site_api()));
    // The website's list of the user's workspaces no longer has it —
    // asked for in the same round: it stays, as one with no access, for
    // the switcher; the one with nothing installed under it does not.
    use limen_gui::app::{Unreachable, switcher_with, unlisted};
    let the_list = web.document("/site/api/v1/workspaces");
    web.put(
        "/site/api/v1/workspaces",
        200,
        r#"{"workspaces":[{"id":"id-b1","name":"Branch 1","slug":"branch-1","role":"member"}]}"#,
    );
    worker.send(Command::CheckModules);
    let mine = wait(&worker, |e| match e {
        Event::Workspaces(Ok(mine)) if mine.len() == 1 => Some(mine),
        _ => None,
    });
    let known = limen_registry::Registry::new(&home).remembered_workspaces();
    let kept = unlisted(&known, &mine, true);
    assert_eq!(kept.len(), 1, "{kept:?}");
    assert_eq!(kept[0].workspace, current("id-dev", "dev", "Development"));
    assert_eq!(kept[0].why, Some(Unreachable::NoAccess));
    {
        let _language = LANGUAGE.lock().unwrap_or_else(|e| e.into_inner());
        i18n::set_locale(i18n::Lang::En);
        let shown = switcher_with(&mine, &kept, dev().as_ref());
        assert_eq!(
            shown.options,
            ["No workspace", "Branch 1", "Development (no access)"]
        );
        assert_eq!(shown.value, "Development (no access)");
    }
    // Left for "no workspace" and come back to: its versions run again,
    // from the disk.
    let had = fetched();
    assert!(!running(&worker, None).contains(&"org1/secret-probe".to_string()));
    assert_eq!(running(&worker, dev()), before_it);
    assert_eq!(fetched(), had);
    // The website away: the list is not read, and it is not "no access"
    // that follows from that — what was known stays.
    limen_registry::set_website(Some("http://127.0.0.1:9/site/api/v1".into()));
    worker.send(Command::CheckModules);
    wait(&worker, |e| match e {
        Event::Workspaces(Err(MemberError::Web(_))) => Some(()),
        _ => None,
    });
    limen_registry::set_website(Some(web.site_api()));
    assert!(limen_registry::Registry::new(&home).remembered_workspaces()[0].ended);
    // A member again: at the next check the marks go.
    web.put("/site/api/v1/workspaces", 200, the_list);
    web.members_only("/site/api/v1/workspaces/id-dev/", "*");
    worker.send(Command::CheckModules);
    marks_of(&worker, None);
    let mine = listed(&worker).expect("listed");
    let known = limen_registry::Registry::new(&home).remembered_workspaces();
    assert!(!known[0].ended && unlisted(&known, &mine, true).is_empty());

    // Somebody else signed in: the token in memory was the last user's,
    // and is not used for them.
    let last = bearers().last().cloned();
    assert_eq!(
        last,
        bearers().get(before).cloned(),
        "one sign-in all along"
    );
    worker.send(Command::SignInChanged);
    listed(&worker).expect("listed for the next user");
    assert_ne!(
        bearers().last().cloned(),
        last,
        "a token of the new sign-in"
    );

    // Signed out — the keychain holds nothing: said as that, and the
    // website is not asked.
    std::fs::write(&keychain, "{}").unwrap();
    worker.send(Command::SignInChanged);
    // The workspace's module runs on, and is marked: sign in to check
    // for updates.
    marks_of(&worker, Some(NotUpdated::SignedOut));
    worker.send(Command::Refresh);
    let snap = wait(&worker, |e| match e {
        Event::Modules(snap) => Some(snap),
        _ => None,
    });
    assert!(snap.specs.iter().any(|m| m.name == "org1/secret-probe"));
    assert!(snap.stopped.is_empty(), "{:?}", snap.stopped);
    assert_eq!(
        snap.not_updated.get("org1/secret-probe"),
        Some(&NotUpdated::SignedOut)
    );
    let asked = bearers().len();
    let no = listed(&worker).unwrap_err();
    assert!(matches!(no, MemberError::NotSignedIn(_)), "{no:?}");
    assert_eq!(bearers().len(), asked);
    // And the workspace's modules are not shown to them: the list is the
    // one anybody is shown, and the private module is not in it.
    let (found, no) = modules(&worker);
    assert_eq!(names(&found), ["sysinfo"]);
    let (through, why) = no.expect("said");
    assert_eq!(through, "Development");
    assert!(matches!(why, MemberError::NotSignedIn(_)), "{why:?}");
    assert!(
        state.lock().unwrap().refused.is_empty(),
        "no spent token was sent"
    );
    let _ = std::fs::remove_dir_all(&home);
}

/// A move between workspaces is asked about when it would stop a module
/// that is working: one whose version is another there, or that does not
/// run there. A working module the move does not change is no reason to
/// ask, and neither is an idle one that it does.
#[test]
fn a_switch_is_asked_about_when_it_stops_a_working_module() {
    use limen_gui::app::{stopped_by_switch, switch_question};
    use limen_registry::{Installed, LockEntry, LockOwner, Lockfile};
    let _language = LANGUAGE.lock().unwrap_or_else(|e| e.into_inner());
    i18n::set_locale(i18n::Lang::En);
    let installed = |version: &str| Installed {
        version: version.into(),
        digest: "sha256:0".into(),
        signed_by: String::new(),
        fingerprint: String::new(),
        commit: String::new(),
        branch: String::new(),
        only_in: Vec::new(),
    };
    let entry = |name: &str, owner: LockOwner, everywhere: Option<&str>, own: &[(&str, &str)]| {
        let mut versions: Vec<&str> = own.iter().map(|(_, v)| *v).collect();
        versions.extend(everywhere);
        LockEntry {
            name: name.into(),
            source: "website".into(),
            repo: String::new(),
            path: String::new(),
            active: everywhere.map(str::to_string),
            owner: Some(owner),
            active_in: own
                .iter()
                .map(|(w, v)| (w.to_string(), v.to_string()))
                .collect(),
            installed: versions.into_iter().map(installed).collect(),
        }
    };
    let org1 = || LockOwner::Workspace {
        id: "id-of-org1".into(),
        slug: "org1".into(),
    };
    let lock = Lockfile {
        modules: vec![
            // The team's: the same everywhere.
            entry("sysinfo", LockOwner::Team, Some("1.0.0"), &[]),
            // Two workspaces, two versions.
            entry(
                "probe",
                org1(),
                None,
                &[("id-dev", "0.3.0"), ("id-b1", "0.2.34")],
            ),
            // Development's alone.
            entry("panel", org1(), None, &[("id-dev", "1.0.0")]),
            // Public, and the same in both.
            entry("public", org1(), Some("2.0.0"), &[]),
        ],
        ..Default::default()
    };
    let dev = current("id-dev", "dev", "Development");
    let branch = current("id-b1", "branch-1", "Branch 1");
    let busy = |names: &[&str]| -> Vec<String> { names.iter().map(|n| n.to_string()).collect() };
    let stopped =
        |from: Option<&CurrentWorkspace>, to: Option<&CurrentWorkspace>, working: &[&str]| {
            stopped_by_switch(&lock, from, to, &busy(working))
        };
    // Nothing working: nothing to ask about, whatever the move changes.
    assert_eq!(
        stopped(Some(&dev), Some(&branch), &[]),
        Vec::<String>::new()
    );
    // Working, and the same in both: not touched by the move.
    assert_eq!(
        stopped(Some(&dev), Some(&branch), &["sysinfo", "org1/public"]),
        Vec::<String>::new()
    );
    // Working, and another version there, or none: asked about, by name.
    assert_eq!(
        stopped(
            Some(&dev),
            Some(&branch),
            &["sysinfo", "org1/probe", "org1/panel"]
        ),
        ["org1/panel", "org1/probe"]
    );
    assert_eq!(stopped(Some(&dev), None, &["org1/probe"]), ["org1/probe"]);
    assert_eq!(
        stopped(None, Some(&dev), &["sysinfo"]),
        Vec::<String>::new()
    );
    assert_eq!(
        stopped(Some(&dev), Some(&dev), &["org1/probe"]),
        Vec::<String>::new()
    );

    // The question names where to, and what stops.
    let (title, text) = switch_question(Some(&branch), &busy(&["org1/panel", "org1/probe"]));
    assert_eq!(title, "Switch to Branch 1?");
    assert!(
        text.starts_with("org1/panel, org1/probe: still working."),
        "{text}"
    );
    let (title, _) = switch_question(None, &busy(&["org1/probe"]));
    assert_eq!(title, "Switch to No workspace?");
}
