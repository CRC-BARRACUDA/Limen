//! `limen-cli` uses the sign-in made in Limen's window: the refresh token in
//! the keychain, which the two programs share. The keychain here is a file
//! that stands in for it (debug builds only), in a temporary home: never the
//! user's own. The platform and the website are servers on this machine.

use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::time::Duration;

use limen_core::account::{Platform, kept, renew};

#[path = "../../limen-core/tests/support/platform.rs"]
mod platform;
#[path = "../../limen-registry/tests/support/mod.rs"]
mod support;
use platform::rotating_platform;

const CLIENT: &str = "limen-test";

fn temp(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("limen-cli-signin-{}-{tag}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn keychain(dir: &Path, api: &str, token: &str) -> PathBuf {
    let file = dir.join("keychain.json");
    std::fs::write(&file, serde_json::json!({ api: token }).to_string()).unwrap();
    file
}

fn now_ms() -> u128 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_millis()
}

/// `limen-cli` in `home`, with `keychain` for a keychain, the platform at
/// `api` and the website at `site`.
fn limen(home: &Path, keychain: &Path, api: &str, site: &str, args: &[&str]) -> Command {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_limen-cli"));
    cmd.args(args)
        .env("LIMEN_HOME", home)
        .env("LIMEN_KEYCHAIN_FILE", keychain)
        .env("LIMEN_PLATFORM_URL", api)
        .env("LIMEN_PLATFORM_CLIENT_ID", CLIENT)
        .env("LIMEN_WEBSITE_URL", site)
        .current_dir(home)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    cmd
}

fn said(out: &Output) -> String {
    let all = [out.stdout.as_slice(), out.stderr.as_slice()].concat();
    String::from_utf8_lossy(&all).into_owned()
}

/// How many times each program refreshes, and how far apart the moments are.
const TIMES: u32 = 50;
const EVERY_MS: u128 = 250;

/// Not a test of its own: Limen's window, as another process. It has its
/// session in memory and renews it at each of the moments `limen-cli` is
/// started at. Without its variables it does nothing.
#[test]
fn the_window() {
    let Ok(api) = std::env::var("LIMEN_WINDOW_PLATFORM") else {
        return;
    };
    let start: u128 = std::env::var("LIMEN_WINDOW_START")
        .unwrap()
        .parse()
        .unwrap();
    let p = Platform {
        api_url: api,
        client_id: CLIENT.into(),
    };
    let mut mine = kept(&p).unwrap().expect("signed in before the test");
    for i in 0..TIMES {
        let at = start + u128::from(i) * EVERY_MS;
        std::thread::sleep(Duration::from_millis(at.saturating_sub(now_ms()) as u64));
        let (t, kept) =
            renew(&p, &mine).unwrap_or_else(|e| panic!("the window, time {i}: signed out: {e:#}"));
        assert!(kept, "the window, time {i}: the new token was kept");
        mine = t.refresh_token.expect("a successor");
    }
}

