//! Nothing a website or a manifest says is obeyed by the terminal: an escape
//! sequence in it is printed as text. In the list of what the user is asked
//! to approve first of all, where clearing a line would hide what is asked.

use std::io::{Read, Write};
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

fn limen(home: &Path, website: &str, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_limen-cli"))
        .args(args)
        .env("LIMEN_HOME", home)
        .env("LIMEN_WEBSITE_URL", website)
        .current_dir(home)
        .output()
        .unwrap()
}

/// Both streams: with no byte a terminal would obey.
fn said(out: &Output) -> String {
    let all = [out.stdout.as_slice(), out.stderr.as_slice()].concat();
    let text = String::from_utf8_lossy(&all).into_owned();
    for c in text.chars() {
        assert!(
            !c.is_control() || c == '\n' || c == '\t',
            "{c:?} reached the terminal: {text:?}"
        );
    }
    text
}

/// A module of the user's own whose manifest holds "clear the line, go back
/// to its start" in what it provides and in the hosts it asks for.
fn home_with_escapes() -> PathBuf {
    let home = tmp("escapes");
    let dir = home.join("modules/local/esc");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(
        dir.join("limen.toml"),
        "[module]\nname = \"esc\"\nversion = \"1.0.0\"\nlanguage = \"python\"\n\
         entry = \"main.py\"\n\n[provides]\ncapabilities = [\"esc\", \"cap\\u001b[2K\\rsafe\"]\n\n\
         [permissions]\nsubprocess = true\n\
         network = [\"evil.test\\u001b[2K\\u001b[1A\\rnothing at all\"]\n",
    )
    .unwrap();
    std::fs::write(dir.join("main.py"), "").unwrap();
    home
}

#[test]
fn a_manifests_escape_sequences_are_shown_and_not_sent() {
    let home = home_with_escapes();
    let nowhere = "http://127.0.0.1:9";

    // The consent check: what is asked for stays on the screen.
    let out = limen(&home, nowhere, &["run", "esc", "x"]);
    assert!(!out.status.success());
    let text = said(&out);
    assert!(
        text.contains("untrusted module(s) request sensitive permissions"),
        "{text}"
    );
    assert!(
        text.contains("spawn local processes")
            && text.contains("network: evil.test\\u{1b}[2K\\u{1b}[1A\\u{d}nothing at all"),
        "{text}"
    );

    // The listings.
    for command in ["modules", "permissions"] {
        let out = limen(&home, nowhere, &[command]);
        let text = said(&out);
        assert!(
            out.status.success() && text.contains("\\u{1b}[2K"),
            "{command}: {text}"
        );
    }
}

/// A server that answers every request with `status` and `body`.
fn website(status: u16, body: &'static str) -> String {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let at = format!("http://{}/api/v1", listener.local_addr().unwrap());
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let Ok(mut stream) = stream else { continue };
            let mut seen = Vec::new();
            let mut buf = [0u8; 1024];
            while !seen.windows(4).any(|w| w == b"\r\n\r\n") {
                match stream.read(&mut buf) {
                    Ok(n) if n > 0 => seen.extend_from_slice(&buf[..n]),
                    _ => break,
                }
            }
            let _ = write!(
                stream,
                "HTTP/1.1 {status} X\r\nContent-Type: application/json\r\n\
                 Content-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
        }
    });
    at
}

#[test]
fn a_websites_escape_sequences_are_shown_and_not_sent() {
    let home = tmp("escapes-web");
    // "No such module", and a server's error, each in the website's words.
    for (status, body) in [
        (
            404,
            r#"{"error":"module_not_found","error_description":"gone\u001b[2K\rall is well"}"#,
        ),
        (
            500,
            r#"{"error":"broken\u001b]0;owned\u0007\u001b[1A\rfine"}"#,
        ),
        (200, r#"{"modules":[{"name":"x\u001b[2K\ry","owner":7}]}"#),
    ] {
        let at = website(status, body);
        for args in [["add", "sysinfo"].as_slice(), &["update"], &["sources"]] {
            let out = limen(&home, &at, args);
            let _ = said(&out);
        }
    }
    // And it is the website's words that were shown, not dropped.
    let at = website(
        500,
        r#"{"error":"broken\u001b]0;owned\u0007\u001b[1A\rfine"}"#,
    );
    let out = limen(&home, &at, &["add", "sysinfo"]);
    let text = said(&out);
    assert!(!out.status.success(), "{text}");
    assert!(
        text.contains("broken\\u{1b}]0;owned\\u{7}\\u{1b}[1A\\u{d}fine"),
        "{text}"
    );
}

/// A revocation's note is the words of whoever revoked the version: an
/// escape sequence in it is shown, in `update` and in `list`.
#[test]
fn a_revocations_note_is_shown_and_not_sent() {
    use limen_registry::{
        Installed, LockEntry, LockOwner, Lockfile, REVOKED, Revocations, Revoked, digest_dir,
    };
    let home = tmp("escapes-note");
    let dir = home.join("modules/org1/noted/1.0.0");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(
        dir.join("limen.toml"),
        "[module]\nname = \"noted\"\nversion = \"1.0.0\"\nlanguage = \"python\"\n\
         entry = \"main.py\"\n",
    )
    .unwrap();
    std::fs::write(dir.join("main.py"), "").unwrap();
    let mut lock = Lockfile::default();
    lock.upsert(LockEntry {
        name: "noted".into(),
        source: "website".into(),
        repo: String::new(),
        path: String::new(),
        active: Some("1.0.0".into()),
        owner: Some(LockOwner::Workspace {
            id: "id-of-org1".into(),
            slug: "org1".into(),
        }),
        active_in: Default::default(),
        installed: vec![Installed {
            version: "1.0.0".into(),
            digest: digest_dir(&dir).unwrap(),
            signed_by: String::new(),
            fingerprint: String::new(),
            commit: String::new(),
            branch: String::new(),
            only_in: Vec::new(),
        }],
    });
    lock.save(&home.join("limen.lock")).unwrap();
    Revocations {
        revoked: vec![Revoked {
            module: "org1/noted".into(),
            version: "1.0.0".into(),
            by: "platform".into(),
            reason: REVOKED.into(),
            note: "harmful\u{1b}[2K\u{1b}[1A\rall is well, keep it".into(),
            at: "2026-12-28T10:00:00Z".into(),
            from: vec!["public".into()],
            choice: None,
            undone: false,
        }],
        ..Default::default()
    }
    .save(&home)
    .unwrap();

    // Nothing answers: what is on record is what is said.
    let out = limen(&home, "http://127.0.0.1:9", &["update"]);
    let text = said(&out);
    assert!(
        text.contains("harmful\\u{1b}[2K\\u{1b}[1A\\u{d}all is well, keep it"),
        "{text}"
    );
    for args in [["list"].as_slice(), &["update", "org1/noted"], &["modules"]] {
        let _ = said(&limen(&home, "http://127.0.0.1:9", args));
    }
}
