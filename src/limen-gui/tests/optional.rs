//! What the window offers when a button needs a module that is not there.

use limen_core::{Launch, ModuleSpec};
use limen_gui::app::*;
use limen_proto::manifest::{DetailedOptionalDep, OptionalDep};

fn module(name: &str, version: &str) -> ModuleSpec {
    ModuleSpec {
        name: name.into(),
        owner: None,
        display_name: None,
        version: version.into(),
        description: None,
        authors: vec![],
        tags: vec![],
        repo: None,
        os: vec![],
        capabilities: vec![],
        requires: Default::default(),
        optional: Default::default(),
        optional_deps: Default::default(),
        permissions: Default::default(),
        language: limen_proto::manifest::Language::Native,
        launch: Launch::Native("x".into()),
        cwd: std::path::PathBuf::from("."),
    }
}

fn owner() -> ModuleSpec {
    let mut m = module("sysinfo", "1.0.0");
    m.optional_deps
        .insert("report".into(), OptionalDep::Short(">=0.1".into()));
    m.optional_deps.insert(
        "virustotal".into(),
        OptionalDep::Detailed(DetailedOptionalDep {
            version: Some(">=1.0".into()),
            provides: vec!["vt.lookup".into()],
            ..Default::default()
        }),
    );
    m
}

fn needs(caps: &[&str]) -> Vec<String> {
    caps.iter().map(|c| c.to_string()).collect()
}

/// One function, one module: asking for a report does not offer the lookup.
#[test]
fn only_the_module_for_the_missing_capability_is_offered() {
    let (items, unknown) = offer_items(&owner(), &needs(&["report.build"]), &[]);
    assert!(unknown.is_empty());
    assert_eq!(items.len(), 1);
    assert_eq!(items[0].name, "report");
    assert_eq!(items[0].source, ">=0.1", "the versions that will do");
    assert_eq!(items[0].installed, None, "an install");

    let (items, _) = offer_items(&owner(), &needs(&["vt.lookup"]), &[]);
    assert_eq!(items.iter().map(|i| i.name.as_str()).collect::<Vec<_>>(), ["virustotal"]);
}

/// A module that is installed and still does not do is an update, and says
/// which version is there now.
#[test]
fn a_module_already_installed_is_offered_as_an_update() {
    let installed = [module("report", "0.1.0")];
    let (items, _) = offer_items(&owner(), &needs(&["report.build"]), &installed);
    assert_eq!(items[0].installed.as_deref(), Some("0.1.0"));
}

/// Two missing capabilities from one module offer it once.
#[test]
fn a_module_wanted_twice_is_offered_once() {
    let (items, _) = offer_items(&owner(), &needs(&["report.build", "report.pdf"]), &[]);
    assert_eq!(items.len(), 1);
}

/// A manifest that names no module for a capability cannot be helped, and the
/// window says so rather than offering an install that would change nothing.
#[test]
fn a_capability_with_no_module_named_for_it_is_reported() {
    let bare = module("sysinfo", "1.0.0");
    let (items, unknown) = offer_items(&bare, &needs(&["report.build"]), &[]);
    assert!(items.is_empty());
    assert_eq!(unknown, needs(&["report.build"]));
}
