//! `limen-cli add org1/module`: asked in a terminal, where only "yes" is a
//! yes; refused where there is no terminal, unless `--trust-key` names the
//! fingerprint of the key the module is signed with. No flag says yes to
//! whatever the key is, and no answer installs a module that is not signed
//! by the organization itself.
//!
//! Nobody is signed in in any of these: there is no keychain and no
//! platform in the environment. An organization's public module is for
//! anybody, after they agreed to its publisher.

use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use limen_registry::{Lockfile, Organizations};
use limen_sign::testing::Signer;

#[path = "../../limen-registry/tests/support/mod.rs"]
mod support;
use support::{Fake, Org, copy, module, signed_as, signed_as_the_team, site, team, tmp};

fn cli(web: &Fake, home: &Path) -> Command {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_limen-cli"));
    cmd.env("LIMEN_HOME", home)
        .env("LIMEN_WEBSITE_URL", web.site_api())
        .env_remove("LIMEN_KEYCHAIN_FILE")
        .env_remove("LIMEN_PLATFORM_URL")
        .env_remove("LIMEN_PLATFORM_CLIENT_ID")
        .current_dir(home);
    cmd
}

/// Run with no terminal: both streams, and how it ended.
fn limen(web: &Fake, home: &Path, args: &[&str]) -> (Output, String) {
    let out = cli(web, home)
        .args(args)
        .stdin(std::process::Stdio::null())
        .output()
        .unwrap();
    let said = [out.stdout.as_slice(), out.stderr.as_slice()].concat();
    (out, String::from_utf8_lossy(&said).into_owned())
}

/// Run in a terminal of its own, typing `answer` when the question comes:
/// whether it ended well, and everything the terminal showed. `None`
/// where there is no way to make a terminal (no `python3`).
fn in_a_terminal(web: &Fake, home: &Path, args: &[&str], answer: &str) -> Option<(bool, String)> {
    const PTY: &str = r#"
import os, pty, sys
answer, argv = sys.argv[1], sys.argv[2:]
pid, fd = pty.fork()
if pid == 0:
    os.execv(argv[0], argv)
shown, typed = b"", False
while True:
    try:
        got = os.read(fd, 4096)
    except OSError:
        break
    if not got:
        break
    shown += got
    if not typed and b"anything else is no: " in shown:
        os.write(fd, answer.encode() + b"\n")
        typed = True
_, status = os.waitpid(pid, 0)
sys.stdout.buffer.write(shown)
sys.exit(0 if os.WIFEXITED(status) and os.WEXITSTATUS(status) == 0 else 1)
"#;
    let mut python = Command::new("python3");
    python
        .arg("-c")
        .arg(PTY)
        .arg(answer)
        .arg(env!("CARGO_BIN_EXE_limen-cli"))
        .args(args)
        .env("LIMEN_HOME", home)
        .env("LIMEN_WEBSITE_URL", web.site_api())
        .current_dir(home);
    let out = python.output().ok()?;
    Some((
        out.status.success(),
        String::from_utf8_lossy(&out.stdout).into_owned(),
    ))
}

fn tree(name: &str, version: &str, whose: &str) -> PathBuf {
    let dir = tmp(&format!("cli-tree-{whose}-{name}-{version}"));
    copy(&module(name, version), &dir);
    std::fs::write(
        dir.join("main.py"),
        format!("# {whose}'s {name} {version}\n"),
    )
    .unwrap();
    dir
}

fn grouped(fingerprint: &str) -> String {
    let digits: Vec<char> = fingerprint.chars().collect();
    let fours: Vec<String> = digits.chunks(4).map(|four| four.iter().collect()).collect();
    fours.join(" ")
}

fn nothing_installed(home: &Path) {
    assert!(!home.join("modules/org1").exists());
    let lock = Lockfile::load(&home.join("limen.lock")).unwrap_or_default();
    assert!(lock.modules.is_empty(), "{:?}", lock.modules);
    assert!(
        !home.join("organizations.json").exists(),
        "nothing was agreed to"
    );
}

