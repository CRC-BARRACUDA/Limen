//! Installing the module an optional function needs, into a session that is
//! already going.
//!
//! One test, in a file of its own: it points `LIMEN_HOME` somewhere else for
//! the whole process.

use std::path::{Path, PathBuf};
use std::time::Duration;

use limen_gui::worker::{Command, Event, RunTag, Worker};
use serde_json::{json, Value};

/// A Python module with one capability; `bump` counts in memory, so the count
/// says whether the process that answers is the one asked before.
fn module(root: &Path, name: &str, extra: &str) -> PathBuf {
    let dir = root.join(name);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(
        dir.join("limen.toml"),
        format!(
            "[module]\nname = \"{name}\"\nversion = \"1.0.0\"\nlanguage = \"python\"\n\
             entry = \"main.py\"\n\n[provides]\ncapabilities = [\"{name}\"]\n{extra}"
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
             \x20   return {{\"count\": count[0]}}\n\
             m.run()\n"
        ),
    )
    .unwrap();
    dir
}

/// The next event that `want` accepts; everything before it is let go.
fn wait<T>(worker: &Worker, mut want: impl FnMut(Event) -> Option<T>) -> T {
    loop {
        let evt = worker.rx.recv_timeout(Duration::from_secs(60)).expect("the worker answers");
        if let Event::Fatal(e) = &evt {
            panic!("the engine stopped: {e}");
        }
        if let Some(found) = want(evt) {
            return found;
        }
    }
}

fn bump(worker: &Worker, capability: &str) -> Result<Value, String> {
    worker.send(Command::Run {
        tag: RunTag::Action { module: None },
        capability: capability.into(),
        method: "bump".into(),
        params: json!({}),
    });
    wait(worker, |e| match e {
        Event::RunDone { result, .. } => Some(result),
        _ => None,
    })
}

#[test]
fn the_optional_module_is_installed_and_started_beside_what_is_running() {
    let base = std::env::temp_dir().join(format!("limen-optional-install-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&base);
    let home = base.join("home");
    let sources = base.join("sources");
    std::fs::create_dir_all(home.join("modules")).unwrap();
    // The only test in this binary, so nothing else reads it meanwhile.
    unsafe { std::env::set_var("LIMEN_HOME", &home) };

    // The module with the optional function, placed by hand; and the module
    // that function needs, somewhere it can be installed from.
    let owner = module(
        &sources,
        "owner",
        "\n[optional.capabilities]\n\"extra\" = \">=1.0\"\n\n\
         [optional.dependencies]\nextra = { path = \"../extra\" }\n",
    );
    module(&sources, "extra", "");

    let worker = Worker::spawn_bare(vec![home.join("modules"), owner.clone()]);
    let snap = wait(&worker, |e| match e {
        Event::Ready(snap) => Some(snap),
        _ => None,
    });
    if !snap.loaded.contains(&"owner".to_string()) {
        // No Python on this machine: the module was skipped, correctly, and
        // there is nothing running to add to.
        return;
    }
    assert!(!snap.loaded.contains(&"extra".to_string()));
    assert_eq!(bump(&worker, "owner").unwrap()["count"], 1);
    assert!(bump(&worker, "extra").is_err(), "not installed yet");

    // What the window sends when the user says Install.
    let manifest = limen_proto::Manifest::from_dir(&owner).unwrap();
    let deps: Vec<_> = manifest
        .optional
        .dependencies
        .iter()
        .map(|(name, dep)| (name.clone(), dep.dep()))
        .collect();
    worker.send(Command::AddOptional { owner_dir: owner.clone(), deps, accept_unsigned: false });

    let mut loaded = Vec::new();
    let (restarted, error) = wait(&worker, |e| match e {
        Event::Modules(snap) => {
            loaded = snap.loaded;
            None
        }
        Event::OptionalDone { restarted, error } => Some((restarted, error)),
        _ => None,
    });
    assert_eq!(error, None);
    assert!(restarted.is_empty(), "nothing that was running was restarted");
    assert!(loaded.contains(&"extra".to_string()), "it is running: {loaded:?}");
    assert!(home.join("modules/local/extra/limen.toml").is_file(), "and installed where modules live");

    assert_eq!(bump(&worker, "extra").unwrap()["count"], 1, "the new module answers");
    assert_eq!(
        bump(&worker, "owner").unwrap()["count"],
        2,
        "and the module that asked still has what it had"
    );

    worker.send(Command::Quit);
    std::thread::sleep(Duration::from_millis(200));
    std::fs::remove_dir_all(&base).ok();
}
