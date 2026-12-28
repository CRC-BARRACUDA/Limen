//! Who holds a capability among the organizations' modules that provide
//! it: never the alphabet, never the newcomer. Each case in a home of its
//! own, in a temporary folder; nothing is started and nobody is asked.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use limen_core::Engine;
use limen_core::holders::Holders;
use limen_registry::{
    Installed, LockEntry, LockOwner, Lockfile, REVOKED, Revocations, Revoked, digest_dir,
};

/// `LIMEN_HOME` is one for the process: the cases take turns.
static HOME: Mutex<()> = Mutex::new(());

const DEV: &str = "id-dev";
const BRANCH: &str = "id-b1";

struct Stand {
    home: PathBuf,
    _turn: std::sync::MutexGuard<'static, ()>,
}

impl Stand {
    fn new(tag: &str) -> Stand {
        let turn = HOME.lock().unwrap_or_else(|e| e.into_inner());
        let home = std::env::temp_dir().join(format!("limen-holders-{}-{tag}", std::process::id()));
        let _ = std::fs::remove_dir_all(&home);
        std::fs::create_dir_all(home.join("modules")).unwrap();
        unsafe { std::env::set_var("LIMEN_HOME", &home) };
        Stand { home, _turn: turn }
    }

    fn lock(&self) -> Lockfile {
        Lockfile::load(&self.home.join("limen.lock")).unwrap_or_default()
    }

    /// `owner/name` at `version`, providing `capabilities`, installed —
    /// for every workspace, or as `only`'s own version. `owner`:
    /// `barracuda` is the team.
    fn put(
        &self,
        owner: &str,
        name: &str,
        version: &str,
        capabilities: &[&str],
        only: Option<&str>,
    ) {
        let dir = self
            .home
            .join("modules")
            .join(owner)
            .join(name)
            .join(version);
        std::fs::create_dir_all(&dir).unwrap();
        let provides: Vec<String> = capabilities.iter().map(|c| format!("\"{c}\"")).collect();
        std::fs::write(
            dir.join("limen.toml"),
            format!(
                "[module]\nname = \"{name}\"\nversion = \"{version}\"\nlanguage = \"python\"\n\
                 entry = \"main.py\"\n\n[provides]\ncapabilities = [{}]\n",
                provides.join(", ")
            ),
        )
        .unwrap();
        std::fs::write(dir.join("main.py"), format!("# {owner}/{name} {version}\n")).unwrap();
        let mut lock = self.lock();
        let was = lock
            .modules
            .iter()
            .find(|m| m.name == name && m.owner_dir() == owner)
            .cloned();
        let mut entry = was.unwrap_or(LockEntry {
            name: name.into(),
            source: "website".into(),
            repo: String::new(),
            path: String::new(),
            active: None,
            owner: Some(match owner {
                "barracuda" => LockOwner::Team,
                slug => LockOwner::Workspace {
                    id: format!("id-of-{slug}"),
                    slug: slug.into(),
                },
            }),
            active_in: Default::default(),
            installed: Vec::new(),
        });
        entry.installed.retain(|i| i.version != version);
        entry.installed.push(Installed {
            version: version.into(),
            digest: digest_dir(&dir).unwrap(),
            signed_by: String::new(),
            fingerprint: String::new(),
            commit: String::new(),
            branch: String::new(),
            only_in: only.iter().map(|id| id.to_string()).collect(),
        });
        match only {
            Some(id) => {
                entry.active_in.insert(id.to_string(), version.to_string());
            }
            None => entry.active = Some(version.into()),
        }
        lock.upsert(entry);
        lock.save(&self.home.join("limen.lock")).unwrap();
    }

    /// The entry of `owner/name` goes, and its files.
    fn remove(&self, owner: &str, name: &str) {
        let mut lock = self.lock();
        lock.modules
            .retain(|m| !(m.name == name && m.owner_dir() == owner));
        lock.save(&self.home.join("limen.lock")).unwrap();
        std::fs::remove_dir_all(self.home.join("modules").join(owner).join(name)).unwrap();
    }

    fn engine(&self, workspace: Option<&str>) -> Engine {
        Engine::load_in(&[self.home.join("modules")], workspace).unwrap()
    }