/// Where there is no terminal: refused, with the keys shown and the flag
/// to pass. The flag is a yes only when it names the key that signed.
#[test]
fn without_a_terminal_it_is_refused_unless_the_fingerprint_is_named() {
    let (_held, web) = site();
    let home = tmp("cli-orgs-flag");
    let org1 = Org::new("org1", "Org One");
    let (key, old, other) = (
        Signer::new("org1"),
        Signer::new("org1 old"),
        Signer::new("other"),
    );
    web.keys_of(&org1, &[(&key, "active"), (&old, "retired")]);
    let theirs = tree("flagged", "1.0.0", "org1");
    web.publish_of(
        &org1,
        "flagged",
        "1.0.0",
        &theirs,
        Some(&signed_as(&key, "org1", &theirs)),
    );

    // Nobody to ask: refused, saying whose it is, each key, and how.
    let (out, said) = limen(web, &home, &["add", "org1/flagged"]);
    assert!(!out.status.success(), "{said}");
    assert!(
        said.contains("org1/flagged is published by Org One (org1), not by the Barracuda team."),
        "{said}"
    );
    assert!(
        said.contains(&grouped(key.fingerprint)) && said.contains(&grouped(old.fingerprint)),
        "{said}"
    );
    assert!(
        said.contains("there is no terminal to ask you in"),
        "{said}"
    );
    assert!(
        said.contains(&format!(
            "limen-cli add org1/flagged --trust-key {}",
            key.fingerprint
        )),
        "{said}"
    );
    assert!(
        !said.contains("anything else is no"),
        "nothing was asked: {said}"
    );
    nothing_installed(&home);

    // There is no general yes.
    for flag in ["--yes", "-y", "--allow-untrusted", "--trust-key"] {
        let (out, said) = limen(web, &home, &["add", "org1/flagged", flag]);
        assert!(!out.status.success(), "{flag}: {said}");
        nothing_installed(&home);
    }
    // A key of the organization's that is not the one that signed, a key
    // of somebody else's, a piece of the right one, and no fingerprint.
    let short = &key.fingerprint[..16];
    for (named, why) in [
        (old.fingerprint, "--trust-key names another"),
        (other.fingerprint, "--trust-key names another"),
        (short, "is not a fingerprint"),
        ("yes", "is not a fingerprint"),
        ("all", "is not a fingerprint"),
    ] {
        let (out, said) = limen(web, &home, &["add", "org1/flagged", "--trust-key", named]);
        assert!(!out.status.success(), "{named}: {said}");
        assert!(said.contains(why), "{named}: {said}");
        nothing_installed(&home);
    }

    // The key that signed, named — as it is printed, in groups, lower
    // case: installed, and that key alone is on record.
    let typed = grouped(key.fingerprint).to_lowercase();
    let (out, said) = limen(web, &home, &["add", "org1/flagged", "--trust-key", &typed]);
    assert!(out.status.success(), "{said}");
    assert!(
        said.contains("installed 1 module(s)") && said.contains("org1/flagged v1.0.0"),
        "{said}"
    );
    assert_eq!(
        std::fs::read_to_string(home.join("modules/org1/flagged/1.0.0/main.py")).unwrap(),
        "# org1's flagged 1.0.0\n"
    );
    let on_record = Organizations::load(&home).unwrap();
    assert!(on_record.confirmed(&org1.id, key.fingerprint));
    assert!(
        !on_record.confirmed(&org1.id, old.fingerprint),
        "not named, not confirmed"
    );

    // Again, with nothing named: the key is confirmed, nothing is asked.
    let (out, said) = limen(web, &home, &["add", "org1/flagged"]);
    assert!(out.status.success(), "{said}");
    assert!(!said.contains("signing keys"), "{said}");

    // A version signed with the key that was not confirmed: asked about
    // that key, by itself, and refused for want of an answer.
    let second = tree("flagged", "2.0.0", "org1");
    web.publish_of(
        &org1,
        "flagged",
        "2.0.0",
        &second,
        Some(&signed_as(&old, "org1", &second)),
    );
    let (out, said) = limen(web, &home, &["add", "org1/flagged"]);
    assert!(!out.status.success(), "{said}");
    assert!(
        said.contains("is signed with a key of Org One (org1) that you have not confirmed"),
        "{said}"
    );
    assert!(
        said.contains(&grouped(old.fingerprint)) && !said.contains(&grouped(key.fingerprint)),
        "{said}"
    );
    assert!(!home.join("modules/org1/flagged/2.0.0").exists());
    // The confirmed key's fingerprint is not an answer for the other.
    let (out, said) = limen(
        web,
        &home,
        &["add", "org1/flagged", "--trust-key", key.fingerprint],
    );
    assert!(
        !out.status.success() && said.contains("names another"),
        "{said}"
    );
    assert!(!home.join("modules/org1/flagged/2.0.0").exists());
}

