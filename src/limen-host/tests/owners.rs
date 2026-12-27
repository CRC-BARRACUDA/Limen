//! Two modules of one name, the team's and an organization's, in one host:
//! each goes by a name of its own, and what one keeps through the host —
//! its secrets, its data folder — the other never sees.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use limen_host::*;
use serde_json::json;

/// A Python module called `name` in its manifest, providing `capability`,
/// that keeps a secret and a file through the host and says where and what.
fn module(dir: &Path, name: &str, capability: &str) -> PathBuf {
    std::fs::create_dir_all(dir).unwrap();
    std::fs::write(
        dir.join("limen.toml"),
        format!(
            "[module]\nname = \"{name}\"\nversion = \"0.3.0\"\nlanguage = \"python\"\n\
             entry = \"main.py\"\n\n[provides]\ncapabilities = [\"{capability}\"]\n\n\
             [permissions]\nsecrets = true\n"
        ),
    )
    .unwrap();
    std::fs::write(
        dir.join("main.py"),
        format!(
            "import os\n\
             from limen_sdk import Module\n\
             m = Module(\"{name}\", capabilities=[\"{capability}\"])\n\
             @m.method(\"keep\")\n\
             def keep(params, host):\n\
             \x20   host.secret_set(\"api_key\", params[\"value\"])\n\
             \x20   where = host.data_dir()\n\
             \x20   with open(os.path.join(where, \"kept.txt\"), \"w\") as f:\n\
             \x20       f.write(params[\"value\"])\n\
             \x20   return {{\"data\": where}}\n\
             @m.method(\"kept\")\n\
             def kept(params, host):\n\
             \x20   where = host.data_dir()\n\
             \x20   return {{\"secret\": host.secret_get(\"api_key\"), \"names\": host.secret_names(),\n\
             \x20           \"data\": where, \"files\": sorted(os.listdir(where))}}\n\
             m.run()\n"
        ),
    )
    .unwrap();
    dir.to_path_buf()
}

/// The vault, as a map: (the module it is asked for, the secret's name).
#[derive(Default)]
struct Kept(Mutex<BTreeMap<(String, String), String>>);

impl SecretStore for Kept {
    fn get(&self, module: &str, name: &str) -> Result<Option<String>, SecretError> {
        Ok(self
            .0
            .lock()
            .unwrap()
            .get(&(module.into(), name.into()))
            .cloned())
    }
    fn set(&self, module: &str, name: &str, value: &str) -> Result<(), SecretError> {
        self.0
            .lock()
            .unwrap()
            .insert((module.into(), name.into()), value.into());
        Ok(())
    }
    fn delete(&self, module: &str, name: &str) -> Result<bool, SecretError> {
        Ok(self
            .0
            .lock()
            .unwrap()
            .remove(&(module.into(), name.into()))
            .is_some())
    }
    fn names(&self, module: &str) -> Result<Vec<String>, SecretError> {
        Ok(self
            .0
            .lock()
            .unwrap()
            .keys()
            .filter(|(m, _)| m == module)
            .map(|(_, n)| n.clone())
            .collect())
    }
}

