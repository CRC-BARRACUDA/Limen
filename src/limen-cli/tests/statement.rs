//! The line that is signed for a module, as `limen-cli module-statement`
//! prints it and as `scripts/sign-module.sh` signs it: the team's, which
//! does not change by a byte — Limen 0.36.0 verifies it — and another
//! publisher's, which names the owner.

use std::path::{Path, PathBuf};
use std::process::{Command, Output};

/// What Limen 0.36.0's own `module-statement` prints for the module in
/// `limen-registry/tests/fixtures/signed-module`: taken from that build.
const AS_0_36_0: &str = "limen-module signed-demo 1.2.3 sha256:35d5de4f7df2f0b13c8eae1b68ab0ac28366070e37a132221f8b1c12bc7109a5\n";

fn fixture() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../limen-registry/tests/fixtures/signed-module")
}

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

fn statement(args: &[&str]) -> Output {
    let home = tmp("statement-home");
    Command::new(env!("CARGO_BIN_EXE_limen-cli"))
        .arg("module-statement")
        .args(args)
        .arg(fixture())
        .env("LIMEN_HOME", &home)
        .env("LIMEN_WEBSITE_URL", "http://127.0.0.1:9")
        .current_dir(&home)
        .output()
        .unwrap()
}

#[test]
fn without_an_owner_the_line_is_byte_for_byte_what_0_36_0_signs() {
    let out = statement(&[]);
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(out.stdout, AS_0_36_0.as_bytes());
}

#[test]
fn with_an_owner_the_line_names_the_module_in_full() {
    let out = statement(&["--owner", "org-1"]);
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(
        String::from_utf8(out.stdout).unwrap(),
        AS_0_36_0.replace(" signed-demo ", " org-1/signed-demo ")
    );
}

#[test]
fn an_owner_that_no_publisher_has_is_refused_and_nothing_is_printed() {
    // The team's modules have no owner in their line; the rest are names
    // the website gives no workspace, or no names at all.
    for owner in [
        "barracuda",
        "limen",
        "local",
        "github",
        "Org",
        "a/b",
        "a b",
        "",
        "..",
        "org_1",
    ] {
        let out = statement(&["--owner", owner]);
        assert!(!out.status.success(), "{owner:?}");
        assert!(
            out.stdout.is_empty(),
            "{owner:?}: nothing to sign by mistake"
        );
        let said = String::from_utf8_lossy(&out.stderr);
        let why = if owner == "barracuda" {
            "signed without an owner"
        } else {
            "is no publisher's name"
        };
        assert!(said.contains(why), "{owner:?}: {said}");
    }
}

/// `program` is there to run.
#[cfg(unix)]
fn has(program: &str) -> bool {
    Command::new(program)
        .arg("--version")
        .output()
        .is_ok_and(|out| out.status.success())
}