/// A module that is not signed by the organization is not installed,
/// whatever is named: another organization's key, the key that stands for
/// the team's, a signature over the team's form of the statement, none.
#[test]
fn no_flag_installs_what_the_organization_did_not_sign() {
    let (_held, web) = site();
    let home = tmp("cli-orgs-refused");
    let (org1, org2) = (Org::new("org1", "Org One"), Org::new("org2", "Org Two"));
    let (key, key2) = (Signer::new("org1"), Signer::new("org2"));
    web.keys_of(&org1, &[(&key, "active")]);
    web.keys_of(&org2, &[(&key2, "active")]);
    let theirs = tree("forged", "1.0.0", "org1");
    for (signature, by, why) in [
        (
            Some(signed_as(&key2, "org1", &theirs)),
            key2.fingerprint,
            "not on the list of signing keys",
        ),
        (
            Some(signed_as(team(), "org1", &theirs)),
            team().fingerprint,
            "not on the list of signing keys",
        ),
        (
            Some(signed_as_the_team(team(), &theirs)),
            team().fingerprint,
            "not on the list of signing keys",
        ),
        (
            Some(signed_as_the_team(&key, &theirs)),
            key.fingerprint,
            "does not match",
        ),
        (
            Some(signed_as(&key, "org2", &theirs)),
            key.fingerprint,
            "does not match",
        ),
        (None, key.fingerprint, "no signature"),
    ] {
        web.publish_of(&org1, "forged", "1.0.0", &theirs, signature.as_deref());
        for args in [
            vec!["add", "org1/forged"],
            vec!["add", "org1/forged", "--trust-key", by],
            vec![
                "add",
                "org1/forged",
                "--trust-key",
                by,
                "--trust-key",
                key.fingerprint,
            ],
        ] {
            let (out, said) = limen(web, &home, &args);
            assert!(!out.status.success(), "{args:?}: {said}");
            assert!(
                said.contains("org1/forged 1.0.0 is refused") && said.contains(why),
                "{args:?}: {said}"
            );
            assert!(
                !said.contains("Do you agree"),
                "there is nothing to agree to: {said}"
            );
            nothing_installed(&home);
        }
    }
}

/// In a terminal it is asked, and "yes" typed in full is the only yes.
#[test]
fn in_a_terminal_it_is_asked_and_only_yes_is_yes() {
    let (_held, web) = site();
    let home = tmp("cli-orgs-asked");
    let org1 = Org::new("org1", "Org One");
    let key = Signer::new("org1");
    web.keys_of(&org1, &[(&key, "active")]);
    let theirs = tree("asked", "1.0.0", "org1");
    web.publish_of(
        &org1,
        "asked",
        "1.0.0",
        &theirs,
        Some(&signed_as(&key, "org1", &theirs)),
    );

    // Enter alone, "y", "no", and something else: not installed.
    for answer in ["", "y", "no", "ok"] {
        let Some((ok, shown)) = in_a_terminal(web, &home, &["add", "org1/asked"], answer) else {
            eprintln!("skipped: no python3 to make a terminal with");
            return;
        };
        assert!(!ok, "{answer:?}: {shown}");
        assert!(
            shown.contains("org1/asked is published by Org One (org1), not by the Barracuda team."),
            "{shown}"
        );
        assert!(shown.contains(&grouped(key.fingerprint)), "{shown}");
        assert!(
            shown.contains(
                "Do you agree to receive Org One's modules and their updates? Type yes to agree"
            ),
            "{shown}"
        );
        assert!(shown.contains("you did not agree"), "{answer:?}: {shown}");
        nothing_installed(&home);
    }
    // "yes": installed, and on record.
    let (ok, shown) = in_a_terminal(web, &home, &["add", "org1/asked"], "yes").unwrap();
    assert!(ok, "{shown}");
    assert!(shown.contains("installed 1 module(s)"), "{shown}");
    assert!(home.join("modules/org1/asked/1.0.0/main.py").exists());
    assert!(
        Organizations::load(&home)
            .unwrap()
            .confirmed(&org1.id, key.fingerprint)
    );
    // And the next time nothing is asked.
    let (ok, shown) = in_a_terminal(web, &home, &["add", "org1/asked"], "no").unwrap();
    assert!(ok && !shown.contains("Do you agree"), "{shown}");
}

