//! `LIMEN_HOME` names Limen's folder as a whole path, or is not set: an
//! empty value does not make the current directory the folder, and a
//! relative one is read from where Limen was started.

use std::path::{Path, PathBuf};
use std::process::Command;

fn tmp(tag: &str) -> PathBuf {
    static N: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let dir = std::env::temp_dir().join(format!(
        "limen-cli-{}-{tag}-{}",
        std::process::id(),
        N.fetch_add(1, std::sync::atomic::Ordering::SeqCst)
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

/// The program, copied to a directory of its own: with no folder named it
/// is its own directory that is the folder, and that is not the build's.
fn own_copy() -> PathBuf {
    let dir = tmp("exe");
    let exe = dir.join(
        Path::new(env!("CARGO_BIN_EXE_limen-cli"))
            .file_name()
            .unwrap(),
    );
    std::fs::copy(env!("CARGO_BIN_EXE_limen-cli"), &exe).unwrap();
    exe
}

fn module_in(dir: &Path) {
    std::fs::create_dir_all(dir).unwrap();
    std::fs::write(
        dir.join("limen.toml"),
        "[module]\nname = \"here\"\nversion = \"1.0.0\"\nlanguage = \"python\"\n\
         entry = \"main.py\"\n\n[provides]\ncapabilities = [\"here\"]\n",
    )
    .unwrap();
    std::fs::write(dir.join("main.py"), "").unwrap();
}

#[test]
fn an_empty_limen_home_is_not_the_current_directory() {
    let exe = own_copy();
    let cwd = tmp("cwd");
    let source = tmp("source");
    module_in(&source.join("here"));
    let out = Command::new(&exe)
        .args(["add", source.join("here").to_str().unwrap()])
        .env("LIMEN_HOME", "")
        .env("LIMEN_WEBSITE_URL", "http://127.0.0.1:9")
        .current_dir(&cwd)
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(
        std::fs::read_dir(&cwd).unwrap().count(),
        0,
        "the current directory was made Limen's folder"
    );
    assert!(exe.parent().unwrap().join("limen.lock").is_file());
}

#[test]
fn a_relative_limen_home_is_read_from_where_limen_was_started() {
    let exe = own_copy();
    let cwd = tmp("cwd-rel");
    let source = tmp("source-rel");
    module_in(&source.join("here"));
    let out = Command::new(&exe)
        .args(["add", source.join("here").to_str().unwrap()])
        .env("LIMEN_HOME", "relhome")
        .env("LIMEN_WEBSITE_URL", "http://127.0.0.1:9")
        .current_dir(&cwd)
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(cwd.join("relhome/limen.lock").is_file());
    assert!(cwd.join("relhome/modules/local/here/limen.toml").is_file());
    assert!(!exe.parent().unwrap().join("limen.lock").exists());
}
