//! Adding a module to a running host without restarting the rest.

use std::path::{Path, PathBuf};

use limen_host::*;
use serde_json::json;

/// A Python module with one capability. `bump` counts in memory, so its
/// answer says whether the process that answered is the one that was asked
/// before.
fn module(root: &Path, name: &str, version: &str) -> PathBuf {
    let dir = root.join(name);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(
        dir.join("limen.toml"),
        format!(
            "[module]\nname = \"{name}\"\nversion = \"{version}\"\nlanguage = \"python\"\n\
             entry = \"main.py\"\n\n[provides]\ncapabilities = [\"{name}\"]\n"
        ),
    )
    .unwrap();
    std::fs::write(
        dir.join("main.py"),
        format!(
            "from limen_sdk import Module\n\
             m = Module(\"{name}\", capabilities=[\"{name}\"])\n\
             count = [0]\n\
             @m.method(\"bump\")\n\
             def bump(params, host):\n\
             \x20   count[0] += 1\n\
             \x20   return {{\"count\": count[0], \"version\": \"{version}\"}}\n\
             m.run()\n"
        ),
    )
    .unwrap();
    dir
}

fn root(test: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("limen-host-refresh-{}-{test}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn quiet(host: &mut Host) {
    host.set_logger(std::sync::Arc::new(|_: &str| {}));
}

fn bump(host: &Host, capability: &str) -> (u64, String) {
    let v = host.invoke(capability, "bump", json!({})).expect("it answers");
    (v["count"].as_u64().unwrap(), v["version"].as_str().unwrap().to_string())
}

/// Whether there is a Python to run the modules with. Without one the host
/// skips them — correctly — and there is nothing here to test.
fn started(host: &Host) -> bool {
    host.missing_runtimes().is_empty()
}

/// The point of it: a module installed into a session in progress starts, and
/// the module that was already running is the same process it was — it still
/// has what it had counted.
#[test]
fn a_new_module_starts_and_the_running_one_keeps_its_state() {
    let root = root("add");
    let keeper = module(&root, "keeper", "1.0.0");
    let mut host = Host::load(std::slice::from_ref(&keeper)).unwrap();
    quiet(&mut host);
    host.start().unwrap();
    if !started(&host) {
        return;
    }
    assert_eq!(bump(&host, "keeper").0, 1);
    assert!(host.invoke("late", "bump", json!({})).is_err(), "not installed yet");

    let late = module(&root, "late", "1.0.0");
    host.refresh(&[keeper, late], &[]).unwrap();

    assert_eq!(bump(&host, "late").0, 1, "the new module answers");
    assert_eq!(bump(&host, "keeper").0, 2, "and the old one was not restarted");
    assert_eq!(host.capabilities(), vec!["keeper".to_string(), "late".to_string()]);
    assert!(host.failed_modules().is_empty());

    host.shutdown();
    std::fs::remove_dir_all(&root).ok();
}

/// An update has to be restarted to run its new code — and only it is.
#[test]
fn a_module_named_to_restart_runs_what_is_on_disk_now() {
    let root = root("restart");
    let keeper = module(&root, "keeper", "1.0.0");
    let other = module(&root, "other", "1.0.0");
    let dirs = [keeper, other];
    let mut host = Host::load(&dirs).unwrap();
    quiet(&mut host);
    host.start().unwrap();
    if !started(&host) {
        return;
    }
    assert_eq!(bump(&host, "keeper"), (1, "1.0.0".to_string()));
    assert_eq!(bump(&host, "other").0, 1);

    module(&root, "keeper", "2.0.0");
    host.refresh(&dirs, &["keeper".to_string()]).unwrap();

    assert_eq!(bump(&host, "keeper"), (1, "2.0.0".to_string()), "new code, new process");
    assert_eq!(bump(&host, "other").0, 2, "the other was left alone");
    let version = host.module_specs().iter().find(|s| s.name == "keeper").unwrap().version.clone();
    assert_eq!(version, "2.0.0");

    host.shutdown();
    std::fs::remove_dir_all(&root).ok();
}

/// A module that is running keeps its capability: one that turns up claiming
/// the same is the one refused, whichever folder is read first.
#[test]
fn a_newcomer_does_not_take_a_running_modules_capability() {
    let root = root("clash");
    let keeper = module(&root, "keeper", "1.0.0");
    let mut host = Host::load(std::slice::from_ref(&keeper)).unwrap();
    quiet(&mut host);
    host.start().unwrap();
    if !started(&host) {
        return;
    }
    assert_eq!(bump(&host, "keeper").0, 1);

    // Another module, in a folder that sorts first, providing "keeper" too.
    let rival = module(&root, "aaa", "1.0.0");
    let toml = std::fs::read_to_string(rival.join("limen.toml")).unwrap();
    std::fs::write(rival.join("limen.toml"), toml.replace("[\"aaa\"]", "[\"keeper\"]")).unwrap();
    host.refresh(&[rival, keeper], &[]).unwrap();

    assert!(host.failed_modules().contains_key("aaa"), "the newcomer is refused");
    assert_eq!(bump(&host, "keeper").0, 2, "the running one goes on answering");

    host.shutdown();
    std::fs::remove_dir_all(&root).ok();
}

/// What `needs` on a button is checked against.
#[test]
fn an_optional_capability_is_met_when_running_in_a_version_that_will_do() {
    use std::collections::HashSet;
    let root = root("met");
    let mut owner = ModuleSpec::from_manifest_dir(&module(&root, "owner", "1.0.0")).unwrap();
    owner.optional.insert("report".into(), ">=0.2".into());
    let report = |v: &str| ModuleSpec::from_manifest_dir(&module(&root, "report", v)).unwrap();
    let loaded: HashSet<String> = ["report".to_string()].into();
    let none = HashSet::new();

    let specs = vec![owner.clone(), report("0.2.1")];
    assert!(optional_met(Some(&owner), "report", &specs, &loaded));
    assert!(!optional_met(Some(&owner), "report", &specs, &none), "installed is not running");

    let old = vec![owner.clone(), report("0.1.0")];
    assert!(!optional_met(Some(&owner), "report", &old, &loaded), "too old for this owner");
    assert!(optional_met(None, "report", &old, &loaded), "but there, for one that asked no version");

    std::fs::remove_dir_all(&root).ok();
}
