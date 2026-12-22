//! Picking a release, and unpacking what it points at.

use std::process::Command;

use limen_core::update::*;

/// The registry's stand-in for the website: Limen's own update is asked of
/// the same one.
#[path = "../../limen-registry/tests/support/mod.rs"]
mod support;
#[test]
fn local_update_dir_picks_newest_matching_archive() {
    let (os, arch) = platform_needle();
    let dir = std::env::temp_dir().join(format!("limen-updtest-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    for v in ["0.8.3", "9.9.9", "0.1.0"] {
        std::fs::write(dir.join(format!("Limen-{v}-{os}-{arch}.tar.gz")), b"x").unwrap();
    }
    // Wrong platform → ignored even though its version is higher.
    std::fs::write(dir.join("Limen-99.0.0-otheros-otherarch.tar.gz"), b"x").unwrap();

    let info = check_update_local(&dir, "0.8.4").expect("update found");
    assert_eq!(info.latest, "9.9.9");
    assert!(info
        .asset_url
        .as_deref()
        .unwrap()
        .ends_with(&format!("Limen-9.9.9-{os}-{arch}.tar.gz")));

    // Already up to date → nothing.
    assert!(check_update_local(&dir, "9.9.9").is_none());
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn version_comparison() {
    assert!(is_newer("0.2.0", "0.1.0"));
    assert!(is_newer("v1.0.0", "0.9.9"));
    assert!(is_newer("0.1.1", "0.1.0"));
    assert!(!is_newer("0.1.0", "0.1.0"));
    assert!(!is_newer("0.1.0", "0.2.0"));
    assert!(!is_newer("v0.1.0", "0.1.0"));
}

#[test]
fn version_comparison_edge_cases() {
    // Differing arity — missing components read as 0.
    assert!(!is_newer("1.2", "1.2.0"));
    assert!(!is_newer("1.2.0", "1.2"));
    // Components past patch are ignored.
    assert!(is_newer("1.2.4", "1.2.3.99"));
    // Pre-release-ish suffixes: only the leading digits count.
    assert!(is_newer("1.2.3-rc1", "1.2.2"));
    assert!(!is_newer("1.2.3-rc1", "1.2.3"));
    // Major dominates minor/patch.
    assert!(is_newer("2.0.0", "1.99.99"));
    // `v` prefix on either/both sides is normalized.
    assert!(is_newer("v2.0.0", "v1.0.0"));
    // Garbage never claims to be newer than a real version.
    assert!(!is_newer("", "0.0.1"));
}

#[test]
fn asset_selection_prefers_raw_then_archive() {
    let (os, arch) = platform_needle();
    let raw = format!("limen-{os}-{arch}");
    let tar = format!("limen-{os}-{arch}.tar.gz");
    let sha = format!("limen-{os}-{arch}.tar.gz.sha256");

    // Only a tarball + checksum → the tarball is chosen (not the checksum).
    let assets = vec![(tar.clone(), "u_tar".into()), (sha.clone(), "u_sha".into())];
    assert_eq!(select_asset(&assets).as_deref(), Some("u_tar"));

    // A raw binary present → preferred over the archive.
    let assets = vec![
        (tar.clone(), "u_tar".into()),
        (raw.clone(), "u_raw".into()),
        (sha.clone(), "u_sha".into()),
    ];
    assert_eq!(select_asset(&assets).as_deref(), Some("u_raw"));

    // Nothing for this platform → None.
    let assets = vec![("limen-other-arch.tar.gz".into(), "x".into())];
    assert_eq!(select_asset(&assets), None);
}

/// A `.7z` must never be mistaken for a raw binary. It once was, and the
/// updater renamed the archive over the running `Limen.exe` — which Windows
/// then refused to launch as an "Unsupported 16-Bit Application".
#[test]
fn archive_is_never_mistaken_for_a_raw_binary() {
    let (os, arch) = platform_needle();
    let sevenz = format!("limen-1.0.0-{os}-{arch}.7z");
    let sha = format!("{sevenz}.sha256");
    let exe = format!("limen-1.0.0-{os}-{arch}.exe");

    for name in [&sevenz, &format!("limen-{os}-{arch}.zip"), &format!("limen-{os}-{arch}.tgz")] {
        assert!(is_extractable_archive(name), "{name} must count as an archive");
    }

    // Archive + checksum only → the archive is chosen, to be extracted.
    let assets = vec![(sevenz.clone(), "u_7z".into()), (sha.clone(), "u_sha".into())];
    assert_eq!(select_asset(&assets).as_deref(), Some("u_7z"));

    // With a real binary alongside it, the binary wins — and the packaging
    // script names it with the platform tokens so it is visible at all.
    let assets = vec![
        (sevenz, "u_7z".into()),
        (exe, "u_exe".into()),
        (sha, "u_sha".into()),
    ];
    assert_eq!(select_asset(&assets).as_deref(), Some("u_exe"));
}

#[test]
fn extracts_binary_from_tarball() {
    // Build a tarball shaped like our release: <stem>/<exe> inside.
    let base = std::env::temp_dir().join(format!("limen-upd-test-{}", std::process::id()));
    let stem = base.join("Limen-9.9.9-linux-x86_64");
    std::fs::create_dir_all(&stem).unwrap();
    std::fs::write(stem.join("Limen"), b"#!/bin/true\n").unwrap();
    std::fs::write(stem.join("LICENSE"), b"gpl").unwrap();
    let archive = base.join("Limen-9.9.9-linux-x86_64.tar.gz");
    assert!(run_ok(Command::new("tar")
        .arg("-czf")
        .arg(&archive)
        .arg("-C")
        .arg(&base)
        .arg("Limen-9.9.9-linux-x86_64")));

    // Pretend the running exe is base/Limen; extract should find the inner one.
    let fake_exe = base.join("Limen");
    let exe_name = std::ffi::OsStr::new("Limen");
    let found = extract_binary(&archive, &fake_exe, exe_name, "limen.tar.gz").unwrap();
    assert_eq!(found.file_name().unwrap(), "Limen");
    assert_eq!(std::fs::read(&found).unwrap(), b"#!/bin/true\n");

    let _ = std::fs::remove_dir_all(&base);
}

/// The Windows packaging script emits a `.7z`, so the updater has to be able
/// to get the binary back out of one — otherwise it falls through to treating
/// the archive itself as the new executable.
#[test]
fn extracts_binary_from_7z() {
    let base = std::env::temp_dir().join(format!("limen-7z-test-{}", std::process::id()));
    let stem = base.join("Limen-9.9.9-windows-x86_64");
    std::fs::create_dir_all(&stem).unwrap();
    std::fs::write(stem.join("Limen.exe"), b"MZ fake binary").unwrap();
    std::fs::write(stem.join("LICENSE"), b"gpl").unwrap();
    let archive = base.join("Limen-9.9.9-windows-x86_64.7z");
    // bsdtar writes 7z via libarchive; skip rather than fail where it can't.
    let built = run_ok(
        Command::new("tar")
            .arg("-a")
            .arg("-cf")
            .arg(&archive)
            .arg("--format")
            .arg("7zip")
            .arg("-C")
            .arg(&base)
            .arg("Limen-9.9.9-windows-x86_64"),
    );
    if !built {
        let _ = std::fs::remove_dir_all(&base);
        return;
    }

    let fake_exe = base.join("Limen.exe");
    let exe_name = std::ffi::OsStr::new("Limen.exe");
    let found =
        extract_binary(&archive, &fake_exe, exe_name, "limen-9.9.9-windows-x86_64.7z").unwrap();
    assert_eq!(found.file_name().unwrap(), "Limen.exe");
    assert_eq!(std::fs::read(&found).unwrap(), b"MZ fake binary");

    let _ = std::fs::remove_dir_all(&base);
}

/// The team's signature installs; a wrong one never does; none, or a
/// stranger's, only when the user said so.
#[test]
fn what_a_signature_verdict_lets_through() {
    use limen_sign::{Signer, Verdict};
    let valid = Verdict::Valid(Signer { name: "team".into(), fingerprint: "AB".into(), signed_at: None, retired: false });
    let stranger = Verdict::UnknownSigner { key: "CAFE".into() };
    for accept in [false, true] {
        assert_eq!(admit(&valid, accept), Ok(()));
        assert!(matches!(admit(&Verdict::Bad("changed".into()), accept), Err(UpdateError::Refused(_))), "never, asked or not");
    }
    assert_eq!(admit(&Verdict::Unsigned, false), Err(UpdateError::Unsigned { unknown_key: None }));
    assert_eq!(admit(&stranger, false), Err(UpdateError::Unsigned { unknown_key: Some("CAFE".into()) }));
    assert_eq!(admit(&Verdict::Unsigned, true), Ok(()));
    assert_eq!(admit(&stranger, true), Ok(()));
}

/// A local build's signature is found beside it.
#[test]
fn a_local_builds_signature_is_the_file_beside_it() {
    let (os, arch) = platform_needle();
    let dir = std::env::temp_dir().join(format!("limen-updsig-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let build = dir.join(format!("Limen-9.9.9-{os}-{arch}.tar.gz"));
    std::fs::write(&build, b"x").unwrap();
    assert_eq!(check_update_local(&dir, "0.1.0").unwrap().signature_url, None);
    std::fs::write(format!("{}.sig", build.display()), b"s").unwrap();
    let info = check_update_local(&dir, "0.1.0").unwrap();
    assert_eq!(info.signature_url.as_deref(), Some(format!("{}.sig", build.display()).as_str()));
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn limens_own_update_asks_the_website_and_nobody_else() {
    use support::{site, Reply};
    let (_held, web) = site();
    let (os, arch) = platform_needle();
    let latest = "/site/api/v1/limen/releases/latest";
    let release = |version: &str| {
        format!(
            r#"{{"version":"{version}","notes":"What is new.","published_at":"2026-12-20T10:18:29Z","assets":[
                {{"filename":"Limen-{version}-{os}-{arch}.tar.gz","os":"{os}","arch":"{arch}","kind":"archive",
                  "url":"https://elsewhere.example/x","size":5,"sha256":"00","signature":"aGVsbG8="}},
                {{"filename":"Limen-{version}-other-arch.tar.gz","os":"other","arch":"arch","kind":"archive",
                  "size":5,"sha256":"11","signature":null}}]}}"#
        )
    };

    // A newer release on the website: the update, with this machine's build.
    web.put(latest, 200, release("9.1.0"));
    let info = check_update("9.0.0").expect("an update");
    assert_eq!((info.current.as_str(), info.latest.as_str(), info.notes.as_str()), ("9.0.0", "9.1.0", "What is new."));
    let build = info.website.as_ref().expect("to be downloaded from the website");
    assert_eq!(build.filename, format!("Limen-9.1.0-{os}-{arch}.tar.gz"));
    assert_eq!(build.file_signature().as_deref(), Some(&b"hello"[..]));
    assert_eq!(info.asset_url.as_deref(), Some(build.filename.as_str()));

    // The same version, or an older one: not an update, whoever offers it.
    assert!(check_update("9.1.0").is_none());
    assert!(check_update("9.2.0").is_none(), "a website offering an older build");

    // No release there, or too many requests: nothing.
    web.say(latest, vec![Reply::new(404, r#"{"error":"release_not_found"}"#)]);
    assert!(check_update("9.0.0").is_none());
    web.say(latest, vec![Reply::new(429, "{}").header("Retry-After", "1")]);
    let started = std::time::Instant::now();
    assert!(check_update("9.0.0").is_none());
    assert!(started.elapsed() < std::time::Duration::from_secs(1), "the background check does not wait");

    // The website down, in each way it can be: no update this time, said to
    // nobody, and nobody else asked.
    for down in [
        Reply::new(503, r#"{"error":"registry_unavailable"}"#),
        Reply::new(500, ""),
        Reply::new(404, r#"{"error":"not_found"}"#),
        Reply::new(200, "<html>a captive portal</html>"),
    ] {
        web.say(latest, vec![down]);
        assert!(check_update("9.0.0").is_none());
    }
    limen_registry::set_website(Some("http://127.0.0.1:9/api/v1".into()));
    assert!(check_update("9.0.0").is_none());
    let elsewhere: Vec<String> = web
        .asked("")
        .into_iter()
        .filter(|path| !path.starts_with("/site/api/v1"))
        .collect();
    assert_eq!(elsewhere, Vec::<String>::new());
}
/// The other half of the update: the build, from the website and nowhere
/// else, checked before anything of it is unpacked — and the running
/// executable left alone until it is.
#[test]
fn the_build_comes_from_the_website_and_is_checked_before_it_is_used() {
    use support::{Reply, base64, sha256, site, tmp};
    let (_held, web) = site();
    let (os, arch) = platform_needle();
    let work = tmp("self-update");
    let exe = work.join("Limen");
    std::fs::write(&exe, "the running build").unwrap();
    let staged = work.join("Limen.update-download");
    let untouched = || {
        assert_eq!(std::fs::read_to_string(&exe).unwrap(), "the running build");
        assert!(!staged.exists(), "no download is left behind");
    };

    // A release with an archive for this machine, as the scripts pack it.
    let packed = tmp("self-update-build");
    std::fs::write(packed.join("Limen"), "the new build").unwrap();
    let archive = support::archive("Limen-9.1.0", &packed);
    let name = format!("Limen-9.1.0-{os}-{arch}.tar.gz");
    let at = format!("/site/api/v1/limen/releases/9.1.0/assets/{name}");
    let publish = |file: &str, bytes: &[u8], said_sha256: &str, signature: Option<&[u8]>| {
        let signature = signature
            .map(|s| format!(r#""{}""#, base64(s)))
            .unwrap_or("null".into());
        // The address the document gives for the file is not where it is
        // asked for: nothing listens there, and nothing is to ask.
        web.put(
            "/site/api/v1/limen/releases/latest",
            200,
            format!(
                r#"{{"version":"9.1.0","notes":"","assets":[{{"filename":"{file}","os":"{os}","arch":"{arch}",
                    "url":"http://127.0.0.1:9/elsewhere/{file}","size":{},"sha256":"{said_sha256}",
                    "signature":{signature}}}]}}"#,
                bytes.len()
            ),
        );
        web.put(
            &format!("/site/api/v1/limen/releases/9.1.0/assets/{file}"),
            200,
            bytes.to_vec(),
        );
        check_update("9.0.0").expect("an update")
    };

    // Not signed: held back to be asked about, and installed only on a yes.
    let info = publish(&name, &archive, &sha256(&archive), None);
    assert_eq!(
        fetch_update(&info, false, &exe),
        Err(UpdateError::Unsigned { unknown_key: None })
    );
    untouched();
    let new = fetch_update(&info, true, &exe).expect("the user said to install it");
    assert_eq!(std::fs::read_to_string(&new).unwrap(), "the new build");
    assert_ne!(new, exe, "the swap is the caller's, after this");
    untouched();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::metadata(&new).unwrap().permissions().mode();
        assert_eq!(mode & 0o111, 0o111, "it can be run");
    }

    // Not the file the website said it was: not kept, whatever the user said.
    let info = publish(&name, &archive, &sha256(b"another file"), None);
    let Err(UpdateError::Failed(why)) = fetch_update(&info, true, &exe) else {
        panic!("a download with the wrong checksum was used")
    };
    assert!(
        why.contains("not the file it was said to be") && why.contains("was not downloaded"),
        "{why}"
    );
    untouched();

    // A signature that is none: refused, whatever the user said.
    let info = publish(&name, &archive, &sha256(&archive), Some(b"hello"));
    assert!(matches!(
        fetch_update(&info, true, &exe),
        Err(UpdateError::Refused(_))
    ));
    untouched();

    // Signed, by a key that is not the team's — the website's word that it
    // is a release changes nothing: asked about, with the key named.
    let fixtures =
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../limen-registry/tests/fixtures");
    let build = std::fs::read(fixtures.join("native-lib.bin")).unwrap();
    let signature = std::fs::read(fixtures.join("native-lib.bin.sig")).unwrap();
    let raw = format!("Limen-9.1.0-{os}-{arch}");
    let info = publish(&raw, &build, &sha256(&build), Some(&signature));
    let Err(UpdateError::Unsigned {
        unknown_key: Some(key),
    }) = fetch_update(&info, false, &exe)
    else {
        panic!("a build signed by a stranger was taken for the team's")
    };
    assert!(!key.is_empty());
    untouched();

    // The website gone between the check and the download: no update, and
    // it is said to try again.
    let info = publish(&name, &archive, &sha256(&archive), None);
    web.say(
        &at,
        vec![Reply::new(503, r#"{"error":"registry_unavailable"}"#)],
    );
    let Err(UpdateError::Failed(why)) = fetch_update(&info, true, &exe) else {
        panic!("an update from a website that is down")
    };
    assert!(why.contains("try again later"), "{why}");
    untouched();

    let elsewhere: Vec<String> = web
        .asked("")
        .into_iter()
        .filter(|path| !path.starts_with("/site/api/v1"))
        .collect();
    assert_eq!(elsewhere, Vec::<String>::new());
    let _ = std::fs::remove_dir_all(&work);
}
