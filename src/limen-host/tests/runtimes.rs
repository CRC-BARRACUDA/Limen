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

/// An archive as Quick Setup downloads one: `python/bin/python3` (or
/// `python/python.exe`), packed with `tar`. Returns its bytes and their
/// SHA-256.
fn archive(tag: &str, marker: &str) -> (Vec<u8>, &'static str) {
    use sha2::{Digest, Sha256};
    let dir = std::env::temp_dir().join(format!("limen-rt-pack-{}-{tag}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let inside = if cfg!(windows) {
        "python/python.exe"
    } else {
        "python/bin/python3"
    };
    std::fs::create_dir_all(dir.join(inside).parent().unwrap()).unwrap();
    std::fs::write(dir.join(inside), marker).unwrap();
    let packed = dir.join("packed.tar.gz");
    let status = std::process::Command::new("tar")
        .arg("-czf")
        .arg(&packed)
        .arg("-C")
        .arg(&dir)
        .arg("python")
        .status()
        .unwrap();
    assert!(status.success());
    let bytes = std::fs::read(&packed).unwrap();
    let sum: String = Sha256::digest(&bytes)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    let _ = std::fs::remove_dir_all(&dir);
    (bytes, Box::leak(sum.into_boxed_str()))
}

/// What is downloaded is run, so it is checked first: an archive that is
/// not the one Limen was built to expect is deleted, nothing of it is
/// unpacked, and the interpreter that was there stays.
#[test]
fn a_download_with_the_wrong_checksum_is_deleted_and_nothing_is_unpacked() {
    let base = std::env::temp_dir().join(format!("limen-rt-sum-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&base);
    let (good, sum) = archive("good", "the interpreter");
    let (bad, bad_sum) = archive("bad", "something else");
    assert_ne!(sum, bad_sum);
    let expected = Source {
        url: "https://example.invalid/python.tar.gz",
        sha256: sum,
        top_dir: None,
    };
    let download = runtimes_dir(&base).join(".python-download");
    let fetch = |bytes: Vec<u8>| {
        move |url: &str, to: &std::path::Path| {
            assert_eq!(url, "https://example.invalid/python.tar.gz");
            std::fs::write(to, bytes).map_err(|e| e.to_string())
        }
    };

    // Another file than the expected one: refused.
    let said = install_from(&base, Runtime::Python, &expected, fetch(bad.clone())).unwrap_err();
    assert!(
        said.contains("is not the file Limen expects")
            && said.contains(bad_sum)
            && said.contains(sum)
            && said.contains("It was deleted; nothing was unpacked or run"),
        "{said}"
    );
    assert!(!download.exists(), "the download was left behind");
    assert!(
        !runtimes_dir(&base).join("python").exists(),
        "something was unpacked"
    );
    assert!(bundled(&base, Runtime::Python).is_none());

    // The expected one: installed, and the download cleared.
    install_from(&base, Runtime::Python, &expected, fetch(good.clone())).unwrap();
    let interpreter = bundled(&base, Runtime::Python).expect("installed");
    assert_eq!(
        std::fs::read_to_string(&interpreter).unwrap(),
        "the interpreter"
    );
    assert!(!download.exists());

    // And a wrong one afterwards leaves what is installed as it is. So does
    // a download that never came, or came cut short.
    let cut = good[..good.len() / 2].to_vec();
    for bytes in [bad, cut, Vec::new()] {
        let said = install_from(&base, Runtime::Python, &expected, fetch(bytes)).unwrap_err();
        assert!(said.contains("is not the file Limen expects"), "{said}");
        assert!(!download.exists());
        assert_eq!(
            std::fs::read_to_string(&interpreter).unwrap(),
            "the interpreter"
        );
    }
    let said = install_from(&base, Runtime::Python, &expected, |_, _| {
        Err("download failed".to_string())
    })
    .unwrap_err();
    assert_eq!(said, "download failed");
    // The checksum is compared whatever its letters' case.
    let upper = Source {
        url: expected.url,
        sha256: Box::leak(sum.to_uppercase().into_boxed_str()),
        top_dir: None,
    };
    install_from(&base, Runtime::Python, &upper, fetch(good)).unwrap();
    let _ = std::fs::remove_dir_all(&base);
}

/// Every archive in the table has a checksum to be held to, and comes over
/// TLS from its publisher.
#[test]
fn every_archive_in_the_table_has_its_checksum() {
    assert!(!SOURCES.is_empty());
    for (runtime, os, arch, source) in SOURCES {
        let what = format!("{} {os}/{arch}", runtime.display());
        assert!(
            source.sha256.len() == 64
                && source
                    .sha256
                    .chars()
                    .all(|c| c.is_ascii_digit() || ('a'..='f').contains(&c)),
            "{what}: {:?} is not a SHA-256",
            source.sha256
        );
        assert!(
            source
                .url
                .starts_with("https://github.com/astral-sh/python-build-standalone/")
                || source.url.starts_with("https://nodejs.org/dist/"),
            "{what}: {}",
            source.url
        );
    }
    // No two entries for one platform: the second would never be used.
    for (i, (runtime, os, arch, _)) in SOURCES.iter().enumerate() {
        assert!(
            !SOURCES[..i]
                .iter()
                .any(|(r, o, a, _)| r == runtime && o == os && a == arch),
            "{} {os}/{arch} twice",
            runtime.display()
        );
    }
}
