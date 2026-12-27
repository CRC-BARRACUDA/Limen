//! Signing in to the platform: PKCE, the callback, and a whole sign-in against
//! a fake platform on the loopback. The keychain is not touched here — it would
//! be the real one of whoever runs the tests.

use std::collections::HashMap;
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use limen_core::account::*;

#[path = "../../limen-registry/tests/support/mod.rs"]
mod support;

#[test]
fn base64url_is_rfc4648_without_padding() {
    for (raw, want) in [
        (&b""[..], ""),
        (b"f", "Zg"),
        (b"fo", "Zm8"),
        (b"foo", "Zm9v"),
        (b"foob", "Zm9vYg"),
        (b"fooba", "Zm9vYmE"),
        (b"foobar", "Zm9vYmFy"),
        (&[0xfb, 0xff], "-_8"),
    ] {
        assert_eq!(base64url(raw), want, "{raw:?}");
    }
}

/// RFC 7636, appendix B.
#[test]
fn the_code_challenge_is_s256_of_the_verifier() {
    assert_eq!(
        code_challenge("dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk"),
        "E9Melhoa2OwvFrEMTJguCHaoeK1t8URWbuGJSstw-cM"
    );
}

fn platform(api_url: &str) -> Platform {
    Platform { api_url: api_url.into(), client_id: "limen-test".into() }
}

fn query(url: &str) -> HashMap<String, String> {
    let q = url.split_once('?').map(|(_, q)| q).unwrap_or("");
    url::form_urlencoded::parse(q.as_bytes()).into_owned().collect()
}

#[test]
fn the_sign_in_address_asks_for_a_code_with_pkce() {
    let s = SignIn::start(&platform("https://auth.example/api")).unwrap();
    let url = s.url().to_string();
    assert!(url.starts_with("https://auth.example/api/oauth/authorize?"), "{url}");
    let q = query(&url);
    assert_eq!(q["response_type"], "code");
    assert_eq!(q["client_id"], "limen-test");
    assert_eq!(q["scope"], SCOPES);
    assert_eq!(q["code_challenge_method"], "S256");
    assert_eq!(q["code_challenge"].len(), 43, "S256 of 32 bytes, base64url");
    assert!(q["state"].len() >= 22, "a state with 128 bits in it");
    let redirect = &q["redirect_uri"];
    assert!(redirect.starts_with("http://127.0.0.1:") && redirect.ends_with("/callback"), "{redirect}");
    let port: u16 = redirect["http://127.0.0.1:".len()..redirect.len() - "/callback".len()].parse().unwrap();
    assert_ne!(port, 0, "a real port, bound before the browser is sent");

    let other = SignIn::start(&platform("https://auth.example/api")).unwrap();
    let o = query(other.url());
    assert_ne!(o["state"], q["state"], "every sign-in has its own state");
    assert_ne!(o["code_challenge"], q["code_challenge"], "and its own verifier");
}

#[test]
fn the_callback_is_read_as_the_platform_meant_it() {
    let s = "st4te";
    assert_eq!(parse_callback("GET /callback?code=abc&state=st4te HTTP/1.1", s), Callback::Code("abc".into()));
    assert_eq!(parse_callback("GET /favicon.ico HTTP/1.1", s), Callback::NotOurs);
    assert_eq!(parse_callback("POST /callback?code=abc&state=st4te HTTP/1.1", s), Callback::NotOurs);
    assert_eq!(parse_callback("", s), Callback::NotOurs);
    assert!(matches!(
        parse_callback("GET /callback?code=abc&state=other HTTP/1.1", s),
        Callback::Refused(w) if w.contains("state")
    ));
    assert!(matches!(
        parse_callback("GET /callback?code=abc HTTP/1.1", s),
        Callback::Refused(_)
    ), "no state at all is refused too");
    assert_eq!(
        parse_callback("GET /callback?error=access_denied&error_description=User+said+no&state=st4te HTTP/1.1", s),
        Callback::Refused("User said no".into())
    );
    assert!(matches!(parse_callback("GET /callback?state=st4te HTTP/1.1", s), Callback::Refused(_)));
}

// ---- a fake platform ------------------------------------------------------- //