/// `scripts/sign-module.sh`, with a key made for the test in a keyring of
/// the test's own: what it signs is the line above — to the byte, since the
/// signature verifies over exactly those bytes and no others.
#[cfg(unix)]
#[test]
fn the_script_signs_the_same_line_and_the_owners_with_owner() {
    if !has("gpg") || !has("git") {
        eprintln!("skipped: no gpg or no git here");
        return;
    }
    let work = tmp("sign-script");
    // A Limen of the test's own: the script, and this build of limen-cli
    // where the script looks for one.
    let script = work.join("limen/scripts/sign-module.sh");
    std::fs::create_dir_all(script.parent().unwrap()).unwrap();
    std::fs::create_dir_all(work.join("limen/target/debug")).unwrap();
    std::fs::copy(
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../scripts/sign-module.sh"),
        &script,
    )
    .unwrap();
    std::os::unix::fs::symlink(
        env!("CARGO_BIN_EXE_limen-cli"),
        work.join("limen/target/debug/limen-cli"),
    )
    .unwrap();

    // Nobody's keyring, git settings or home but the test's.
    let gnupg = work.join("gnupg");
    std::fs::create_dir_all(&gnupg).unwrap();
    std::fs::set_permissions(&gnupg, std::os::unix::fs::PermissionsExt::from_mode(0o700)).unwrap();
    let run = |program: &str, args: &[&str]| -> Output {
        Command::new(program)
            .args(args)
            .env("HOME", &work)
            .env("GNUPGHOME", &gnupg)
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("LIMEN_HOME", work.join("home"))
            .env("LIMEN_WEBSITE_URL", "http://127.0.0.1:9")
            .env_remove("LIMEN_SIGN_KEY")
            .current_dir(&work)
            .output()
            .unwrap()
    };
    let ok = |out: Output, what: &str| -> String {
        assert!(
            out.status.success(),
            "{what}: {}\n{}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        );
        String::from_utf8_lossy(&out.stdout).into_owned()
    };
    ok(
        run(
            "gpg",
            &[
                "--batch",
                "--pinentry-mode",
                "loopback",
                "--passphrase",
                "",
                "--quick-generate-key",
                "limen test <test@example.invalid>",
                "ed25519",
                "sign",
                "never",
            ],
        ),
        "making a key",
    );
    let listed = ok(
        run("gpg", &["--batch", "--with-colons", "--list-keys"]),
        "listing it",
    );
    let key = listed
        .lines()
        .find(|l| l.starts_with("fpr:"))
        .and_then(|l| l.split(':').nth(9))
        .expect("the key's fingerprint")
        .to_string();

    // The module, as a repository: the fixture's files, committed.
    let repo = work.join("module");
    std::fs::create_dir_all(&repo).unwrap();
    for file in ["limen.toml", "main.py"] {
        std::fs::copy(fixture().join(file), repo.join(file)).unwrap();
    }
    let repo_dir = repo.to_str().unwrap();
    ok(run("git", &["init", "-q", repo_dir]), "git init");
    ok(run("git", &["-C", repo_dir, "add", "-A"]), "git add");
    ok(
        run(
            "git",
            &[
                "-C",
                repo_dir,
                "-c",
                "user.name=t",
                "-c",
                "user.email=t@example.invalid",
                "-c",
                "commit.gpgsign=false",
                "-c",
                "core.autocrlf=false",
                "commit",
                "-q",
                "-m",
                "module",
            ],
        ),
        "git commit",
    );

    let sign = |out: &Path, more: &[&str]| -> Output {
        let mut args = vec![
            script.to_str().unwrap(),
            repo_dir,
            "--out",
            out.to_str().unwrap(),
        ];
        args.extend_from_slice(more);
        Command::new("bash")
            .args(&args)
            .env("HOME", &work)
            .env("GNUPGHOME", &gnupg)
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("LIMEN_HOME", work.join("home"))
            .env("LIMEN_WEBSITE_URL", "http://127.0.0.1:9")
            .env("LIMEN_SIGN_KEY", &key)
            .current_dir(&work)
            .output()
            .unwrap()
    };
    // Whether `signature` is a good one of the test's key over `line`.
    let signs = |signature: &Path, line: &str| -> bool {
        let said = work.join("said");
        std::fs::write(&said, line).unwrap();
        run(
            "gpg",
            &[
                "--batch",
                "--verify",
                signature.to_str().unwrap(),
                said.to_str().unwrap(),
            ],
        )
        .status
        .success()
    };
    let theirs = AS_0_36_0.replace(" signed-demo ", " org-1/signed-demo ");

    // Without an owner: the line 0.36.0 verifies, and nothing else.
    let plain = work.join("out-plain");
    let said = ok(sign(&plain, &[]), "signing without an owner");
    assert!(
        said.contains(&format!(">> {}", AS_0_36_0.trim_end())),
        "{said}"
    );
    assert!(signs(&plain.join("limen-module.asc"), AS_0_36_0));
    assert!(!signs(&plain.join("limen-module.asc"), &theirs));
    assert!(!signs(
        &plain.join("limen-module.asc"),
        AS_0_36_0.trim_end()
    ));
    assert!(plain.join("signed-demo-1.2.3.tar.gz").is_file());

    // With one: the owner's line — and the files are still named by the
    // module's own name.
    let owned = work.join("out-owned");
    let said = ok(sign(&owned, &["--owner", "org-1"]), "signing with an owner");
    assert!(
        said.contains(&format!(">> {}", theirs.trim_end())),
        "{said}"
    );
    assert!(signs(&owned.join("limen-module.asc"), &theirs));
    assert!(!signs(&owned.join("limen-module.asc"), AS_0_36_0));
    assert!(owned.join("signed-demo-1.2.3.tar.gz").is_file());
    let names: Vec<String> = std::fs::read_dir(&owned)
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    assert_eq!(names.len(), 2, "{names:?}");

    // An owner no publisher has: nothing is signed.
    let refused = work.join("out-refused");
    let out = sign(&refused, &["--owner", "barracuda"]);
    assert!(!out.status.success());
    assert!(
        String::from_utf8_lossy(&out.stderr).contains("signed without an owner"),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(!refused.join("limen-module.asc").exists());

    // The agent gpg started for the test's keyring.
    let _ = run("gpgconf", &["--kill", "all"]);
    let _ = std::fs::remove_dir_all(&work);
}

/// The line signed for a build of Limen itself, as the packaging scripts
/// take it from `limen-cli release-statement`: the version, the file's
/// name, and the SHA-256 of its bytes.
#[test]
fn the_release_statement_names_the_version_the_file_and_its_digest() {
    let dir = tmp("release");
    let file = dir.join("Limen-1.0.0-linux-x86_64.tar.gz");
    std::fs::write(&file, b"abc").unwrap();
    let run = |version: &str, file: &Path| {
        Command::new(env!("CARGO_BIN_EXE_limen-cli"))
            .args(["release-statement", version])
            .arg(file)
            .env("LIMEN_HOME", &dir)
            .env("LIMEN_WEBSITE_URL", "http://127.0.0.1:9")
            .current_dir(&dir)
            .output()
            .unwrap()
    };
    let out = run("1.0.0", &file);
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    // SHA-256 of "abc".
    assert_eq!(
        String::from_utf8_lossy(&out.stdout),
        "limen-release 1.0.0 Limen-1.0.0-linux-x86_64.tar.gz \
         sha256:ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad\n"
    );

    // Not as another version than its name says: Limen would refuse it.
    let out = run("2.0.0", &file);
    assert!(!out.status.success());
    assert!(out.stdout.is_empty());
    assert!(
        String::from_utf8_lossy(&out.stderr).contains("is not named as a build of Limen 2.0.0"),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
}