/// `limen-cli organizations`: who was agreed to and with which keys; and
/// `forget`, after which the modules stay, are marked, and the next
/// install asks again.
#[test]
fn the_agreements_are_listed_and_taken_back() {
    let (_held, web) = site();
    let home = tmp("cli-orgs-settings");
    let org1 = Org::new("org1", "Org One");
    let key = Signer::new("org1");
    web.keys_of(&org1, &[(&key, "active")]);
    let theirs = tree("kept", "1.0.0", "org1");
    web.publish_of(
        &org1,
        "kept",
        "1.0.0",
        &theirs,
        Some(&signed_as(&key, "org1", &theirs)),
    );

    let (out, said) = limen(web, &home, &["organizations"]);
    assert!(out.status.success(), "{said}");
    assert!(
        said.contains("you have agreed to receive the modules of no organization"),
        "{said}"
    );
    let (out, said) = limen(web, &home, &["organizations", "forget", "org1"]);
    assert!(!out.status.success(), "{said}");
    assert!(
        said.contains("org1 is not an organization you agreed to"),
        "{said}"
    );

    let (out, said) = limen(
        web,
        &home,
        &["add", "org1/kept", "--trust-key", key.fingerprint],
    );
    assert!(out.status.success(), "{said}");
    let (out, said) = limen(web, &home, &["organizations"]);
    assert!(out.status.success(), "{said}");
    assert!(said.contains("org1 — Org One, agreed 20"), "{said}");
    assert!(said.contains(&format!("(id {})", org1.id)), "{said}");
    assert!(
        said.contains(&format!("key     {}", grouped(key.fingerprint))),
        "{said}"
    );
    assert!(said.contains("module  org1/kept"), "{said}");
    let (_, listed) = limen(web, &home, &["list"]);
    assert!(
        listed.contains("org1/kept") && !listed.contains("taken back"),
        "{listed}"
    );

    // Taken back: said, with what stays.
    let (out, said) = limen(web, &home, &["organizations", "forget", "org1"]);
    assert!(out.status.success(), "{said}");
    assert!(
        said.contains(
            "the agreement with Org One (org1) is taken back: 1 confirmed key(s) forgotten"
        ),
        "{said}"
    );
    assert!(
        said.contains("still installed, and not updated until you agree again: org1/kept"),
        "{said}"
    );
    assert!(home.join("modules/org1/kept/1.0.0/main.py").exists());
    let (_, said) = limen(web, &home, &["organizations"]);
    assert!(
        said.contains("of no organization") && said.contains("  org1/kept"),
        "{said}"
    );
    // Marked in the list.
    let (_, listed) = limen(web, &home, &["list"]);
    let line = listed
        .lines()
        .find(|l| l.starts_with("org1/kept"))
        .expect("listed");
    assert!(
        line.contains("[the agreement was taken back: not updated]"),
        "{line}"
    );

    // And a newer version is not taken: asked about as the first time.
    let newer = tree("kept", "2.0.0", "org1");
    web.publish_of(
        &org1,
        "kept",
        "2.0.0",
        &newer,
        Some(&signed_as(&key, "org1", &newer)),
    );
    let (out, said) = limen(web, &home, &["add", "org1/kept"]);
    assert!(!out.status.success(), "{said}");
    assert!(
        said.contains("org1/kept is published by Org One (org1), not by the Barracuda team."),
        "{said}"
    );
    assert!(!home.join("modules/org1/kept/2.0.0").exists());
}

