//! `LIMEN_TOKEN`: a personal API key of the platform, for a machine with
//! no window and no keychain. `limen-cli` asks the website with it in
//! place of the sign-in — and it goes nowhere else: not to another
//! address, not along a redirect, not to a file, not to a command line,
//! and not to anything Limen starts.
//!
//! The key here is made up. The keychain is a file that stands in for it
//! (debug builds only); the website is a server on this machine.

use std::path::{Path, PathBuf};
use std::process::{Command, Output};

#[path = "../../limen-registry/tests/support/mod.rs"]
mod support;

/// A key as the platform makes them: `apt_` and 48 hex digits. Made up.
const KEY: &str = "apt_0123456789abcdef0123456789abcdef0123456789abcdef";

const MINE: &str = r#"{"workspaces":[
    {"id":"id-dev","name":"Development","slug":"dev","role":"admin"}]}"#;

fn temp(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("limen-cli-key-{}-{tag}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

struct Stand {
    home: PathBuf,
    site: String,
    /// What the keychain's stand-in holds: a sign-in that would be used,
    /// and whose platform would be asked, if the keychain were opened.
    keychain: PathBuf,
}

impl Stand {
    fn new(web: &support::Fake, tag: &str) -> Stand {
        let home = temp(tag);
        let keychain = home.join("keychain.json");
        std::fs::write(&keychain, r#"{"http://127.0.0.1:9":"rt-of-the-window"}"#).unwrap();
        Stand {
            home,
            site: format!("{}/{tag}/api/v1", web.base),
            keychain,
        }
    }

    fn command(&self, args: &[&str]) -> Command {
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_limen-cli"));
        cmd.args(args)
            .env("LIMEN_HOME", &self.home)
            .env("LIMEN_KEYCHAIN_FILE", &self.keychain)
            .env("LIMEN_PLATFORM_URL", "http://127.0.0.1:9")
            .env("LIMEN_PLATFORM_CLIENT_ID", "limen-test")
            .env("LIMEN_WEBSITE_URL", &self.site)
            .env_remove("LIMEN_TOKEN")
            .stdin(std::process::Stdio::null())
            .current_dir(&self.home);
        cmd
    }

    /// `limen-cli`, given `key` in `LIMEN_TOKEN`.
    fn with(&self, key: &str, args: &[&str]) -> (Output, String) {
        said(self.command(args).env("LIMEN_TOKEN", key).output().unwrap())
    }

    /// `limen-cli`, with no key given.
    fn without(&self, args: &[&str]) -> (Output, String) {
        said(self.command(args).output().unwrap())
    }
}

fn said(out: Output) -> (Output, String) {
    let all = [out.stdout.as_slice(), out.stderr.as_slice()].concat();
    (out, String::from_utf8_lossy(&all).into_owned())
}

/// Every file under `dir` that holds `needle`.
fn holding(dir: &Path, needle: &str) -> Vec<PathBuf> {
    let mut found = Vec::new();
    let Ok(entries) = std::fs::read_dir(dir) else {
        return found;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            found.extend(holding(&path, needle));
        } else if std::fs::read(&path).is_ok_and(|bytes| {
            bytes
                .windows(needle.len())
                .any(|part| part == needle.as_bytes())
        }) {
            found.push(path);
        }
    }
    found
}

/// The first line of each request under `under` that carried `KEY`.
fn carried_the_key(web: &support::Fake, under: &str) -> Vec<String> {
    web.requests(under)
        .into_iter()
        .filter(|head| head.contains(KEY))
        .map(|head| head.lines().next().unwrap_or_default().to_string())
        .collect()
}

/// With the key set, it is what the website is asked with: the sign-in in
/// the keychain is not used and the keychain is not opened, and `workspace`
/// says which of the two it is. No client id is needed for it.
#[test]
fn the_key_is_used_in_place_of_the_sign_in_and_the_keychain_is_not_opened() {
    let web = support::server();
    let stand = Stand::new(web, "key-used");
    web.put("/key-used/api/v1/workspaces", 200, MINE);
    web.members_only("/key-used/api/v1/workspaces", KEY);
    let kept = std::fs::read(&stand.keychain).unwrap();

    let (out, said) = stand.with(KEY, &["workspace"]);
    assert!(out.status.success(), "{said}");
    assert!(
        said.contains("asking with the API key in LIMEN_TOKEN")
            && said.contains("the keychain is not opened"),
        "{said}"
    );
    assert!(
        said.contains("dev") && said.contains("Development"),
        "{said}"
    );
    assert!(!said.contains(KEY), "the key is not printed: {said}");
    assert_eq!(
        carried_the_key(web, "/key-used/"),
        ["GET /key-used/api/v1/workspaces HTTP/1.1"]
    );
    // The keychain's sign-in would have been renewed at a platform that
    // is not there, and the file rewritten: neither happened.
    assert_eq!(std::fs::read(&stand.keychain).unwrap(), kept);
    assert!(!stand.keychain.with_extension("part").exists());
    // With no keychain on the machine at all, and no client id.
    let (out, said) = said_of(
        stand
            .command(&["workspace"])
            .env("LIMEN_TOKEN", KEY)
            .env("LIMEN_KEYCHAIN_FILE", "unavailable")
            .env_remove("LIMEN_PLATFORM_CLIENT_ID"),
    );
    assert!(
        out.status.success() && said.contains("Development"),
        "{said}"
    );

    // Without the key it is the window's sign-in — said as that — which
    // here cannot be renewed: the keychain was what was looked into.
    let (out, said) = stand.without(&["workspace"]);
    assert!(!out.status.success(), "{said}");
    assert!(
        said.contains("asking with the sign-in made in Limen's window")
            && !said.contains("LIMEN_TOKEN"),
        "{said}"
    );

    // Nothing of the key is on the disk.
    assert_eq!(holding(&stand.home, KEY), Vec::<PathBuf>::new());
    assert_eq!(holding(&stand.home, &KEY[4..20]), Vec::<PathBuf>::new());
}

fn said_of(cmd: &mut Command) -> (Output, String) {
    said(cmd.output().unwrap())
}

/// The key goes to the website's `/workspaces…` and nowhere else: the
/// catalogue, a public module, the revocation list anybody is shown and a
/// download carry none. Nor is it on curl's command line or in curl's
/// environment, or in a file of the home.
#[test]
fn the_key_goes_to_the_workspaces_only_and_to_no_command_line() {
    use limen_sign::testing::Signer;
    use support::{Org, copy, entry, module, signed_as, tmp};
    let web = support::server();
    let mut stand = Stand::new(web, "key-site");
    stand.site = web.site_api();
    web.put("/site/api/v1/workspaces", 200, MINE);
    web.members_only("/site/api/v1/workspaces", KEY);
    web.revoked(&[]);
    web.revoked_in("id-dev", &[]);
    let org1 = Org::new("org1", "Org One");
    let key = Signer::new("org1");
    web.keys_of(&org1, &[(&key, "active")]);
    let dir = tmp("cli-key-tree");
    copy(&module("key-probe", "0.3.0"), &dir);
    let signature = signed_as(&key, "org1", &dir);
    web.publish_in(
        "id-dev",
        &org1,
        "key-probe",
        "0.3.0",
        &dir,
        Some(&signature),
        "private",
    );
    web.listed_in(
        "id-dev",
        &[entry(&org1.owner(), "key-probe", "0.3.0", "private")],
    );
    web.catalogue(&[]);

    // A curl that writes down how it was started, and then is curl.
    let log = stand.home.join("curl.log");
    let path = match curl_that_tells(&stand.home, &log) {
        Some(path) => path,
        None => {
            eprintln!("skipped: no curl to stand in front of");
            return;
        }
    };
    let run = |args: &[&str]| {
        said_of(
            stand
                .command(args)
                .env("LIMEN_TOKEN", KEY)
                .env("PATH", &path)
                .env("CURL_LOG", &log),
        )
    };

    let (out, said) = run(&["workspace", "use", "dev"]);
    assert!(out.status.success(), "{said}");
    let (out, said) = run(&["add", "org1/key-probe", "--trust-key", key.fingerprint]);
    assert!(out.status.success(), "{said}");
    assert!(said.contains("org1/key-probe v0.3.0"), "{said}");
    let (out, said) = run(&["update"]);
    assert!(out.status.success(), "{said}");
    let (out, said) = run(&["list"]);
    assert!(out.status.success() && !said.contains(KEY), "{said}");

    // Where it went: the workspaces, and the private module's files there.
    let carried = carried_the_key(web, "/site/");
    assert!(
        carried
            .iter()
            .any(|l| l.contains("/workspaces/id-dev/modules/org1/key-probe/versions/0.3.0/source ")),
        "{carried:?}"
    );
    assert!(
        carried
            .iter()
            .all(|l| l.starts_with("GET /site/api/v1/workspaces")),
        "{carried:?}"
    );
    // And what was asked without it — the rest of the website.
    let plainly: Vec<String> = web
        .requests("/site/")
        .into_iter()
        .filter(|head| !head.contains("Authorization:"))
        .map(|head| head.lines().next().unwrap_or_default().to_string())
        .collect();
    for part in ["/site/api/v1/revocations ", "/keys "] {
        assert!(
            plainly.iter().any(|l| l.contains(part)),
            "{part}: {plainly:?}"
        );
    }

    // Not an argument of curl, and not in its environment: curl was run,
    // and nothing it was started with holds the key or the variable.
    let started = std::fs::read_to_string(&log).unwrap();
    assert!(
        started.contains("--config"),
        "curl was not run through: {started}"
    );
    assert!(!started.contains(KEY) && !started.contains(&KEY[4..20]));
    assert!(!started.contains("LIMEN_TOKEN"));
    // Not on the disk: the settings, the lockfile, the caches, the log.
    assert_eq!(holding(&stand.home, KEY), Vec::<PathBuf>::new());
    web.open_to_anybody();
}

/// A directory to put first on `PATH`, with a `curl` in it that appends
/// its arguments and its environment to `log` and then runs the real one.
#[cfg(unix)]
fn curl_that_tells(home: &Path, log: &Path) -> Option<std::ffi::OsString> {
    use std::os::unix::fs::PermissionsExt;
    let real = std::env::split_paths(&std::env::var_os("PATH")?)
        .map(|dir| dir.join("curl"))
        .find(|at| at.is_file())?;
    let bin = home.join("bin-in-front");
    std::fs::create_dir_all(&bin).ok()?;
    let script = bin.join("curl");
    std::fs::write(
        &script,
        format!(
            "#!/bin/sh\n{{ printf '%s\\n' \"$@\"; env; }} >> \"$CURL_LOG\"\nexec '{}' \"$@\"\n",
            real.display()
        ),
    )
    .ok()?;
    std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).ok()?;
    let _ = std::fs::write(log, "");
    let mut dirs = vec![bin];
    dirs.extend(std::env::split_paths(&std::env::var_os("PATH")?));
    std::env::join_paths(dirs).ok()
}

#[cfg(not(unix))]
fn curl_that_tells(_home: &Path, _log: &Path) -> Option<std::ffi::OsString> {
    None
}

/// A redirect is not followed with the key: not to another address of the
/// website, and not to another host. It is an error, and the place the
/// answer pointed at is never asked.
#[test]
fn the_key_is_never_sent_along_a_redirect() {
    let web = support::server();
    let stand = Stand::new(web, "key-redirect");
    web.put("/key-elsewhere/api/v1/workspaces", 200, MINE);
    for to in [
        format!("{}/key-elsewhere/api/v1/workspaces", web.base),
        "/key-elsewhere/api/v1/workspaces".to_string(),
        "http://localhost:9/key-elsewhere/api/v1/workspaces".to_string(),
    ] {
        for status in [301, 302, 307, 308] {
            web.say(
                "/key-redirect/api/v1/workspaces",
                vec![support::Reply::new(status, "").header("Location", &to)],
            );
            let (out, said) = stand.with(KEY, &["workspace"]);
            assert!(!out.status.success(), "{status} {to}: {said}");
            assert!(said.contains("never sent on"), "{status} {to}: {said}");
            assert!(!said.contains(KEY), "{said}");
        }
    }
    assert!(
        web.asked("/key-elsewhere/").is_empty(),
        "the redirect was followed"
    );
    // The other tests of this file ask the same server, under their own
    // names: of this one's, the key went to the first address only.
    let carried = carried_the_key(web, "/key-");
    assert!(carried.iter().any(|l| l.contains("/key-redirect/")));
    assert!(
        carried.iter().all(|l| !l.contains("/key-elsewhere/")),
        "{carried:?}"
    );
}

/// A `401` to the key says the key was refused — not "sign in" — and the
/// key is not renewed: the website is asked once, the platform never.
#[test]
fn a_refused_key_is_said_to_be_refused_and_is_not_renewed() {
    let web = support::server();
    let stand = Stand::new(web, "key-refused");
    web.put(
        "/key-refused/api/v1/workspaces",
        401,
        r#"{"error":"unauthorized","error_description":"sign in"}"#,
    );
    let kept = std::fs::read(&stand.keychain).unwrap();
    let (out, said) = stand.with(KEY, &["workspace"]);
    assert!(!out.status.success(), "{said}");
    assert!(
        said.contains("the website refused the API key in LIMEN_TOKEN"),
        "{said}"
    );
    let lower = said.to_lowercase();
    assert!(
        !lower.contains("sign in again") && !lower.contains("signed out"),
        "{said}"
    );
    assert!(!said.contains(KEY), "{said}");
    assert_eq!(
        web.asked("/key-refused/").len(),
        1,
        "asked once: a key is not renewed"
    );
    assert_eq!(std::fs::read(&stand.keychain).unwrap(), kept);
    assert_eq!(holding(&stand.home, KEY), Vec::<PathBuf>::new());
}

/// Empty or malformed is an error — said without repeating what was given
/// — and never a silent fall back to the keychain: nothing is asked.
#[test]
fn an_empty_or_malformed_key_is_an_error_and_the_keychain_is_not_fallen_back_to() {
    let web = support::server();
    let stand = Stand::new(web, "key-bad");
    web.put("/key-bad/api/v1/workspaces", 200, MINE);
    let (out, said) = stand.with("", &["workspace"]);
    assert!(!out.status.success(), "{said}");
    assert!(said.contains("LIMEN_TOKEN is set and is empty"), "{said}");
    let spaced = format!("{KEY} ");
    let bearer = format!("Bearer {KEY}");
    let lined = format!("{KEY}\n");
    for bad in [
        "apt_short",
        "not-a-key-at-all-0123456789abcdef0123456789abcdef",
        "apt_0123456789abcdef0123456789abcdef0123456789abcd!!",
        spaced.as_str(),
        bearer.as_str(),
        lined.as_str(),
        "APT_0123456789abcdef0123456789abcdef0123456789abcdef",
    ] {
        for args in [["workspace"].as_slice(), &["list"], &["update"]] {
            let (out, said) = stand.with(bad, args);
            assert!(!out.status.success(), "{bad:?} {args:?}: {said}");
            assert!(
                said.contains("LIMEN_TOKEN is not an API key of the platform"),
                "{bad:?}: {said}"
            );
            assert!(
                !said.contains(bad.trim()) && !said.contains(&KEY[4..20]),
                "what was given is not repeated: {said}"
            );
        }
    }
    assert!(web.asked("/key-bad/").is_empty(), "nothing was asked");
    assert_eq!(holding(&stand.home, &KEY[4..20]), Vec::<PathBuf>::new());
}

/// A module Limen starts is not handed the key: the variable is not in
/// its environment at all.
#[test]
fn a_module_is_not_handed_the_key() {
    let web = support::server();
    let stand = Stand::new(web, "key-module");
    let python = ["python3", "python"].into_iter().find(|name| {
        Command::new(name)
            .arg("--version")
            .output()
            .is_ok_and(|out| out.status.success())
    });
    if python.is_none() {
        eprintln!("skipped: no python to start a module with");
        return;
    }
    let dir = stand.home.join("modules/local/envprobe");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(
        dir.join("limen.toml"),
        "[module]\nname = \"envprobe\"\nversion = \"1.0.0\"\nlanguage = \"python\"\n\
         entry = \"main.py\"\n\n[provides]\ncapabilities = [\"envprobe\"]\n",
    )
    .unwrap();
    // It writes down its whole environment the moment it is started.
    let seen = stand.home.join("seen-by-the-module.txt");
    std::fs::write(
        dir.join("main.py"),
        format!(
            "import os\nopen({:?}, 'w').write('started\\n' + '\\n'.join(f'{{k}}={{v}}' for k, v in \
             os.environ.items()))\n",
            seen.display().to_string()
        ),
    )
    .unwrap();
    let (_, said) = stand.with(KEY, &["--allow-untrusted", "run", "envprobe", "version"]);
    let env = std::fs::read_to_string(&seen)
        .unwrap_or_else(|_| panic!("the module was not started: {said}"));
    assert!(env.starts_with("started"), "{env}");
    assert!(env.contains("LIMEN_HOME="), "it has an environment: {env}");
    assert!(!env.contains("LIMEN_TOKEN"), "{env}");
    assert!(!env.contains(KEY) && !env.contains(&KEY[4..20]), "{env}");
    assert!(!said.contains(KEY), "{said}");
}