/// The window and `limen-cli` refresh at the same moment, fifty times, and
/// neither is signed out: every `limen-cli workspace` lists the workspace,
/// every refresh of the window is taken, and the platform — which rotates
/// the token on each — never sees one that was spent. What `limen-cli`
/// asks the website otherwise carries no token.
#[test]
fn the_window_and_limen_cli_refresh_together_50_times_and_neither_is_signed_out() {
    let web = support::server();
    let site = web.site_api();
    web.put(
        "/site/api/v1/workspaces",
        200,
        r#"{"workspaces":[{"id":"a4d2","name":"Org One","slug":"org1","role":"admin"}]}"#,
    );
    web.put("/site/api/v1/modules", 200, r#"{"modules":[]}"#);
    let (api, state) = rotating_platform("rt-0");
    let home = temp("together");
    let keychain = keychain(&home, &api, "rt-0");

    let start = now_ms() + 2000;
    let window = Command::new(std::env::current_exe().unwrap())
        .args([
            "the_window",
            "--exact",
            "--nocapture",
            "--test-threads",
            "1",
        ])
        .env("LIMEN_WINDOW_PLATFORM", &api)
        .env("LIMEN_WINDOW_START", start.to_string())
        .env("LIMEN_HOME", &home)
        .env("LIMEN_KEYCHAIN_FILE", &keychain)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let mut runs = Vec::new();
    for i in 0..TIMES {
        let at = start + u128::from(i) * EVERY_MS;
        std::thread::sleep(Duration::from_millis(at.saturating_sub(now_ms()) as u64));
        runs.push(
            limen(&home, &keychain, &api, &site, &["workspace"])
                .spawn()
                .unwrap(),
        );
    }
    for (i, run) in runs.into_iter().enumerate() {
        let out = run.wait_with_output().unwrap();
        let said = said(&out);
        assert!(out.status.success(), "limen-cli, time {i}: {said}");
        assert!(
            said.contains("org1") && said.contains("Org One"),
            "time {i}: {said}"
        );
    }
    let out = window.wait_with_output().unwrap();
    assert!(out.status.success(), "the window:\n{}", said(&out));

    let state = state.lock().unwrap();
    assert_eq!(
        state.refused,
        Vec::<String>::new(),
        "a spent token was never sent"
    );
    assert_eq!(state.given, u64::from(TIMES) * 2, "every refresh was made");
    // The website was asked fifty times, each time with a token of its own.
    let mut bearers: Vec<String> = web
        .requests("/site/api/v1/workspaces")
        .iter()
        .filter_map(|head| {
            head.lines()
                .find_map(|l| l.strip_prefix("Authorization: Bearer "))
                .map(|t| t.trim().to_string())
        })
        .collect();
    assert_eq!(bearers.len(), TIMES as usize);
    bearers.sort();
    bearers.dedup();
    assert_eq!(bearers.len(), TIMES as usize, "no token was used twice");
    drop(state);

    // Signed in as it is, a public question says nothing of the user.
    let out = limen(&home, &keychain, &api, &site, &["source"])
        .output()
        .unwrap();
    assert!(out.status.success(), "{}", said(&out));
    let public = web.requests("/site/api/v1/modules");
    assert!(!public.is_empty());
    for head in public {
        assert!(!head.to_lowercase().contains("authorization"), "{head}");
    }
    let _ = std::fs::remove_dir_all(&home);
}

/// With no keychain, with nobody signed in and with no client to sign in
/// as, `limen-cli` says which it is — and asks nobody anything.
#[test]
fn without_a_sign_in_limen_cli_says_why_and_asks_nobody() {
    let web = support::server();
    let site = format!("{}/nobody/api/v1", web.base);
    let (api, state) = rotating_platform("rt-0");
    let home = temp("none");

    let out = limen(&home, Path::new("unavailable"), &api, &site, &["workspace"])
        .output()
        .unwrap();
    let no = said(&out);
    assert!(!out.status.success(), "{no}");
    assert!(
        no.contains("limen-cli has no sign-in of its own")
            && no.contains("no keychain here")
            && no.contains("Nothing was asked of the website"),
        "{no}"
    );

    let empty = home.join("empty.json");
    let out = limen(&home, &empty, &api, &site, &["workspace"])
        .output()
        .unwrap();
    let no = said(&out);
    assert!(!out.status.success(), "{no}");
    assert!(
        no.contains("nobody is signed in. Sign in in Limen's window first"),
        "{no}"
    );

    let out = limen(&home, &empty, &api, &site, &["workspace"])
        .env("LIMEN_PLATFORM_CLIENT_ID", "")
        .output()
        .unwrap();
    let no = said(&out);
    assert!(!out.status.success() && no.contains("no client id"), "{no}");

    // The sign-in is over on the platform: said, and the dead token goes.
    let stale = keychain(&home, &api, "rt-long-gone");
    let out = limen(&home, &stale, &api, &site, &["workspace"])
        .output()
        .unwrap();
    let no = said(&out);
    assert!(!out.status.success() && no.contains("signed out"), "{no}");
    assert!(
        !std::fs::read_to_string(&stale)
            .unwrap()
            .contains("rt-long-gone")
    );

    assert!(
        web.requests("/nobody/").is_empty(),
        "the website was not asked"
    );
    assert_eq!(state.lock().unwrap().given, 0, "no refresh was made");
    assert!(!no.contains("rt-"), "a token is never printed: {no}");
    let _ = std::fs::remove_dir_all(&home);
}

/// The website is down: said as that, and the sign-in is kept.
#[test]
fn an_outage_is_not_a_sign_out_for_limen_cli() {
    let web = support::server();
    let site = format!("{}/down/api/v1", web.base);
    web.put(
        "/down/api/v1/workspaces",
        503,
        r#"{"error":"workspace_unavailable","error_description":"x"}"#,
    );
    let (api, state) = rotating_platform("rt-0");
    let home = temp("down");
    let keychain = keychain(&home, &api, "rt-0");
    let out = limen(&home, &keychain, &api, &site, &["workspace"])
        .output()
        .unwrap();
    let no = said(&out);
    assert!(!out.status.success(), "{no}");
    assert!(
        no.contains("the website is unavailable") && no.contains("the sign-in is as it was"),
        "{no}"
    );
    assert_eq!(web.requests("/down/").len(), 1, "asked once");
    assert_eq!(
        state.lock().unwrap().given,
        1,
        "one refresh, for the one question"
    );
    assert!(
        std::fs::read_to_string(&keychain).unwrap().contains("rt-1"),
        "still signed in"
    );
    let _ = std::fs::remove_dir_all(&home);
}