/// What the fake platform saw, and decides with.
#[derive(Default)]
struct Seen {
    token_forms: Vec<HashMap<String, String>>,
    bearers: Vec<String>,
    /// Refresh tokens already used: rotated away, as the real platform does.
    spent: Vec<String>,
}

/// A platform on the loopback: `/api/oauth/token` and `/api/me`. It checks the
/// PKCE verifier against `challenge` as the real one does.
fn fake_platform(challenge: Arc<Mutex<String>>, seen: Arc<Mutex<Seen>>) -> String {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let base = format!("http://127.0.0.1:{}/api", listener.local_addr().unwrap().port());
    std::thread::spawn(move || {
        for stream in listener.incoming().flatten() {
            serve(stream, &challenge, &seen);
        }
    });
    base
}

fn serve(mut s: TcpStream, challenge: &Mutex<String>, seen: &Mutex<Seen>) {
    let mut buf = Vec::new();
    let mut chunk = [0u8; 4096];
    let (head, mut body) = loop {
        let n = s.read(&mut chunk).unwrap();
        buf.extend_from_slice(&chunk[..n]);
        if let Some(i) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
            break (String::from_utf8_lossy(&buf[..i]).to_string(), buf[i + 4..].to_vec());
        }
        if n == 0 {
            return;
        }
    };
    let len: usize = head
        .lines()
        .find_map(|l| l.to_ascii_lowercase().strip_prefix("content-length:").map(|v| v.trim().parse().unwrap()))
        .unwrap_or(0);
    while body.len() < len {
        let n = s.read(&mut chunk).unwrap();
        body.extend_from_slice(&chunk[..n]);
    }
    let path = head.split_whitespace().nth(1).unwrap_or("").to_string();
    let bearer = head
        .lines()
        .find_map(|l| l.strip_prefix("Authorization: Bearer ").map(str::to_string))
        .unwrap_or_default();
    let (status, json) = if path == "/api/oauth/token" {
        let form: HashMap<String, String> = url::form_urlencoded::parse(&body).into_owned().collect();
        seen.lock().unwrap().token_forms.push(form.clone());
        match form.get("grant_type").map(String::as_str) {
            Some("authorization_code")
                if form.get("code").map(String::as_str) == Some("the-code")
                    && code_challenge(form.get("code_verifier").map(String::as_str).unwrap_or(""))
                        == *challenge.lock().unwrap() =>
            {
                ("200 OK", r#"{"access_token":"at-1","token_type":"Bearer","expires_in":900,"refresh_token":"rt-1"}"#)
            }
            Some("refresh_token")
                if form.get("refresh_token").map(String::as_str) == Some("rt-1")
                    && !seen.lock().unwrap().spent.contains(&"rt-1".to_string()) =>
            {
                seen.lock().unwrap().spent.push("rt-1".into());
                ("200 OK", r#"{"access_token":"at-2","token_type":"Bearer","expires_in":900,"refresh_token":"rt-2"}"#)
            }
            Some("refresh_token") => (
                "400 Bad Request",
                r#"{"error":"invalid_grant","error_description":"refresh token was already used"}"#,
            ),
            _ => ("400 Bad Request", r#"{"error":"invalid_grant","error_description":"PKCE verification failed"}"#),
        }
    } else if path == "/api/me" {
        seen.lock().unwrap().bearers.push(bearer.clone());
        if bearer.starts_with("at-") {
            ("200 OK", r#"{"id":"u-1","username":"jdoe","email":"j@x","first_name":"Jane","last_name":"Doe","roles":["user"]}"#)
        } else {
            ("401 Unauthorized", r#"{"error":"unauthorized","error_description":"No access token was provided"}"#)
        }
    } else {
        ("404 Not Found", "{}")
    };
    let reply = format!(
        "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{json}",
        json.len()
    );
    let _ = s.write_all(reply.as_bytes());
}

/// The browser coming back to the loopback port: what the page said.
fn browser_visits(url: &str) -> String {
    let rest = url.strip_prefix("http://").unwrap();
    let (host, path) = rest.split_once('/').unwrap();
    let mut s = TcpStream::connect(host).unwrap();
    write!(s, "GET /{path} HTTP/1.1\r\nHost: {host}\r\n\r\n").unwrap();
    let mut page = String::new();
    s.read_to_string(&mut page).unwrap();
    page
}

#[test]
fn a_whole_sign_in_against_a_fake_platform() {
    let challenge = Arc::new(Mutex::new(String::new()));
    let seen = Arc::new(Mutex::new(Seen::default()));
    let p = platform(&fake_platform(challenge.clone(), seen.clone()));

    let s = SignIn::start(&p).unwrap();
    let q = query(s.url());
    *challenge.lock().unwrap() = q["code_challenge"].clone();
    let redirect = q["redirect_uri"].clone();
    let state = q["state"].clone();

    let cancel = AtomicBool::new(false);
    let waiting = std::thread::spawn(move || s.finish(&cancel, Duration::from_secs(20)));
    // A favicon first, as a browser asks for: not the answer, and not fatal.
    let favicon = browser_visits(&redirect.replace("/callback", "/favicon.ico"));
    assert!(favicon.starts_with("HTTP/1.1 404"), "{favicon}");
    let page = browser_visits(&format!("{redirect}?code=the-code&state={state}"));
    assert!(page.starts_with("HTTP/1.1 200") && page.contains("Signed in"), "{page}");

    let (tokens, who) = waiting.join().unwrap().expect("signed in");
    assert_eq!(tokens.access_token, "at-1");
    assert_eq!(tokens.refresh_token.as_deref(), Some("rt-1"));
    assert!(!tokens.expiring(), "15 minutes left");
    assert_eq!(who.display_name(), "Jane Doe");
    assert_eq!(who.username, "jdoe");

    let seen = seen.lock().unwrap();
    let form = &seen.token_forms[0];
    assert_eq!(form["redirect_uri"], redirect, "the same redirect, port included, both times");
    assert_eq!(form["client_id"], "limen-test");
    assert!(!form.contains_key("client_secret"), "a public client sends no secret");
    assert_eq!(seen.bearers, ["at-1"]);
}

#[test]
fn a_refresh_rotates_and_a_spent_token_is_the_platforms_no() {
    let seen = Arc::new(Mutex::new(Seen::default()));
    let p = platform(&fake_platform(Arc::new(Mutex::new(String::new())), seen));
    let t = refresh(&p, "rt-1").unwrap();
    assert_eq!((t.access_token.as_str(), t.refresh_token.as_deref()), ("at-2", Some("rt-2")));
    let err = refresh(&p, "rt-1").unwrap_err();
    let said = err.downcast_ref::<PlatformSaid>().expect("the platform's own answer");
    assert_eq!(said.status, 400);
    assert_eq!(said.said, "refresh token was already used");
    assert_eq!(me(&p, "at-2").unwrap().id, "u-1");
    assert_eq!(me(&p, "nope").unwrap_err().downcast_ref::<PlatformSaid>().unwrap().status, 401);
}

#[test]
fn a_refused_sign_in_says_why_on_the_page_and_to_limen() {
    let p = platform("http://127.0.0.1:9/api");
    let s = SignIn::start(&p).unwrap();
    let q = query(s.url());
    let redirect = q["redirect_uri"].clone();
    let state = q["state"].clone();
    let cancel = AtomicBool::new(false);
    let waiting = std::thread::spawn(move || s.finish(&cancel, Duration::from_secs(20)));
    let page = browser_visits(&format!("{redirect}?error=access_denied&error_description=Denied&state={state}"));
    assert!(page.contains("Not signed in") && page.contains("Denied"), "{page}");
    let err = waiting.join().unwrap().unwrap_err().to_string();
    assert!(err.contains("Denied"), "{err}");
}

/// The port it held closes with it — `finish` takes the sign-in by value — but
/// that is not checked here: other sign-ins in this binary bind loopback ports
/// meanwhile, and the OS may hand one of them the port just freed.
#[test]
fn a_sign_in_can_be_cancelled() {
    let p = platform("http://127.0.0.1:9/api");
    let s = SignIn::start(&p).unwrap();
    let cancel = Arc::new(AtomicBool::new(false));
    let c = cancel.clone();
    let waiting = std::thread::spawn(move || s.finish(&c, Duration::from_secs(20)));
    std::thread::sleep(Duration::from_millis(150));
    cancel.store(true, std::sync::atomic::Ordering::Relaxed);
    let err = waiting.join().unwrap().unwrap_err().to_string();
    assert!(err.contains("cancelled"), "{err}");
}

#[test]
fn the_platform_comes_from_the_settings_and_needs_a_client() {
    let mut cfg = limen_core::Config::default();
    // The environment wins over the settings; this test owns neither variable.
    if std::env::var("LIMEN_PLATFORM_CLIENT_ID").is_ok() || std::env::var("LIMEN_PLATFORM_URL").is_ok() {
        return;
    }
    // No client id set: this build's platform's own, if it has one built in.
    let built_in = limen_core::environment::current().client_id;
    assert_eq!(Platform::from_config(&cfg).map(|p| p.client_id), built_in.map(str::to_string));
    cfg.platform_client_id = Some(" abc ".into());
    let p = Platform::from_config(&cfg).unwrap();
    assert_eq!(
        (p.api_url.as_str(), p.client_id.as_str()),
        (limen_core::environment::current().auth_api, "abc"),
        "this build's platform"
    );
    cfg.platform_url = Some("https://auth.example/api/".into());
    assert_eq!(Platform::from_config(&cfg).unwrap().api_url, "https://auth.example/api");

    // Production's id is built in, and only for production.
    cfg.platform_client_id = None;
    cfg.platform_url = Some("https://auth.barracuda-team.tech/api/".into());
    assert_eq!(Platform::from_config(&cfg).unwrap().client_id, "szkyo06i69uinrmr");
    cfg.platform_url = Some("https://auth.example/api".into());
    assert_eq!(Platform::from_config(&cfg), None, "another platform needs its own id");
    cfg.platform_url = Some(limen_core::environment::LOCAL.auth_api.into());
    assert_eq!(Platform::from_config(&cfg), None, "a local platform's id is the developer's");
}

#[test]
fn a_debug_build_talks_to_local_and_a_release_build_to_production() {
    use limen_core::environment::{self, for_build, LOCAL, PRODUCTION};
    assert_eq!(for_build(true), &LOCAL);
    assert_eq!(for_build(false), &PRODUCTION);
    assert_eq!(environment::current(), for_build(cfg!(debug_assertions)));
    assert_eq!(PRODUCTION.auth_api, "https://auth.barracuda-team.tech/api");
    // Each environment's services are its own: no mixing hosts.
    for e in [environment::LOCAL, environment::DEV, environment::PRODUCTION] {
        let host = |u: &str| url::Url::parse(u).unwrap().host_str().unwrap().to_string();
        let suffix = host(e.auth_api).trim_start_matches("auth").to_string();
        assert!(host(e.avatar_api).ends_with(&suffix) && host(e.asset_base).ends_with(&suffix), "{}", e.name);
        assert!(e.asset_base.ends_with('/'), "a files base is a directory: {}", e.name);
    }
}

// --------------------------------------------------------------------------- //
// One sign-in, two programs.
// --------------------------------------------------------------------------- //

/// A platform that rotates as the real one does: of all the refresh tokens
/// it ever gave, only the last works, once.
#[derive(Default)]
struct Rotating {
    current: String,
    given: u64,
    /// The refresh tokens that were sent after they were spent.
    refused: Vec<String>,
}

fn rotating_platform(first: &str) -> (String, Arc<Mutex<Rotating>>) {
    let state = Arc::new(Mutex::new(Rotating {
        current: first.into(),
        ..Rotating::default()
    }));
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let base = format!(
        "http://127.0.0.1:{}/api",
        listener.local_addr().unwrap().port()
    );
    let shared = state.clone();
    std::thread::spawn(move || {
        for stream in listener.incoming().flatten() {
            let state = shared.clone();
            std::thread::spawn(move || rotate(stream, &state));
        }
    });
    (base, state)
}

fn rotate(mut s: TcpStream, state: &Mutex<Rotating>) {
    let mut buf = Vec::new();
    let mut chunk = [0u8; 4096];
    let (head, mut body) = loop {
        let n = s.read(&mut chunk).unwrap_or(0);
        buf.extend_from_slice(&chunk[..n]);
        if let Some(i) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
            break (
                String::from_utf8_lossy(&buf[..i]).to_string(),
                buf[i + 4..].to_vec(),
            );
        }
        if n == 0 {
            return;
        }
    };
    let len: usize = head
        .lines()
        .find_map(|l| {
            l.to_ascii_lowercase()
                .strip_prefix("content-length:")
                .map(|v| v.trim().parse().unwrap())
        })
        .unwrap_or(0);
    while body.len() < len {
        let n = s.read(&mut chunk).unwrap();
        body.extend_from_slice(&chunk[..n]);
    }
    let path = head.split_whitespace().nth(1).unwrap_or("").to_string();
    let (status, json) = if path == "/api/oauth/token" {
        let form: HashMap<String, String> =
            url::form_urlencoded::parse(&body).into_owned().collect();
        let sent = form.get("refresh_token").cloned().unwrap_or_default();
        let mut state = state.lock().unwrap();
        if sent == state.current {
            state.given += 1;
            state.current = format!("rt-{}", state.given);
            let answer = format!(
                r#"{{"access_token":"at-{n}","token_type":"Bearer","expires_in":900,"refresh_token":"rt-{n}"}}"#,
                n = state.given
            );
            ("200 OK", answer)
        } else {
            state.refused.push(sent);
            (
                "400 Bad Request",
                r#"{"error":"invalid_grant","error_description":"refresh token was already used"}"#
                    .to_string(),
            )
        }
    } else if path == "/api/me" {
        ("200 OK", r#"{"id":"u-1","username":"jdoe"}"#.to_string())
    } else {
        ("404 Not Found", "{}".to_string())
    };
    // The answer takes a moment to arrive, as one from a real platform does:
    // whoever does not wait for it spends a token that is spent.
    std::thread::sleep(Duration::from_millis(15));
    let reply = format!(
        "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{json}",
        json.len()
    );
    let _ = s.write_all(reply.as_bytes());
}

fn temp(tag: &str) -> std::path::PathBuf {
    let dir = std::env::temp_dir().join(format!("limen-account-{}-{tag}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

/// A file that stands in for the keychain (debug builds only), holding
/// `token` for `api`. Never the user's keychain.
fn keychain(dir: &std::path::Path, api: &str, token: &str) -> std::path::PathBuf {
    let file = dir.join("keychain.json");
    std::fs::write(&file, serde_json::json!({ api: token }).to_string()).unwrap();
    file
}

fn keychain_named(dir: &std::path::Path, name: &str, api: &str, token: &str) -> std::path::PathBuf {
    let file = dir.join(name);
    std::fs::write(&file, serde_json::json!({ api: token }).to_string()).unwrap();
    file
}

fn kept_in(file: &std::path::Path, api: &str) -> Option<String> {
    let all: HashMap<String, String> =
        serde_json::from_str(&std::fs::read_to_string(file).ok()?).ok()?;
    all.get(api).cloned()
}

/// This test binary again, as another Limen: with its own home's lock and
/// keychain given in the environment, it plays `role` in
/// [`the_other_program`]. Nothing of this process's environment is changed.
fn another_limen(
    role: &str,
    api: &str,
    home: &std::path::Path,
    keychain: &std::path::Path,
    start: u128,
) -> std::process::Child {
    std::process::Command::new(std::env::current_exe().unwrap())
        .args([
            "the_other_program",
            "--exact",
            "--nocapture",
            "--test-threads",
            "1",
        ])
        .env("LIMEN_ACCOUNT_ROLE", role)
        .env("LIMEN_ACCOUNT_PLATFORM", api)
        .env("LIMEN_ACCOUNT_START", start.to_string())
        .env("LIMEN_HOME", home)
        .env("LIMEN_KEYCHAIN_FILE", keychain)
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .unwrap()
}

fn now_ms() -> u128 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_millis()
}

/// How many times each program refreshes, and how far apart the moments are.
const TIMES: u32 = 50;
const EVERY_MS: u128 = 200;

/// Not a test of its own: what [`another_limen`] runs. Without a role in the
/// environment it does nothing.
#[test]
fn the_other_program() {
    let Ok(role) = std::env::var("LIMEN_ACCOUNT_ROLE") else {
        return;
    };
    let p = platform(&std::env::var("LIMEN_ACCOUNT_PLATFORM").unwrap());
    let start: u128 = std::env::var("LIMEN_ACCOUNT_START")
        .unwrap()
        .parse()
        .unwrap();
    match role.as_str() {
        // The window: it has its session in memory, and renews it with the
        // refresh token it was last given.
        "window" | "cli" => {
            let mut mine = kept(&p).unwrap().expect("signed in before the test");
            for i in 0..TIMES {
                let at = start + u128::from(i) * EVERY_MS;
                let wait = at.saturating_sub(now_ms());
                std::thread::sleep(Duration::from_millis(wait as u64));
                if role == "window" {
                    let (t, kept) = renew(&p, &mine)
                        .unwrap_or_else(|e| panic!("the window, time {i}: signed out: {e:#}"));
                    assert!(kept, "the window, time {i}: the new token was kept");
                    mine = t.refresh_token.expect("a successor");
                } else {
                    // `limen-cli`: nothing in memory, the keychain only.
                    let found = restore(&p)
                        .unwrap_or_else(|e| panic!("limen-cli, time {i}: signed out: {e:#}"));
                    assert!(found.is_some(), "limen-cli, time {i}: nobody is signed in");
                }
            }
        }
        // A token the platform does not take any more: forgotten.
        "refused" => {
            let err = restore(&p).unwrap_err();
            assert_eq!(
                err.downcast_ref::<PlatformSaid>()
                    .expect("the platform's no")
                    .status,
                400
            );
            assert_eq!(kept(&p), Ok(None), "the refused token is forgotten");
            assert!(matches!(restore(&p), Ok(None)), "and nobody is signed in");
        }
        // No keychain at all is not "nobody is signed in" to `kept`, and
        // is to the window: it starts signed out.
        "none" => {
            assert!(kept(&p).is_err());
            assert_eq!(remembered(&p), None);
            assert!(!remember(&p, "rt-x"));
            assert!(matches!(restore(&p), Ok(None)));
        }
        // Asking the website as a member, with the sign-in the keychain
        // holds: each workspace named, and what came of it, on a line.
        "member" => {
            limen_registry::set_website(std::env::var("LIMEN_ACCOUNT_SITE").ok());
            let session = Session::from_keychain(p);
            for id in std::env::var("LIMEN_ACCOUNT_ASK").unwrap().split(',') {
                let answer = limen_registry::website::member_as(&[id, "modules"], &session)
                    .map(|body| String::from_utf8_lossy(&body).into_owned());
                println!("ASKED {id} => {answer:?}");
            }
        }
        other => panic!("no such role: {other}"),
    }
}

fn finished(role: &str, child: std::process::Child) {
    let out = child.wait_with_output().unwrap();
    assert!(
        out.status.success(),
        "{role}:\n{}\n{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
}

/// The window and `limen-cli` are two processes with one keychain entry.
/// They refresh at the same moment, fifty times: every refresh is taken by
/// the platform, which rotates the token each time, and neither program is
/// signed out — the platform never once sees a token that was spent.
#[test]
fn two_programs_refresh_at_the_same_moment_50_times_and_neither_is_signed_out() {
    let (api, state) = rotating_platform("rt-0");
    let dir = temp("together");
    let keychain = keychain(&dir, &api, "rt-0");
    let start = now_ms() + 1500;
    let window = another_limen("window", &api, &dir, &keychain, start);
    let cli = another_limen("cli", &api, &dir, &keychain, start);
    finished("the window", window);
    finished("limen-cli", cli);

    let state = state.lock().unwrap();
    assert_eq!(
        state.refused,
        Vec::<String>::new(),
        "a spent token was never sent"
    );
    assert_eq!(state.given, u64::from(TIMES) * 2, "every refresh was made");
    assert_eq!(
        kept_in(&keychain, &api).as_deref(),
        Some(state.current.as_str()),
        "the keychain has the last"
    );
    assert!(
        dir.join("account.lock").is_file(),
        "the lock is a file in Limen's home"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

/// A refresh token the platform refuses is forgotten, and a machine with no
/// keychain is one where nobody is signed in — neither is the other.
#[test]
fn a_refused_token_is_forgotten_and_no_keychain_is_nobody_signed_in() {
    let (api, state) = rotating_platform("rt-0");
    let dir = temp("refused");
    let stale = keychain(&dir, &api, "rt-long-gone");
    finished("refused", another_limen("refused", &api, &dir, &stale, 0));
    assert_eq!(state.lock().unwrap().refused, ["rt-long-gone"]);
    assert_eq!(kept_in(&stale, &api), None);

    finished(
        "none",
        another_limen("none", &api, &dir, std::path::Path::new("unavailable"), 0),
    );
    assert_eq!(
        state.lock().unwrap().given,
        0,
        "nothing was asked for with no keychain"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

/// Another Limen asks the website for the modules of each workspace in
/// `ask`, as the user the keychain is signed in as: what it said of each.
fn asks_as_a_member(
    api: &str,
    home: &std::path::Path,
    keychain: &std::path::Path,
    site: &str,
    ask: &[&str],
) -> Vec<String> {
    let out = std::process::Command::new(std::env::current_exe().unwrap())
        .args([
            "the_other_program",
            "--exact",
            "--nocapture",
            "--test-threads",
            "1",
        ])
        .env("LIMEN_ACCOUNT_ROLE", "member")
        .env("LIMEN_ACCOUNT_PLATFORM", api)
        .env("LIMEN_ACCOUNT_START", "0")
        .env("LIMEN_ACCOUNT_SITE", site)
        .env("LIMEN_ACCOUNT_ASK", ask.join(","))
        .env("LIMEN_HOME", home)
        .env("LIMEN_KEYCHAIN_FILE", keychain)
        .output()
        .unwrap();
    let said = String::from_utf8_lossy(&out.stdout).into_owned();
    assert!(
        out.status.success(),
        "{said}\n{}",
        String::from_utf8_lossy(&out.stderr)
    );
    // The test harness writes on the first of these lines before it.
    said.lines()
        .filter_map(|l| l.split_once("ASKED ").map(|(_, asked)| asked.to_string()))
        .collect()
}

/// The bearer of each request the website got for `workspace`, in order.
fn bearers(web: &support::Fake, workspace: &str) -> Vec<String> {
    web.requests(&format!("/workspaces/{workspace}/"))
        .iter()
        .map(|head| {
            head.lines()
                .find_map(|l| l.strip_prefix("Authorization: Bearer "))
                .unwrap_or("(none)")
                .trim()
                .to_string()
        })
        .collect()
}

/// What the website's answers to a member mean, each told from the others:
/// `401` is answered by one refresh and one more question, and is "signed
/// out" only after that; `404 workspace_not_found` is access ended, not a
/// missing module and not an outage; `503` is an outage, which spends no
/// refresh and changes nothing.
#[test]
fn the_websites_refusals_to_a_member_are_told_apart() {
    let (_held, web) = support::site();
    let (api, state) = rotating_platform("rt-0");
    let dir = temp("member");
    let keychain = keychain(&dir, &api, "rt-0");
    let at = |id: &str| format!("/site/api/v1/workspaces/{id}/modules");
    let no = |status: u16, code: &str| {
        support::Reply::new(
            status,
            format!(r#"{{"error":"{code}","error_description":"x"}}"#),
        )
        .header("WWW-Authenticate", "Bearer")
    };
    web.put(&at("m-ok"), 200, "fine");
    web.say(
        &at("m-once"),
        vec![
            no(401, "unauthorized"),
            support::Reply::new(200, "fine now"),
        ],
    );
    web.say(&at("m-out"), vec![no(401, "unauthorized")]);
    web.say(&at("m-gone"), vec![no(404, "workspace_not_found")]);
    web.say(&at("m-nomodule"), vec![no(404, "module_not_found")]);
    web.say(&at("m-down"), vec![no(503, "workspace_unavailable")]);
    web.say(&at("m-idp"), vec![no(503, "idp_unavailable")]);
    web.say(&at("m-odd"), vec![no(404, "not_found")]);

    let ask = [
        "m-ok",
        "m-once",
        "m-out",
        "m-gone",
        "m-nomodule",
        "m-down",
        "m-idp",
        "m-odd",
    ];
    let said = asks_as_a_member(&api, &dir, &keychain, &web.site_api(), &ask);
    let of = |id: &str| -> &str {
        said.iter()
            .find_map(|l| l.strip_prefix(&format!("{id} => ")))
            .unwrap_or_else(|| panic!("{id} was asked: {said:?}"))
    };

    // The first question needs a token: one refresh, from the keychain.
    assert_eq!(of("m-ok"), r#"Ok("fine")"#);
    assert_eq!(bearers(web, "m-ok"), ["at-1"]);
    // 401: one refresh, the question once more, and it is answered.
    assert_eq!(of("m-once"), r#"Ok("fine now")"#);
    assert_eq!(bearers(web, "m-once"), ["at-1", "at-2"]);
    // 401 again with the fresh token: signed out, and not asked a third time.
    assert_eq!(of("m-out"), "Err(SignedOut)");
    assert_eq!(bearers(web, "m-out"), ["at-2", "at-3"]);
    // The workspace is not there for this user: access ended.
    assert_eq!(of("m-gone"), "Err(AccessEnded)");
    // A module that is not there is that, as for anybody.
    assert!(
        of("m-nomodule").starts_with("Err(Web(Missing { code: \"module_not_found\""),
        "{}",
        of("m-nomodule")
    );
    // 503, whatever its code: an outage.
    for id in ["m-down", "m-idp"] {
        assert!(
            of(id).starts_with("Err(Web(Unavailable("),
            "{id}: {}",
            of(id)
        );
    }
    // A 404 that is not the registry's is not "access ended" either.
    assert!(
        of("m-odd").starts_with("Err(Web(Unavailable("),
        "{}",
        of("m-odd")
    );
    // None of those was asked twice, or spent a refresh.
    for id in ["m-gone", "m-nomodule", "m-down", "m-idp", "m-odd"] {
        assert_eq!(bearers(web, id), ["at-3"], "{id}");
    }
    let given = state.lock().unwrap().given;
    assert_eq!(
        given, 3,
        "one refresh to begin with, and one for each 401 answered"
    );
    assert_eq!(state.lock().unwrap().refused, Vec::<String>::new());
    // The sign-in is still there after all of it — a 401 from the website
    // and an outage erase nothing.
    assert_eq!(kept_in(&keychain, &api).as_deref(), Some("rt-3"));

    // The platform no longer renews the sign-in: signed out, the website
    // is not asked at all, and the dead token is gone.
    let stale = keychain_named(&dir, "stale.json", &api, "rt-long-gone");
    let said = asks_as_a_member(&api, &dir, &stale, &web.site_api(), &["m-stale"]);
    assert_eq!(said, ["m-stale => Err(SignedOut)"]);
    assert_eq!(kept_in(&stale, &api), None);
    // Nobody signed in, and no keychain: said as that, and nobody is asked.
    let empty = dir.join("empty.json");
    let said = asks_as_a_member(&api, &dir, &empty, &web.site_api(), &["m-nobody"]);
    assert!(
        said[0].starts_with("m-nobody => Err(NotSignedIn(\"nobody is signed in"),
        "{said:?}"
    );
    let said = asks_as_a_member(
        &api,
        &dir,
        std::path::Path::new("unavailable"),
        &web.site_api(),
        &["m-nokeys"],
    );
    assert!(
        said[0].contains("Err(NotSignedIn(") && said[0].contains("no keychain here"),
        "{said:?}"
    );
    for id in ["m-stale", "m-nobody", "m-nokeys"] {
        assert!(
            bearers(web, id).is_empty(),
            "{id}: the website was not asked"
        );
    }
    assert_eq!(
        state.lock().unwrap().given,
        given,
        "and no refresh was made"
    );
    let _ = std::fs::remove_dir_all(&dir);
}
