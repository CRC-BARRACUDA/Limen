//! Reading a module's source spec: a repo, a branch, a tag.

use limen_registry::*;

fn entry(source: &str) -> LockEntry {
    LockEntry {
        name: "m".into(),
        source: source.into(),
        repo: if source == "git" {
            "owner/repo".into()
        } else {
            String::new()
        },
        path: if source == "path" {
            "/some/dir".into()
        } else {
            String::new()
        },
        active: Some("0.1.0".into()),
        owner: None,
        active_in: Default::default(),
        installed: Vec::new(),
    }
}

#[test]
fn an_update_is_fetched_from_where_the_entry_says_and_names_no_version() {
    // Update must be UNPINNED so a module can move past its installed version
    // (the bug fixed in 0.5.2 — pinned update could never reach a newer tag).
    match SourceSpec::from_lock_latest(&entry("git")) {
        SourceSpec::Git { repo, version } => {
            assert_eq!(repo, "owner/repo");
            assert_eq!(version, None, "update must not pin to the installed version");
        }
        _ => panic!("expected a git spec"),
    }
    assert!(
        matches!(SourceSpec::from_lock_latest(&entry("path")), SourceSpec::Path { path } if path.to_str() == Some("/some/dir"))
    );
    // The website's module is its name, and nothing else.
    assert!(
        matches!(SourceSpec::from_lock_latest(&entry("website")), SourceSpec::Website { name } if name == "m")
    );
}