    /// Who provides `capability` in `workspace`: the module that is not
    /// put aside, if any.
    fn runs(&self, workspace: Option<&str>, capability: &str) -> Option<String> {
        let engine = self.engine(workspace);
        let aside = engine.failed_modules();
        let found: Vec<String> = engine
            .modules()
            .iter()
            .filter(|m| m.capabilities.iter().any(|c| c == capability))
            .filter(|m| !aside.contains_key(&m.name))
            .map(|m| m.name.clone())
            .collect();
        assert!(found.len() <= 1, "one module a capability: {found:?}");
        found.into_iter().next()
    }

    fn why_not(&self, workspace: Option<&str>, module: &str) -> String {
        let engine = self.engine(workspace);
        engine
            .failed_modules()
            .get(module)
            .cloned()
            .unwrap_or_default()
    }

    fn held(&self, workspace: Option<&str>) -> BTreeMap<String, String> {
        Holders::load(&self.home).of(workspace)
    }

    fn prefer(&self, capability: &str, module: &str) {
        std::fs::write(
            self.home.join("settings.json"),
            format!(r#"{{"providers":{{"{capability}":"{module}"}}}}"#),
        )
        .unwrap();
    }
}

fn holds(pairs: &[(&str, &str)]) -> BTreeMap<String, String> {
    pairs
        .iter()
        .map(|(capability, module)| (capability.to_string(), module.to_string()))
        .collect()
}

/// A newcomer whose owner's name comes first in the alphabet takes
/// nothing: the first to provide the capability holds it, and what is
/// said names both and the way to choose.
#[test]
fn a_newcomer_whose_owner_sorts_first_takes_nothing() {
    let stand = Stand::new("newcomer");
    stand.put("org2", "scan", "1.0.0", &["net.scan"], None);
    assert_eq!(stand.runs(None, "net.scan").as_deref(), Some("org2/scan"));
    assert_eq!(stand.held(None), holds(&[("net.scan", "org2/scan")]));

    stand.put("org1", "fork", "1.0.0", &["net.scan"], None);
    for _ in 0..2 {
        assert_eq!(stand.runs(None, "net.scan").as_deref(), Some("org2/scan"));
    }
    let why = stand.why_not(None, "org1/fork");
    assert!(
        why.contains("already provided by **org2/scan**")
            && why.contains("limen-cli prefer org1/fork"),
        "{why}"
    );
    let engine = stand.engine(None);
    assert_eq!(
        engine.contest_lines(),
        [
            "net.scan: org2/scan runs, org1/fork does not",
            "  to run org1/fork: limen-cli prefer org1/fork"
        ]
    );
    assert!(engine.holder_notes().is_empty());
    assert_eq!(stand.held(None), holds(&[("net.scan", "org2/scan")]));

    // Only the user moves it; and what they chose is who holds it then.
    stand.prefer("net.scan", "org1/fork");
    assert_eq!(stand.runs(None, "net.scan").as_deref(), Some("org1/fork"));
    assert_eq!(stand.held(None), holds(&[("net.scan", "org1/fork")]));
    std::fs::remove_file(stand.home.join("settings.json")).unwrap();
    assert_eq!(stand.runs(None, "net.scan").as_deref(), Some("org1/fork"));
}

/// An update that makes a module declare a capability another holds
/// takes nothing — though the module was installed first.
#[test]
fn an_update_that_adds_a_capability_held_by_another_takes_nothing() {
    let stand = Stand::new("update");
    stand.put("org1", "tools", "1.0.0", &["tools.list"], None);
    assert_eq!(
        stand.runs(None, "tools.list").as_deref(),
        Some("org1/tools")
    );
    stand.put("org2", "scan", "1.0.0", &["net.scan"], None);
    assert_eq!(stand.runs(None, "net.scan").as_deref(), Some("org2/scan"));

    // org1/tools 1.1.0 says it provides net.scan too.
    stand.remove("org1", "tools");
    stand.put("org1", "tools", "1.1.0", &["tools.list", "net.scan"], None);
    assert_eq!(stand.runs(None, "net.scan").as_deref(), Some("org2/scan"));
    // One module provides all it declares or nothing: it is put aside,
    // and said why. What it held stays its own.
    assert!(
        stand
            .why_not(None, "org1/tools")
            .contains("already provided by **org2/scan**")
    );
    assert_eq!(
        stand.held(None),
        holds(&[("net.scan", "org2/scan"), ("tools.list", "org1/tools")])
    );
}

/// The holder's version is revoked: it is installed and not loaded, and
/// the capability does not pass to another organization's module. The
/// call says who holds it, why it is not loaded, and how to choose.
#[test]
fn a_revoked_holders_capability_does_not_pass_on() {
    let stand = Stand::new("revoked");
    stand.put("org2", "scan", "1.0.0", &["net.scan"], None);
    assert_eq!(stand.runs(None, "net.scan").as_deref(), Some("org2/scan"));
    stand.put("org1", "fork", "1.0.0", &["net.scan"], None);
    Revocations {
        revoked: vec![Revoked {
            module: "org2/scan".into(),
            version: "1.0.0".into(),
            by: "platform".into(),
            reason: REVOKED.into(),
            note: String::new(),
            at: "2026-12-28T10:00:00Z".into(),
            from: vec!["public".into()],
            choice: None,
            undone: false,
        }],
        ..Default::default()
    }
    .save(&stand.home)
    .unwrap();

    assert_eq!(stand.runs(None, "net.scan"), None);
    let why = stand.why_not(None, "org1/fork");
    assert!(
        why.contains("held by **org2/scan**")
            && why.contains("its version 1.0.0 is turned off: it was revoked")
            && why.contains("does not pass to another module by itself")
            && why.contains("limen-cli prefer org1/fork"),
        "{why}"
    );
    let engine = stand.engine(None);
    let said = engine
        .run("net.scan", "anything", serde_json::Value::Null)
        .unwrap_err();
    let said = format!("{said:#}");
    assert!(
        said.contains("no provider for capability net.scan")
            && said.contains("held by org2/scan")
            && said.contains("it was revoked")
            && said.contains("limen-cli prefer org1/fork"),
        "{said}"
    );
    assert_eq!(stand.held(None), holds(&[("net.scan", "org2/scan")]));

    // No longer revoked: the holder runs again, as if nothing happened.
    std::fs::remove_file(stand.home.join("revocations.json")).unwrap();
    assert_eq!(stand.runs(None, "net.scan").as_deref(), Some("org2/scan"));
}

/// The holder is removed. One other provides the capability: it holds it
/// from then on, and that is said. Two others: none runs until the user
/// chooses — the alphabet decides nothing.
#[test]
fn a_removed_holder_leaves_it_to_the_only_other_and_to_nobody_among_several() {
    let stand = Stand::new("removed");
    stand.put("org3", "scan", "1.0.0", &["net.scan"], None);
    assert_eq!(stand.runs(None, "net.scan").as_deref(), Some("org3/scan"));
    stand.put("org2", "fork", "1.0.0", &["net.scan"], None);
    assert_eq!(stand.runs(None, "net.scan").as_deref(), Some("org3/scan"));

    // One other left.
    stand.remove("org3", "scan");
    let engine = stand.engine(None);
    assert_eq!(
        engine.holder_notes(),
        [
            "net.scan: org2/fork holds it from now on: org3/scan is no longer installed here, \
          or no longer provides it"
        ]
    );
    assert_eq!(stand.runs(None, "net.scan").as_deref(), Some("org2/fork"));
    assert_eq!(stand.held(None), holds(&[("net.scan", "org2/fork")]));
    assert!(stand.engine(None).holder_notes().is_empty(), "said once");

    // Two others left.
    stand.put("org1", "aaa", "1.0.0", &["net.scan"], None);
    stand.put("org4", "zzz", "1.0.0", &["net.scan"], None);
    assert_eq!(stand.runs(None, "net.scan").as_deref(), Some("org2/fork"));
    stand.remove("org2", "fork");
    let engine = stand.engine(None);
    assert_eq!(
        engine.holder_notes().len(),
        1,
        "{:?}",
        engine.holder_notes()
    );
    assert!(engine.holder_notes()[0].contains("none runs until you choose one"));
    assert_eq!(stand.runs(None, "net.scan"), None);
    assert_eq!(stand.held(None), holds(&[]));
    for (module, other) in [("org1/aaa", "org4/zzz"), ("org4/zzz", "org1/aaa")] {
        let why = stand.why_not(None, module);
        assert!(
            why.contains(&format!("also provided by {other}"))
                && why.contains("none of them was chosen: none runs")
                && why.contains(&format!("limen-cli prefer {module}")),
            "{why}"
        );
    }
    let engine = stand.engine(None);
    assert_eq!(
        engine.contest_lines()[0],
        "net.scan: none of org1/aaa, org4/zzz runs: several provide it, and none was chosen"
    );
    assert_eq!(
        engine.contested(),
        [(
            "net.scan".to_string(),
            vec![
                String::new(),
                "org1/aaa".to_string(),
                "org4/zzz".to_string()
            ]
        )]
    );
    // The user chooses: it runs, and holds it.
    stand.prefer("net.scan", "org4/zzz");
    assert_eq!(stand.runs(None, "net.scan").as_deref(), Some("org4/zzz"));
    assert_eq!(stand.held(None), holds(&[("net.scan", "org4/zzz")]));

    // The holder's new version no longer provides it: as if removed.
    std::fs::remove_file(stand.home.join("settings.json")).unwrap();
    stand.remove("org4", "zzz");
    stand.put("org4", "zzz", "2.0.0", &["other.thing"], None);
    assert_eq!(stand.runs(None, "net.scan").as_deref(), Some("org1/aaa"));
    assert_eq!(
        stand.held(None),
        holds(&[("net.scan", "org1/aaa"), ("other.thing", "org4/zzz")])
    );
}

/// Each workspace has its own holder: "no workspace" is one more.
#[test]
fn two_workspaces_have_their_own_holders() {
    let stand = Stand::new("workspaces");
    stand.put("org2", "scan", "1.0.0", &["net.scan"], Some(DEV));
    stand.put("org1", "fork", "1.0.0", &["net.scan"], Some(BRANCH));
    assert_eq!(
        stand.runs(Some(DEV), "net.scan").as_deref(),
        Some("org2/scan")
    );
    assert_eq!(
        stand.runs(Some(BRANCH), "net.scan").as_deref(),
        Some("org1/fork")
    );
    assert_eq!(stand.runs(None, "net.scan"), None);

    // Each gets the other's module too: nothing changes hands in either.
    stand.put("org1", "fork", "1.0.0", &["net.scan"], Some(DEV));
    stand.put("org2", "scan", "1.0.0", &["net.scan"], Some(BRANCH));
    assert_eq!(
        stand.runs(Some(DEV), "net.scan").as_deref(),
        Some("org2/scan")
    );
    assert_eq!(
        stand.runs(Some(BRANCH), "net.scan").as_deref(),
        Some("org1/fork")
    );
    assert_eq!(stand.held(Some(DEV)), holds(&[("net.scan", "org2/scan")]));
    assert_eq!(
        stand.held(Some(BRANCH)),
        holds(&[("net.scan", "org1/fork")])
    );
    assert_eq!(stand.held(None), holds(&[]));
}

/// The team's module arrives later: it runs, in place of the holder, and
/// that is said. The holder is still the holder when the team's goes.
#[test]
fn the_teams_module_arriving_later_runs_and_that_is_said() {
    let stand = Stand::new("team");
    stand.put("org2", "scan", "1.0.0", &["net.scan"], None);
    assert_eq!(stand.runs(None, "net.scan").as_deref(), Some("org2/scan"));
    stand.put("org1", "fork", "1.0.0", &["net.scan"], None);
    assert_eq!(stand.runs(None, "net.scan").as_deref(), Some("org2/scan"));

    stand.put("barracuda", "netscan", "1.0.0", &["net.scan"], None);
    assert_eq!(stand.runs(None, "net.scan").as_deref(), Some("netscan"));
    let lines = stand.engine(None).contest_lines();
    assert_eq!(
        lines[0],
        "net.scan: netscan runs, org1/fork, org2/scan do not"
    );
    assert_eq!(stand.held(None), holds(&[("net.scan", "org2/scan")]));

    stand.remove("barracuda", "netscan");
    assert_eq!(stand.runs(None, "net.scan").as_deref(), Some("org2/scan"));
}

/// Nothing on record and several provide it — a home from before the
/// record was kept: none runs until the user chooses.
#[test]
fn with_no_record_and_several_none_runs() {
    let stand = Stand::new("norecord");
    stand.put("org2", "scan", "1.0.0", &["net.scan"], None);
    stand.put("org1", "fork", "1.0.0", &["net.scan"], None);
    assert_eq!(stand.runs(None, "net.scan"), None);
    assert!(!Path::new(&stand.home.join("holders.json")).exists());
    stand.prefer("net.scan", "org2/scan");
    assert_eq!(stand.runs(None, "net.scan").as_deref(), Some("org2/scan"));
    assert_eq!(stand.held(None), holds(&[("net.scan", "org2/scan")]));
}
