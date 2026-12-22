//! Reading a module's source spec, and what Limen's sources never name.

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
    // What an older Limen installed from a repository has nowhere to be
    // updated from.
    assert!(SourceSpec::from_lock_latest(&entry("git")).is_none());
    assert!(
        matches!(SourceSpec::from_lock_latest(&entry("path")), Some(SourceSpec::Path { path }) if path.to_str() == Some("/some/dir"))
    );
    // The website's module is its name, and nothing else.
    assert!(
        matches!(SourceSpec::from_lock_latest(&entry("website")), Some(SourceSpec::Website { name }) if name == "m")
    );
}

/// Every `.rs` file of the workspace that is built into Limen: `src/`,
/// without the tests.
fn sources(dir: &std::path::Path, found: &mut Vec<std::path::PathBuf>) {
    for entry in std::fs::read_dir(dir).unwrap().flatten() {
        let path = entry.path();
        let name = entry.file_name().to_string_lossy().into_owned();
        if path.is_dir() {
            if name != "tests" && name != "target" {
                sources(&path, found);
            }
        } else if name.ends_with(".rs") {
            found.push(path);
        }
    }
}

/// Nothing in Limen can ask GitHub: no source names its API, its raw files
/// or its archives, and `github.com` is written only where it is a link for
/// the user's browser or the reading of what an older Limen recorded.
#[test]
fn no_source_of_limen_names_a_github_host_to_ask() {
    let src = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .unwrap();
    let mut files = Vec::new();
    sources(src, &mut files);
    assert!(files.len() > 50, "the sources were found: {}", files.len());

    // Hosts that only a request would name.
    let asked = [
        "api.github.com",
        "raw.githubusercontent.com",
        "codeload.github.com",
        "objects.githubusercontent.com",
        "uploads.github.com",
    ];
    // Where `github.com` is written, and why it is not a request.
    let written = [
        // A repository an older Limen recorded, read to compare two names.
        "limen-registry/source.rs",
        // Links, opened in the browser when the user clicks them.
        "limen-registry/listing.rs",
        "limen-gui/app/pages.rs",
        "limen-gui/app/pages/about.rs",
        "limen-gui/main.rs",
        // The portable Python of "Quick Setup", downloaded when the user
        // asks for it. Not a module and not an update; where it comes from
        // is a decision of its own.
        "limen-host/runtimes.rs",
    ];
    let mut wrong = Vec::new();
    for file in &files {
        let text = std::fs::read_to_string(file).unwrap();
        let name = file
            .strip_prefix(src)
            .unwrap()
            .to_string_lossy()
            .replace('\\', "/");
        for host in asked {
            if text.contains(host) {
                wrong.push(format!("{name} names {host}"));
            }
        }
        if text.contains("github.com") && !written.contains(&name.as_str()) {
            wrong.push(format!("{name} names github.com"));
        }
        // And nothing runs `git` to fetch one.
        if text.contains("Command::new(\"git\")") && name != "limen-gui/build.rs" {
            wrong.push(format!("{name} runs git"));
        }
    }
    assert_eq!(wrong, Vec::<String>::new());
}
