//! Which script runtimes are available, and from where.

use limen_host::runtimes::*;

#[test]
fn status_without_bundled_is_system_or_missing() {
    // An empty base has no bundled interpreter, so status must come from PATH
    // (System) or be Missing — never Bundled.
    let base = std::env::temp_dir().join("limen-rt-none");
    assert!(!matches!(
        status(&base, Runtime::Python),
        RuntimeStatus::Bundled(_)
    ));
}

/// Network + ~30MB download. Run explicitly:
///   cargo test -p limen-host --  --ignored quick_setup_python
#[test]
#[ignore]
fn quick_setup_python() {
    let base = std::env::temp_dir().join(format!("limen-rt-install-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&base);
    std::fs::create_dir_all(&base).unwrap();

    install(&base, Runtime::Python).expect("install python");

    // Now it should resolve as Bundled and actually run.
    let cmd = match status(&base, Runtime::Python) {
        RuntimeStatus::Bundled(p) => p,
        other => panic!("expected Bundled, got {other:?}"),
    };
    let out = std::process::Command::new(&cmd)
        .args(["-c", "print(1+1)"])
        .output()
        .unwrap();
    assert_eq!(String::from_utf8_lossy(&out.stdout).trim(), "2");

    std::fs::remove_dir_all(&base).ok();
}

fn program(dir: &std::path::Path, cmd: &str, body: &[u8]) -> std::path::PathBuf {
    std::fs::create_dir_all(dir).unwrap();
    let file = dir.join(if cfg!(windows) { format!("{cmd}.exe") } else { cmd.to_string() });
    std::fs::write(&file, body).unwrap();
    file
}

fn scratch(test: &str) -> std::path::PathBuf {
    let dir = std::env::temp_dir().join(format!("limen-rt-find-{}-{test}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    dir
}

/// What Windows leaves on the PATH where Python is not installed: a file
/// called `python3.exe` with nothing in it. The real interpreter, further down
/// the PATH and under the other name, is the one to run.
#[test]
fn an_empty_stand_in_does_not_hide_the_interpreter_behind_it() {
    let root = scratch("behind");
    program(&root.join("aliases"), "python3", b"");
    let real = program(&root.join("python"), "python", b"not empty");

    let found = find([root.join("aliases"), root.join("python")], &["python3", "python"]);
    assert_eq!(found, Some(real));
    std::fs::remove_dir_all(&root).ok();
}

/// And where the stand-in is all there is, there is no interpreter: it does
/// not run, so the runtime is missing and Quick Setup is offered.
#[test]
fn an_empty_stand_in_alone_is_no_interpreter() {
    let root = scratch("alone");
    program(&root, "python3", b"");

    assert_eq!(find([root.clone()], &["python3", "python"]), None);
    std::fs::remove_dir_all(&root).ok();
}

/// Within a folder the names are tried in the order given; across folders the
/// PATH's own order wins, as it does in a shell.
#[test]
fn the_path_is_searched_in_its_own_order() {
    let root = scratch("order");
    let first = program(&root.join("a"), "python", b"x");
    program(&root.join("b"), "python3", b"x");

    assert_eq!(find([root.join("a"), root.join("b")], &["python3", "python"]), Some(first));
    std::fs::remove_dir_all(&root).ok();
}
