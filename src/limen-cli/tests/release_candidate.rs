//! This build is Limen 1.0.0-rc.1, a release candidate, and behaves as
//! 1.0.0 will: a module made for 1.0.0 loads in it, and the files the
//! packaging scripts make for it are named as a build of this version, the
//! candidate's and not the release's.

use std::path::{Path, PathBuf};
use std::process::{Command, Output};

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

fn limen(home: &Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_limen-cli"))
        .args(args)
        .env("LIMEN_HOME", home)
        .env("LIMEN_WEBSITE_URL", "http://127.0.0.1:9")
        .current_dir(home)
        .output()
        .unwrap()
}

/// The version this program was built as.
const VERSION: &str = env!("CARGO_PKG_VERSION");

#[test]
fn a_module_made_for_1_0_0_loads_in_this_build() {
    let home = tmp("rc-module");
    for (name, limen) in [("for-one", ">=1.0.0"), ("for-two", ">=2.0.0")] {
        let dir = home.join("modules/local").join(name);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            dir.join("limen.toml"),
            format!(
                "[module]\nname = \"{name}\"\nversion = \"0.3.0\"\nlanguage = \"python\"\n\
                 entry = \"main.py\"\nlimen = \"{limen}\"\n\n[provides]\n\
                 capabilities = [\"{name}\"]\n"
            ),
        )
        .unwrap();
        std::fs::write(dir.join("main.py"), "").unwrap();
    }
    // Asked to run what nobody provides: the modules are started, and the
    // ones that could not be are named. The one for 1.0.0 is not among
    // them; the one for a Limen that is not out yet is, with which it needs.
    let out = limen(&home, &["run", "nothing.here", "x"]);
    let said = String::from_utf8_lossy(&out.stderr);
    assert!(!out.status.success(), "{said}");
    assert!(
        said.contains(&format!("needs Limen >=2.0.0; this is Limen {VERSION}")),
        "{said}"
    );
    // (The stub is no module to start; that is all that is wrong with it.)
    assert!(
        !said
            .lines()
            .any(|l| l.contains("for-one") && l.contains("needs Limen")),
        "{said}"
    );
}

#[test]
fn the_release_statement_takes_this_versions_file_names() {
    let dir = tmp("rc-statement");
    let statement = |version: &str, name: &str| {
        let file = dir.join(name);
        std::fs::write(&file, b"abc").unwrap();
        let out = Command::new(env!("CARGO_BIN_EXE_limen-cli"))
            .args(["release-statement", version])
            .arg(&file)
            .env("LIMEN_HOME", &dir)
            .env("LIMEN_WEBSITE_URL", "http://127.0.0.1:9")
            .current_dir(&dir)
            .output()
            .unwrap();
        (
            out.status.success(),
            String::from_utf8_lossy(&out.stdout).into_owned(),
        )
    };
    // As both packaging scripts name them.
    for name in [
        format!("Limen-{VERSION}-linux-x86_64.tar.gz"),
        format!("Limen-{VERSION}-windows-x86_64.7z"),
        format!("Limen-{VERSION}-windows-x86_64.exe"),
    ] {
        let (ok, line) = statement(VERSION, &name);
        assert!(ok, "{name}");
        assert_eq!(
            line,
            format!(
                "limen-release {VERSION} {name} \
                 sha256:ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad\n"
            )
        );
    }
    // A candidate's file is not a build of the release, nor the other way.
    assert!(!statement("1.0.0", "Limen-1.0.0-rc.1-linux-x86_64.tar.gz").0);
    assert!(!statement("1.0.0-rc.1", "Limen-1.0.0-linux-x86_64.tar.gz").0);
    assert!(statement("1.0.0", "Limen-1.0.0-linux-x86_64.tar.gz").0);
}

/// The version as `scripts/package-linux.sh` reads it out of `Cargo.toml`,
/// by the script's own line: the one this program was built as, whole.
#[cfg(unix)]
#[test]
fn the_packaging_script_reads_this_version() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let script = std::fs::read_to_string(root.join("scripts/package-linux.sh")).unwrap();
    let line = script
        .lines()
        .find(|l| l.starts_with("ver=$("))
        .expect("the line that reads the version");
    let stem = script
        .lines()
        .find(|l| l.starts_with("stem="))
        .expect("the line that names the files");
    assert_eq!(stem, "stem=\"Limen-${ver}-linux-${arch}\"");
    let out = Command::new("sh")
        .arg("-c")
        .arg(format!("{line}\nprintf '%s' \"$ver\""))
        .current_dir(&root)
        .output()
        .unwrap();
    assert_eq!(String::from_utf8_lossy(&out.stdout), VERSION);
}