#[test]
fn the_teams_module_and_an_organizations_of_one_name_share_nothing() {
    let home = std::env::temp_dir().join(format!("limen-host-owners-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&home);
    std::fs::create_dir_all(&home).unwrap();
    // This test binary's alone: the data folders are under Limen's home.
    unsafe { std::env::set_var("LIMEN_HOME", &home) };
    let vault = Arc::new(Kept::default());
    set_secret_store(Some(vault.clone()));

    let teams = module(
        &home.join("modules/barracuda/sysinfo/0.3.0"),
        "sysinfo",
        "sysinfo",
    );
    let org1 = module(
        &home.join("modules/org1/sysinfo/0.3.0"),
        "sysinfo",
        "sysinfo.org1",
    );
    let org2 = module(
        &home.join("modules/org2/sysinfo/0.3.0"),
        "sysinfo",
        "sysinfo.org2",
    );
    let mut host = Host::load_of(&[
        (teams, None),
        (org1, Some("org1".to_string())),
        (org2, Some("org2".to_string())),
    ])
    .unwrap();
    host.set_logger(Arc::new(|_: &str| {}));

    // Three modules, not one in place of the others; each by its own name,
    // and by the manifest's inside it.
    let names: Vec<&str> = host
        .module_specs()
        .iter()
        .map(|m| m.name.as_str())
        .collect();
    assert_eq!(names, ["sysinfo", "org1/sysinfo", "org2/sysinfo"]);
    assert!(
        host.module_specs()
            .iter()
            .all(|m| m.manifest_name() == "sysinfo")
    );
    assert!(host.in_place().is_empty(), "{:?}", host.in_place());
    assert!(
        host.failed_modules().is_empty(),
        "{:?}",
        host.failed_modules()
    );

    host.start().unwrap();
    if !host.missing_runtimes().is_empty() {
        // No Python on this machine: nothing can be started to ask.
        return;
    }
    assert!(
        host.failed_modules().is_empty(),
        "{:?}",
        host.failed_modules()
    );

    for (capability, value) in [
        ("sysinfo", "the team's"),
        ("sysinfo.org1", "org1's"),
        ("sysinfo.org2", "org2's"),
    ] {
        host.invoke(capability, "keep", json!({ "value": value }))
            .unwrap();
    }
    let data = |capability: &str| {
        let said = host.invoke(capability, "kept", json!({})).unwrap();
        // Each finds its own secret, the only one it can name, and its own
        // file, the only one in its folder.
        assert_eq!(said["names"], json!(["api_key"]), "{capability}");
        assert_eq!(said["files"], json!(["kept.txt"]), "{capability}");
        (
            said["secret"].as_str().unwrap().to_string(),
            PathBuf::from(said["data"].as_str().unwrap()),
        )
    };
    let (teams_secret, teams_data) = data("sysinfo");
    let (org1_secret, org1_data) = data("sysinfo.org1");
    let (org2_secret, org2_data) = data("sysinfo.org2");
    assert_eq!(
        (
            teams_secret.as_str(),
            org1_secret.as_str(),
            org2_secret.as_str()
        ),
        ("the team's", "org1's", "org2's")
    );

    // The team's where it always was; an organization's where no module's
    // own name leads.
    assert_eq!(teams_data, home.join("state/modules/sysinfo"));
    assert_eq!(org1_data, home.join("state/organizations/org1/sysinfo"));
    assert_eq!(org2_data, home.join("state/organizations/org2/sysinfo"));
    for (dir, value) in [
        (&teams_data, "the team's"),
        (&org1_data, "org1's"),
        (&org2_data, "org2's"),
    ] {
        assert_eq!(
            std::fs::read_to_string(dir.join("kept.txt")).unwrap(),
            value
        );
    }

    // The vault was asked by what each goes by.
    let asked: Vec<String> = vault
        .0
        .lock()
        .unwrap()
        .keys()
        .map(|(module, _)| module.clone())
        .collect();
    assert_eq!(asked, ["org1/sysinfo", "org2/sysinfo", "sysinfo"]);

    host.shutdown();
    set_secret_store(None);
}

/// Whose a module is comes from where Limen installed it. A name that
/// could not be a folder's, in either half, is not loaded at all.
#[test]
fn an_owner_or_a_name_that_is_not_one_plain_word_is_not_loaded() {
    let root = std::env::temp_dir().join(format!("limen-host-owners-odd-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let dir = module(&root.join("a"), "sysinfo", "sysinfo");
    for owner in ["", "..", "org1/x", "org 1", "../org1", ".org1"] {
        assert!(
            ModuleSpec::from_manifest_dir_of(&dir, Some(owner)).is_err(),
            "{owner:?}"
        );
    }
    let spec = ModuleSpec::from_manifest_dir_of(&dir, Some("org1")).unwrap();
    assert_eq!(
        (spec.name.as_str(), spec.owner.as_deref()),
        ("org1/sysinfo", Some("org1"))
    );
    // With no owner: as it always was.
    let spec = ModuleSpec::from_manifest_dir(&dir).unwrap();
    assert_eq!(
        (
            spec.name.as_str(),
            spec.owner.as_deref(),
            spec.manifest_name()
        ),
        ("sysinfo", None, "sysinfo")
    );
}

/// A module called `sysinfo` in `dir` that provides `sysinfo` and says
/// whose it is.
fn fork(dir: &Path, whose: &str) -> PathBuf {
    std::fs::create_dir_all(dir).unwrap();
    std::fs::write(
        dir.join("limen.toml"),
        "[module]\nname = \"sysinfo\"\nversion = \"0.3.0\"\nlanguage = \"python\"\n\
         entry = \"main.py\"\n\n[provides]\ncapabilities = [\"sysinfo\"]\n",
    )
    .unwrap();
    std::fs::write(
        dir.join("main.py"),
        format!(
            "from limen_sdk import Module\n\
             m = Module(\"sysinfo\", capabilities=[\"sysinfo\"])\n\
             @m.method(\"whose\")\n\
             def whose(params, host):\n\
             \x20   return {{\"whose\": \"{whose}\"}}\n\
             m.run()\n"
        ),
    )
    .unwrap();
    dir.to_path_buf()
}

fn chosen(of: &[(&str, &str)]) -> BTreeMap<String, String> {
    of.iter()
        .map(|(c, m)| (c.to_string(), m.to_string()))
        .collect()
}

/// Two modules provide one capability — the team's and an organization's
/// fork that kept it. One runs: the team's until the user says otherwise,
/// the one they chose from then on; the other is listed with why it does
/// not run and how to change that.
#[test]
fn of_two_that_provide_one_capability_the_one_chosen_runs() {
    let root = std::env::temp_dir().join(format!("limen-host-owners-fork-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let dirs = vec![
        (
            fork(&root.join("barracuda/sysinfo/0.3.0"), "the team's"),
            None,
        ),
        (
            fork(&root.join("org1/sysinfo/0.3.0"), "org1's"),
            Some("org1".to_string()),
        ),
    ];
    let whose = |host: &Host| -> Option<String> {
        if !host.missing_runtimes().is_empty() {
            return None;
        }
        let said = host.invoke("sysinfo", "whose", json!({})).unwrap();
        Some(said["whose"].as_str().unwrap().to_string())
    };
    let quiet = |host: &mut Host| host.set_logger(Arc::new(|_: &str| {}));

    // No choice made: the team's, and the fork says how to be the one.
    let mut host = Host::load_of(&dirs).unwrap();
    quiet(&mut host);
    let aside = host.failed_modules();
    assert_eq!(aside.len(), 1, "{aside:?}");
    let why = &aside["org1/sysinfo"];
    assert!(
        why.contains("capability sysinfo is already provided by **sysinfo**")
            && why.contains("limen-cli prefer org1/sysinfo"),
        "{why}"
    );
    host.start().unwrap();
    let Some(runs) = whose(&host) else { return };
    assert_eq!(runs, "the team's");
    host.shutdown();

    // The organization's chosen: it runs, and the team's is the one aside.
    let mut host = Host::load_chosen(&dirs, chosen(&[("sysinfo", "org1/sysinfo")])).unwrap();
    quiet(&mut host);
    let aside = host.failed_modules();
    assert_eq!(aside.len(), 1, "{aside:?}");
    assert!(
        aside["sysinfo"].contains("already provided by **org1/sysinfo**")
            && aside["sysinfo"].contains("limen-cli prefer sysinfo"),
        "{aside:?}"
    );
    host.start().unwrap();
    assert_eq!(whose(&host).as_deref(), Some("org1's"));

    // The choice changed while it runs: nothing is stopped for it by a
    // refresh that restarts nothing…
    host.set_chosen(chosen(&[("sysinfo", "sysinfo")]));
    host.refresh_of(&dirs, &[]).unwrap();
    assert_eq!(whose(&host).as_deref(), Some("org1's"));
    assert!(host.failed_modules().contains_key("sysinfo"));
    // …and one that restarts them makes it so.
    host.refresh_of(&dirs, &["sysinfo".to_string(), "org1/sysinfo".to_string()])
        .unwrap();
    assert_eq!(whose(&host).as_deref(), Some("the team's"));
    assert!(
        host.failed_modules().contains_key("org1/sysinfo"),
        "{:?}",
        host.failed_modules()
    );
    host.shutdown();

    // A choice of a module that is not here, or of one that does not
    // provide the capability, chooses nothing: the team's runs.
    for choice in [("sysinfo", "org2/sysinfo"), ("other", "org1/sysinfo")] {
        let mut host = Host::load_chosen(&dirs, chosen(&[choice])).unwrap();
        quiet(&mut host);
        assert!(
            host.failed_modules().contains_key("org1/sysinfo"),
            "{choice:?}"
        );
        host.start().unwrap();
        assert_eq!(whose(&host).as_deref(), Some("the team's"), "{choice:?}");
        host.shutdown();
    }
}