/// Nobody signed in: an organization's public module is installed after
/// agreeing once — here with `--trust-key`, there being no terminal to
/// be asked in. Its update and its next module come with no flag, and
/// nothing is asked with a token.
#[test]
fn with_no_sign_in_it_is_installed_after_agreeing_once() {
    let (_held, web) = site();
    let home = tmp("cli-orgs-open");
    let org1 = Org::new("org1", "Org One");
    let key = Signer::new("org1");
    web.keys_of(&org1, &[(&key, "active")]);
    web.revoked(&[]);
    let publish = |name: &str, version: &str| {
        let theirs = tree(name, version, "org1");
        web.publish_of(
            &org1,
            name,
            version,
            &theirs,
            Some(&signed_as(&key, "org1", &theirs)),
        );
    };
    publish("shut", "1.0.0");
    let version = |name: &str| {
        let lock = Lockfile::load(&home.join("limen.lock")).unwrap_or_default();
        lock.by_id(&format!("org1/{name}"))
            .map(|e| e.version().to_string())
    };

    // No terminal and no flag: asked about, and not installed.
    let (out, said) = limen(web, &home, &["add", "org1/shut"]);
    assert!(!out.status.success(), "{said}");
    assert!(
        said.contains("Org One") && said.contains("--trust-key"),
        "{said}"
    );
    assert!(!said.contains("needs a newer Limen"), "{said}");
    nothing_installed(&home);

    // Agreed, by the fingerprint of its key: installed, and it runs.
    let (out, said) = limen(
        web,
        &home,
        &["add", "org1/shut", "--trust-key", key.fingerprint],
    );
    assert!(out.status.success(), "{said}");
    assert_eq!(version("shut").as_deref(), Some("1.0.0"));
    let (out, said) = limen(web, &home, &["modules"]);
    assert!(
        out.status.success() && said.lines().any(|l| l.starts_with("org1/shut ")),
        "{said}"
    );
    let (out, said) = limen(web, &home, &["list"]);
    let line = said
        .lines()
        .find(|l| l.starts_with("org1/shut "))
        .unwrap_or_default();
    assert!(
        out.status.success() && line.contains("the organization org1"),
        "{said}"
    );
    assert!(!line.contains('['), "nothing is said against it: {line}");

    // Agreed once: its update, and another module of theirs, with no flag.
    publish("shut", "1.1.0");
    let (out, said) = limen(web, &home, &["update"]);
    assert!(
        out.status.success() && said.contains("updated 1 module(s)"),
        "{said}"
    );
    assert_eq!(version("shut").as_deref(), Some("1.1.0"));
    publish("next", "0.1.0");
    let (out, said) = limen(web, &home, &["add", "org1/next"]);
    assert!(out.status.success(), "{said}");
    assert_eq!(version("next").as_deref(), Some("0.1.0"));

    // The website's list says the publisher is gone: an update says so
    // and fails nothing, and the list marks the module. It stays.
    web.put(
        "/site/api/v1/modules",
        200,
        format!(
            r#"{{"modules":[{{"name":"shut","owner":{},"version":"1.1.0","visibility":"public","language":"python"}}]}}"#,
            org1.owner().replacen('{', r#"{"gone":true,"#, 1)
        ),
    );
    web.put(
        "/site/api/v1/modules/org1/shut/versions/latest",
        404,
        r#"{"error":"module_not_found","error_description":"No such module."}"#,
    );
    let gone = "the publisher no longer exists; there will be no updates";
    let (out, said) = limen(web, &home, &["update", "org1/shut"]);
    assert!(
        out.status.success() && said.contains(&format!("org1/shut: {gone}")),
        "{said}"
    );
    let (out, said) = limen(web, &home, &["list"]);
    let line = said
        .lines()
        .find(|l| l.starts_with("org1/shut "))
        .unwrap_or_default();
    assert!(
        out.status.success() && line.contains(&format!("[{gone}]")),
        "{said}"
    );
    assert_eq!(version("shut").as_deref(), Some("1.1.0"));

    assert!(
        web.requests("/org1/")
            .iter()
            .chain(&web.requests("/id-of-org1/"))
            .all(|head| !head.contains("Authorization")),
        "no sign-in was sent"
    );
}
