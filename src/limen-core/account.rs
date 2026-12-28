//! Signing in to the Barracuda platform.
//!
//! OAuth 2.0 authorization code with PKCE, as a native app does it (RFC 8252):
//! Limen is a *public* client — it is installed on the user's machine and can
//! keep no secret — so the platform requires PKCE with S256 of it, and the code
//! comes back to a loopback address, `http://127.0.0.1:<port>/callback`, on a
//! port that is whatever is free at that moment.
//!
//! 1. [`SignIn::start`] binds the port and builds the sign-in address, with a
//!    fresh PKCE verifier and `state`.
//! 2. The caller opens that address in the user's browser.
//! 3. [`SignIn::finish`] waits for the one callback, checks `state`, exchanges
//!    the code for tokens and reads who signed in from `/me`.
//!
//! The refresh token is kept in the OS keychain (Secret Service, Windows
//! Credential Manager, macOS Keychain) and nowhere else; the access token only
//! in memory. The platform rotates a public client's refresh token on every use,
//! so each refresh stores the new one, and refreshes never run two at a time:
//! not in one Limen, and not in two — the window and `limen-cli` share the
//! keychain entry, so a refresh is made under a lock on a file in Limen's
//! home, with the keychain read again once the lock is held.
//!
//! HTTP goes through `curl`, as everywhere in Limen — with the token handed to
//! it on stdin, so it never appears in a process list.

use std::io::{Read, Write};
use std::net::{Shutdown, TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;
use std::time::{Duration, Instant, SystemTime};

use anyhow::{anyhow, bail, Context, Result};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::Config;


/// What Limen asks for: who the user is.
pub const SCOPES: &str = "openid profile email";

/// The path the platform redirects back to, on the loopback port.
pub const CALLBACK_PATH: &str = "/callback";

/// The keychain's name for Limen's entries; the user part is the platform URL,
/// so two platforms (local and production) keep separate sessions.
const KEYRING_SERVICE: &str = "limen";

/// Which platform to sign in to, and as which client.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Platform {
    /// The API root: `https://auth…/api`, under which `/oauth/…` and `/me` live.
    pub api_url: String,
    /// Limen's public client id, as registered on the platform.
    pub client_id: String,
}

impl Platform {
    /// From the settings, with `LIMEN_PLATFORM_URL` and
    /// `LIMEN_PLATFORM_CLIENT_ID` in the environment taking precedence. With
    /// no client id set, the one built in for that platform (production's);
    /// `None` when there is none of those either: nothing to sign in as.
    pub fn from_config(cfg: &Config) -> Option<Self> {
        let env = |k: &str| std::env::var(k).ok().map(|v| v.trim().to_string()).filter(|v| !v.is_empty());
        let api_url = env("LIMEN_PLATFORM_URL")
            .or_else(|| cfg.platform_url.clone().filter(|v| !v.trim().is_empty()))
            .unwrap_or_else(|| crate::environment::current().auth_api.to_string());
        let api_url = api_url.trim().trim_end_matches('/').to_string();
        // A built-in id belongs to its own platform only: pointed at another,
        // Limen needs that platform's id.
        let client_id = env("LIMEN_PLATFORM_CLIENT_ID")
            .or_else(|| cfg.platform_client_id.clone().filter(|v| !v.trim().is_empty()))
            .or_else(|| crate::environment::by_auth_api(&api_url)?.client_id.map(str::to_string))?;
        Some(Self { api_url, client_id: client_id.trim().to_string() })
    }

    fn endpoint(&self, path: &str) -> String {
        format!("{}{path}", self.api_url)
    }

    /// The user's own settings page in auth-ui: the API's origin (the API is
    /// served under `/api` beside the UI) and `/settings`.
    pub fn account_settings_url(&self) -> String {
        format!("{}/settings", self.api_url.strip_suffix("/api").unwrap_or(&self.api_url))
    }
}

/// Who signed in, as `/me` says. Not a secret: kept in the settings so the
/// account shows at once on the next start, before the session is checked.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Account {
    pub id: String,
    #[serde(default)]
    pub username: String,
    #[serde(default)]
    pub email: String,
    #[serde(default)]
    pub first_name: String,
    #[serde(default)]
    pub last_name: String,
}

impl Account {
    /// "First Last", or the username when there is no name.
    pub fn display_name(&self) -> String {
        let full = format!("{} {}", self.first_name.trim(), self.last_name.trim());
        let full = full.trim();
        if full.is_empty() {
            self.username.clone()
        } else {
            full.to_string()
        }
    }
}

/// The tokens of a session.
#[derive(Debug, Clone)]
pub struct Tokens {
    pub access_token: String,
    /// When the access token stops working.
    pub expires_at: SystemTime,
    /// Rotated on every refresh; `None` if the platform gave none.
    pub refresh_token: Option<String>,
}

impl Tokens {
    /// Whether the access token has less than a minute left.
    pub fn expiring(&self) -> bool {
        self.expires_at
            .duration_since(SystemTime::now())
            .map(|left| left < Duration::from_secs(60))
            .unwrap_or(true)
    }
}

// --------------------------------------------------------------------------- //
// PKCE and the sign-in address.
// --------------------------------------------------------------------------- //

/// Unpadded base64url (RFC 4648 §5), as PKCE and `state` use.
pub fn base64url(bytes: &[u8]) -> String {
    const A: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let b = [chunk[0], *chunk.get(1).unwrap_or(&0), *chunk.get(2).unwrap_or(&0)];
        let n = (u32::from(b[0]) << 16) | (u32::from(b[1]) << 8) | u32::from(b[2]);
        for i in 0..=chunk.len() {
            out.push(A[((n >> (18 - 6 * i)) & 63) as usize] as char);
        }
    }
    out
}

/// `n` bytes from the operating system's random source, base64url-encoded.
fn random(n: usize) -> Result<String> {
    let mut buf = vec![0u8; n];
    getrandom::fill(&mut buf).map_err(|e| anyhow!("no random source: {e}"))?;
    Ok(base64url(&buf))
}

/// The S256 code challenge for a verifier (RFC 7636 §4.2).
pub fn code_challenge(verifier: &str) -> String {
    base64url(&Sha256::digest(verifier.as_bytes()))
}

/// The address the browser is sent to.
pub fn authorize_url(p: &Platform, redirect_uri: &str, state: &str, challenge: &str) -> String {
    let query: String = url::form_urlencoded::Serializer::new(String::new())
        .append_pair("response_type", "code")
        .append_pair("client_id", &p.client_id)
        .append_pair("redirect_uri", redirect_uri)
        .append_pair("scope", SCOPES)
        .append_pair("state", state)
        .append_pair("code_challenge", challenge)
        .append_pair("code_challenge_method", "S256")
        .finish();
    format!("{}?{query}", p.endpoint("/oauth/authorize"))
}

// --------------------------------------------------------------------------- //
// The callback.
// --------------------------------------------------------------------------- //

/// What a request to the loopback port turned out to be.
#[derive(Debug, PartialEq, Eq)]
pub enum Callback {
    /// The platform's answer: the code.
    Code(String),
    /// The platform's answer: no — with why, in its words.
    Refused(String),
    /// Something else asking (a favicon, a stray request): not the answer.
    NotOurs,
}

/// Read a request's first line — `GET /callback?code=…&state=… HTTP/1.1` — as
/// the answer to the sign-in that sent `state`.
///
/// A callback whose `state` is not this sign-in's is refused, not ignored: it
/// is either a stale tab or someone trying to sign the user in as themselves.
pub fn parse_callback(request_line: &str, state: &str) -> Callback {
    let mut parts = request_line.split_whitespace();
    let (Some("GET"), Some(target)) = (parts.next(), parts.next()) else {
        return Callback::NotOurs;
    };
    let (path, query) = target.split_once('?').unwrap_or((target, ""));
    if path != CALLBACK_PATH {
        return Callback::NotOurs;
    }
    let mut code = None;
    let mut got_state = None;
    let mut error = None;
    let mut error_description = None;
    for (k, v) in url::form_urlencoded::parse(query.as_bytes()) {
        match k.as_ref() {
            "code" => code = Some(v.into_owned()),
            "state" => got_state = Some(v.into_owned()),
            "error" => error = Some(v.into_owned()),
            "error_description" => error_description = Some(v.into_owned()),
            _ => {}
        }
    }
    if got_state.as_deref() != Some(state) {
        return Callback::Refused("the answer was not for this sign-in (state did not match)".into());
    }
    if let Some(e) = error {
        return Callback::Refused(error_description.unwrap_or(e));
    }
    match code {
        Some(c) if !c.is_empty() => Callback::Code(c),
        _ => Callback::Refused("the platform sent no code".into()),
    }
}

/// The page the browser shows once the answer has arrived.
fn page(ok: bool, message: &str) -> String {
    let (title, colour) = if ok { ("Signed in", "#3fb950") } else { ("Not signed in", "#f85149") };
    let escaped = message.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;");
    format!(
        "<!doctype html><html><head><meta charset=\"utf-8\"><title>{title}</title></head>\
         <body style=\"background:#0d0d0d;color:#ddd;font-family:monospace;display:flex;\
         align-items:center;justify-content:center;height:100vh;margin:0\"><div>\
         <h2 style=\"color:{colour}\">{title}</h2><p>{escaped}</p></div></body></html>"
    )
}

fn respond(stream: &mut TcpStream, status: &str, body: &str) {
    let reply = format!(
        "HTTP/1.1 {status}\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\n\
         Cache-Control: no-store\r\nConnection: close\r\n\r\n{body}",
        body.len()
    );
    let _ = stream.write_all(reply.as_bytes());
    let _ = stream.flush();
    // Close our side first and let the browser finish: closing a socket that
    // still holds unread bytes sends a reset, which can reach the browser
    // before the page does — "connection reset" instead of "Signed in".
    let _ = stream.shutdown(Shutdown::Write);
    let _ = stream.set_read_timeout(Some(Duration::from_millis(500)));
    let mut sink = [0u8; 1024];
    while matches!(stream.read(&mut sink), Ok(n) if n > 0) {}
}

/// The first line of a request. The whole head is read — up to the blank line
/// — so that nothing is left unread when the answer goes back; and with a
/// limit, as nothing from the network is read without one.
fn request_line(stream: &mut TcpStream) -> Result<String> {
    stream.set_read_timeout(Some(Duration::from_secs(5)))?;
    let mut buf = Vec::new();
    let mut chunk = [0u8; 1024];
    while !buf.windows(4).any(|w| w == b"\r\n\r\n") && buf.len() < 16 * 1024 {
        let n = stream.read(&mut chunk)?;
        if n == 0 {
            break;
        }
        buf.extend_from_slice(&chunk[..n]);
    }
    let text = String::from_utf8_lossy(&buf);
    Ok(text.lines().next().unwrap_or_default().to_string())
}

// --------------------------------------------------------------------------- //
// Talking to the platform.
// --------------------------------------------------------------------------- //

/// The platform said no: its HTTP status and its own words.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlatformSaid {
    pub status: u16,
    pub said: String,
}

impl std::fmt::Display for PlatformSaid {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "the platform answered {}: {}", self.status, self.said)
    }
}

impl std::error::Error for PlatformSaid {}

/// The platform's own words for a failure: `error_description`, else `error`.
fn platform_error(status: u16, body: &str) -> anyhow::Error {
    let v: serde_json::Value = serde_json::from_str(body).unwrap_or_default();
    let said = v["error_description"]
        .as_str()
        .or_else(|| v["error"].as_str())
        .or_else(|| v["message"].as_str())
        .map(str::to_string)
        .unwrap_or_else(|| body.chars().take(200).collect());
    anyhow::Error::new(PlatformSaid { status, said })
}

#[derive(Deserialize)]
struct TokenAnswer {
    access_token: String,
    #[serde(default)]
    expires_in: u64,
    #[serde(default)]
    refresh_token: Option<String>,
}

fn tokens(p: &Platform, form: &[(&str, &str)]) -> Result<Tokens> {
    let (status, body) = crate::net::request(&p.endpoint("/oauth/token"), Some(form), None)?;
    if status != 200 {
        return Err(platform_error(status, &body));
    }
    let t: TokenAnswer = serde_json::from_str(&body).context("reading the platform's tokens")?;
    Ok(Tokens {
        access_token: t.access_token,
        expires_at: SystemTime::now() + Duration::from_secs(t.expires_in.max(1)),
        refresh_token: t.refresh_token.filter(|r| !r.is_empty()),
    })
}

/// Who the access token belongs to.
pub fn me(p: &Platform, access_token: &str) -> Result<Account> {
    let (status, body) = crate::net::request(&p.endpoint("/me"), None, Some(access_token))?;
    if status != 200 {
        return Err(platform_error(status, &body));
    }
    serde_json::from_str(&body).context("reading who signed in")
}

/// New tokens for a refresh token. The platform rotates it: the one passed in
/// stops working, and the answer carries its successor.
pub fn refresh(p: &Platform, refresh_token: &str) -> Result<Tokens> {
    tokens(
        p,
        &[("grant_type", "refresh_token"), ("refresh_token", refresh_token), ("client_id", &p.client_id)],
    )
}

// --------------------------------------------------------------------------- //
// Signing in.
// --------------------------------------------------------------------------- //

/// A sign-in under way: the loopback port is bound, the address is built.
pub struct SignIn {
    platform: Platform,
    listener: TcpListener,
    redirect_uri: String,
    state: String,
    verifier: String,
    url: String,
}

impl SignIn {
    /// Bind a free loopback port and build the address to send the browser to.
    pub fn start(p: &Platform) -> Result<Self> {
        let listener = TcpListener::bind(("127.0.0.1", 0)).context("opening a local port for the sign-in")?;
        let port = listener.local_addr()?.port();
        let redirect_uri = format!("http://127.0.0.1:{port}{CALLBACK_PATH}");
        let verifier = random(32)?;
        let state = random(16)?;
        let url = authorize_url(p, &redirect_uri, &state, &code_challenge(&verifier));
        Ok(Self { platform: p.clone(), listener, redirect_uri, state, verifier, url })
    }

    /// Where to send the browser.
    pub fn url(&self) -> &str {
        &self.url
    }

    /// Wait for the browser to come back, then trade the code for a session.
    /// Gives up when `cancel` is set or `timeout` passes.
    pub fn finish(self, cancel: &AtomicBool, timeout: Duration) -> Result<(Tokens, Account)> {
        let code = self.wait(cancel, timeout)?;
        let t = tokens(
            &self.platform,
            &[
                ("grant_type", "authorization_code"),
                ("code", &code),
                ("redirect_uri", &self.redirect_uri),
                ("client_id", &self.platform.client_id),
                ("code_verifier", &self.verifier),
            ],
        )?;
        let who = me(&self.platform, &t.access_token)?;
        Ok((t, who))
    }

    fn wait(&self, cancel: &AtomicBool, timeout: Duration) -> Result<String> {
        self.listener.set_nonblocking(true)?;
        let deadline = Instant::now() + timeout;
        loop {
            if cancel.load(Ordering::Relaxed) {
                bail!("the sign-in was cancelled");
            }
            if Instant::now() > deadline {
                bail!("the browser did not come back within {} minutes", timeout.as_secs() / 60);
            }
            match self.listener.accept() {
                Ok((mut stream, _)) => {
                    stream.set_nonblocking(false)?;
                    let line = request_line(&mut stream).unwrap_or_default();
                    match parse_callback(&line, &self.state) {
                        Callback::NotOurs => respond(&mut stream, "404 Not Found", ""),
                        Callback::Code(code) => {
                            respond(&mut stream, "200 OK", &page(true, "You can close this tab and go back to Limen."));
                            return Ok(code);
                        }
                        Callback::Refused(why) => {
                            respond(&mut stream, "200 OK", &page(false, &why));
                            bail!("the platform refused the sign-in: {why}");
                        }
                    }
                }
                Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                    std::thread::sleep(Duration::from_millis(100));
                }
                Err(e) => return Err(e).context("waiting for the browser"),
            }
        }
    }
}

// --------------------------------------------------------------------------- //
// Keeping the session.
// --------------------------------------------------------------------------- //

/// Refreshes never overlap inside this Limen: the platform rotates the
/// refresh token, so two at once would spend the same one twice and lose the
/// session. Between two Limens — the window and `limen-cli` — it is the file
/// [`Turn`] holds that keeps them apart.
static REFRESHING: Mutex<()> = Mutex::new(());

/// The file in Limen's home that is locked while a refresh is made. Nothing
/// is ever written to it.
const TURN_FILE: &str = "account.lock";

/// How long another Limen's refresh is waited for. A refresh is one request,
/// given up on after half a minute; the keychain may ask the user to unlock.
const TURN_WAIT: Duration = Duration::from_secs(90);

/// The right to refresh: nobody else, in this Limen or another on this home,
/// refreshes while it is held. Let go when dropped — and by the operating
/// system if the process dies, so a crash leaves nothing to clear.
struct Turn {
    _here: std::sync::MutexGuard<'static, ()>,
    _file: Option<std::fs::File>,
}

/// Wait for the turn to refresh. An error when another Limen held it for
/// longer than a refresh takes: refreshing anyway would spend the token it
/// is spending, and sign the user out.
fn turn() -> Result<Turn> {
    let here = REFRESHING.lock().unwrap_or_else(|e| e.into_inner());
    let home = crate::paths::home();
    let path = home.join(TURN_FILE);
    let _ = std::fs::create_dir_all(&home);
    let file = std::fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open(&path)
        // Somebody else's file can still be locked: it is never written to.
        .or_else(|first| std::fs::File::open(&path).map_err(|_| first));
    let file = match file {
        Ok(file) => file,
        // A home that cannot be written to: there is nothing to lock, and
        // the sign-in still works for the one Limen that is running.
        Err(e) => {
            limen_proto::say!(
                "[account] {} cannot be made ({e}); refreshing without it",
                path.display()
            );
            return Ok(Turn {
                _here: here,
                _file: None,
            });
        }
    };
    let until = Instant::now() + TURN_WAIT;
    loop {
        match file.try_lock() {
            Ok(()) => {
                return Ok(Turn {
                    _here: here,
                    _file: Some(file),
                });
            }
            Err(std::fs::TryLockError::WouldBlock) if Instant::now() < until => {
                std::thread::sleep(Duration::from_millis(20));
            }
            Err(std::fs::TryLockError::WouldBlock) => bail!(
                "another Limen is refreshing the sign-in ({} is held) and has not finished: \
                 nothing was asked of the platform; try again",
                path.display()
            ),
            // A file system that cannot lock: nothing to wait for.
            Err(std::fs::TryLockError::Error(e)) => {
                limen_proto::say!(
                    "[account] {} cannot be locked ({e}); refreshing without it",
                    path.display()
                );
                return Ok(Turn {
                    _here: here,
                    _file: None,
                });
            }
        }
    }
}

/// There is no keychain to ask: no Secret Service on this machine, or it
/// refused. Not "nothing is kept there".
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NoKeychain(pub String);

impl std::fmt::Display for NoKeychain {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "the system keychain is not available: {}", self.0)
    }
}

impl std::error::Error for NoKeychain {}

/// In a debug build, a file that stands in for the keychain: named by
/// `LIMEN_KEYCHAIN_FILE`, it holds the refresh tokens as the keychain would,
/// by platform. For tests, which never touch the user's keychain — and need
/// two programs to share one. `unavailable` in the variable is a machine
/// with no keychain. A release build does not read the variable: a refresh
/// token is never kept in a file.
#[cfg(debug_assertions)]
mod stand_in {
    use super::NoKeychain;
    use std::collections::BTreeMap;
    use std::path::PathBuf;

    pub(super) fn file() -> Option<Result<PathBuf, NoKeychain>> {
        let named = std::env::var("LIMEN_KEYCHAIN_FILE")
            .ok()
            .filter(|v| !v.is_empty())?;
        Some(match named.as_str() {
            "unavailable" => Err(NoKeychain("there is none on this machine".into())),
            path => Ok(PathBuf::from(path)),
        })
    }

    pub(super) fn read(path: &PathBuf) -> BTreeMap<String, String> {
        std::fs::read_to_string(path)
            .ok()
            .and_then(|text| serde_json::from_str(&text).ok())
            .unwrap_or_default()
    }

    pub(super) fn write(path: &PathBuf, all: &BTreeMap<String, String>) -> Result<(), NoKeychain> {
        let text = serde_json::to_string(all).unwrap_or_default();
        // Whole or not at all: a reader never sees half of it.
        let part = path.with_extension("part");
        std::fs::write(&part, text)
            .and_then(|()| std::fs::rename(&part, path))
            .map_err(|e| NoKeychain(e.to_string()))
    }
}

fn entry(p: &Platform) -> Result<keyring::Entry, NoKeychain> {
    keyring::Entry::new(KEYRING_SERVICE, &p.api_url).map_err(|e| NoKeychain(e.to_string()))
}

/// The refresh token the keychain holds for this platform: `None` when it
/// holds none, an error when there is no keychain to ask.
pub fn kept(p: &Platform) -> Result<Option<String>, NoKeychain> {
    #[cfg(debug_assertions)]
    if let Some(file) = stand_in::file() {
        return Ok(stand_in::read(&file?)
            .remove(&p.api_url)
            .filter(|t| !t.is_empty()));
    }
    match entry(p)?.get_password() {
        Ok(token) => Ok(Some(token).filter(|t| !t.is_empty())),
        Err(keyring::Error::NoEntry) => Ok(None),
        Err(e) => Err(NoKeychain(e.to_string())),
    }
}

fn keep(p: &Platform, refresh_token: &str) -> Result<(), NoKeychain> {
    #[cfg(debug_assertions)]
    if let Some(file) = stand_in::file() {
        let file = file?;
        let mut all = stand_in::read(&file);
        all.insert(p.api_url.clone(), refresh_token.to_string());
        return stand_in::write(&file, &all);
    }
    entry(p)?
        .set_password(refresh_token)
        .map_err(|e| NoKeychain(e.to_string()))
}

/// Keep the refresh token in the keychain. `false` when there is no keychain to
/// keep it in — the session then lasts until Limen closes. It waits for a
/// refresh another Limen is making: that one's token is not written over
/// this one a moment later.
pub fn remember(p: &Platform, refresh_token: &str) -> bool {
    let _turn = turn();
    keep(p, refresh_token).is_ok()
}

/// The refresh token the keychain holds for this platform, if any.
pub fn remembered(p: &Platform) -> Option<String> {
    kept(p).ok().flatten()
}

/// Forget the session: the keychain entry goes. The platform has no revoke
/// endpoint, so the refresh token simply stops being anywhere. It waits for
/// a refresh another Limen is making, which would otherwise put a token
/// back after the user signed out.
pub fn forget(p: &Platform) {
    let _turn = turn();
    erase(p);
}

fn erase(p: &Platform) {
    #[cfg(debug_assertions)]
    if let Some(file) = stand_in::file() {
        if let Ok(file) = file {
            let mut all = stand_in::read(&file);
            all.remove(&p.api_url);
            let _ = stand_in::write(&file, &all);
        }
        return;
    }
    if let Ok(e) = entry(p) {
        let _ = e.delete_credential();
    }
}

/// Whether the platform refused the refresh token itself — expired, revoked,
/// already used: it will never work again. A network failure or a server
/// error is not that.
fn refused(e: &anyhow::Error) -> bool {
    e.downcast_ref::<PlatformSaid>()
        .is_some_and(|s| (400..500).contains(&s.status))
}

/// One refresh, with the turn held. The token that is spent is the one the
/// keychain holds *now*: another Limen may have refreshed since the caller
/// read its own, and that one is spent already. `given` — what the caller
/// has in memory — is used only when the keychain holds none: a session that
/// could not be kept there. `None`: there is no token at all.
fn renew_in_turn(p: &Platform, given: Option<&str>) -> Result<Option<(Tokens, bool)>> {
    let Some(current) = remembered(p).or_else(|| given.map(str::to_string)) else {
        return Ok(None);
    };
    let t = refresh(p, &current)?;
    let kept = match &t.refresh_token {
        Some(next) => keep(p, next).is_ok(),
        None => false,
    };
    Ok(Some((t, kept)))
}

/// Swap the session's refresh token for a new session, and keep its
/// successor. Whether it could be kept is the `bool`.
///
/// `refresh_token` is the one the caller has; the one the keychain holds is
/// what is spent, when it holds one — see [`renew_in_turn`]. Refreshes wait
/// for each other, in this Limen and between the window and `limen-cli`.
pub fn renew(p: &Platform, refresh_token: &str) -> Result<(Tokens, bool)> {
    let _turn = turn()?;
    renew_in_turn(p, Some(refresh_token))?.context("no refresh token to renew the session with")
}

/// The session the keychain holds, brought back to life: refreshed (and the
/// rotated token kept), and who it is for. `None` when nothing is remembered.
/// A refresh token the platform no longer accepts is forgotten.
pub fn restore(p: &Platform) -> Result<Option<(Tokens, Account)>> {
    let t = {
        let _turn = turn()?;
        match renew_in_turn(p, None) {
            Ok(None) => return Ok(None),
            Ok(Some((t, _))) => t,
            Err(e) => {
                // Forgotten with the turn still held: what is erased is the
                // token that was refused, not one another Limen just kept.
                if refused(&e) {
                    erase(p);
                }
                return Err(e);
            }
        }
    };
    let who = me(p, &t.access_token)?;
    Ok(Some((t, who)))
}

// --------------------------------------------------------------------------- //
// The session, as the website is asked with it.
// --------------------------------------------------------------------------- //

/// Why there is no session to ask the website with.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NoSession {
    /// The sign-in is kept in the system keychain, and there is none here
    /// to read it from: a machine without one, or one that refused.
    NoKeychain(String),
    /// Nobody is signed in: the keychain holds nothing for this platform.
    NotSignedIn,
    /// The platform no longer renews the sign-in — it expired, or was
    /// revoked: its own words. The keychain's entry is gone.
    Ended(String),
    /// The sign-in could not be renewed now — no network, the platform is
    /// down, another Limen is in the middle of it. It is still there.
    Unreachable(String),
}

impl std::fmt::Display for NoSession {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            NoSession::NoKeychain(why) => write!(
                f,
                "the sign-in made in Limen's window is kept in the system keychain, and there is \
                 no keychain here to read it from ({why})"
            ),
            NoSession::NotSignedIn => {
                write!(f, "nobody is signed in. Sign in in Limen's window first")
            }
            NoSession::Ended(said) => write!(
                f,
                "the platform no longer accepts the sign-in ({said}). Sign in again in Limen's window"
            ),
            NoSession::Unreachable(why) => write!(f, "the sign-in could not be renewed now: {why}"),
        }
    }
}

impl std::error::Error for NoSession {}

/// A sign-in to ask the website with: the access token, renewed when it is
/// about to expire or when the website refused it.
///
/// `limen-cli` has one [from the keychain](Session::from_keychain) — the
/// sign-in made in the window; it has none of its own. The token it gives
/// is for the website's `/workspaces…` and nothing else
/// (`limen_registry::website::member_as`).
pub struct Session {
    /// `None`: an API key is asked with, and no platform is.
    platform: Option<Platform>,
    tokens: Mutex<Option<Tokens>>,
    /// The API key asked with in place of a sign-in ([`api_key`]).
    key: Option<ApiKey>,
}

impl Session {
    /// The sign-in the keychain holds, with nothing in memory yet: the
    /// first token asked for is got by a refresh.
    pub fn from_keychain(platform: Platform) -> Self {
        Self {
            platform: Some(platform),
            tokens: Mutex::new(None),
            key: None,
        }
    }

    /// An API key of the platform in place of a sign-in: the keychain is
    /// never opened, the platform is never asked, and nothing is renewed.
    pub fn with_key(key: ApiKey) -> Self {
        Self {
            platform: None,
            tokens: Mutex::new(None),
            key: Some(key),
        }
    }

    /// Whether an API key is asked with, and not a sign-in.
    pub fn by_key(&self) -> bool {
        self.key.is_some()
    }

    /// A sign-in this Limen already has the tokens of.
    pub fn holding(platform: Platform, tokens: Tokens) -> Self {
        Self {
            platform: Some(platform),
            tokens: Mutex::new(Some(tokens)),
            key: None,
        }
    }

    /// The access token. With `fresh`, a new one whatever time the last has
    /// left: the website refused that one.
    ///
    /// A refresh is made in turn with every other Limen on this home, with
    /// the keychain's token as it is at that moment ([`renew`]).
    pub fn access(&self, fresh: bool) -> Result<String, NoSession> {
        // The key is what it is: never renewed, and the keychain is not
        // looked into.
        if let Some(key) = &self.key {
            return Ok(key.0.clone());
        }
        let Some(p) = &self.platform else {
            return Err(NoSession::NotSignedIn);
        };
        let mut held = self.tokens.lock().unwrap_or_else(|e| e.into_inner());
        if !fresh
            && let Some(t) = held.as_ref()
            && !t.expiring()
        {
            return Ok(t.access_token.clone());
        }
        let mine = held.as_ref().and_then(|t| t.refresh_token.clone());
        let _turn = turn().map_err(|e| NoSession::Unreachable(e.to_string()))?;
        // No keychain is only the end of it when nothing is in memory.
        if mine.is_none() {
            match kept(p) {
                Err(NoKeychain(why)) => return Err(NoSession::NoKeychain(why)),
                Ok(None) => return Err(NoSession::NotSignedIn),
                Ok(Some(_)) => {}
            }
        }
        match renew_in_turn(p, mine.as_deref()) {
            Ok(Some((t, _))) => {
                let token = t.access_token.clone();
                *held = Some(t);
                Ok(token)
            }
            Ok(None) => Err(NoSession::NotSignedIn),
            // Refused outright: it will never work again, here or in the
            // window. Erased with the turn still held.
            Err(e) if refused(&e) => {
                erase(p);
                *held = None;
                let said = e.downcast_ref::<PlatformSaid>().map(|s| s.said.clone());
                Err(NoSession::Ended(said.unwrap_or_default()))
            }
            Err(e) => Err(NoSession::Unreachable(format!("{e:#}"))),
        }
    }
}

impl From<NoSession> for limen_registry::MemberError {
    fn from(no: NoSession) -> Self {
        use limen_registry::{MemberError, WebError};
        match no {
            NoSession::NoKeychain(_) | NoSession::NotSignedIn => {
                MemberError::NotSignedIn(no.to_string())
            }
            NoSession::Ended(_) => MemberError::SignedOut,
            // Not the user's sign-in at fault: an outage, asked again later.
            NoSession::Unreachable(_) => MemberError::Web(WebError::Unavailable(no.to_string())),
        }
    }
}

impl limen_registry::SignedIn for Session {
    fn token(&self) -> Result<String, limen_registry::MemberError> {
        Ok(self.access(false)?)
    }

    fn renewed(&self) -> Result<String, limen_registry::MemberError> {
        if self.key.is_some() {
            return Err(limen_registry::MemberError::KeyRefused);
        }
        Ok(self.access(true)?)
    }

    /// The tokens are in memory, or the keychain holds the sign-in — or
    /// an API key is asked with, and the keychain is not looked into.
    fn signed_in(&self) -> bool {
        if self.key.is_some() {
            return true;
        }
        let held = self.tokens.lock().unwrap_or_else(|e| e.into_inner());
        held.is_some()
            || self
                .platform
                .as_ref()
                .is_some_and(|p| matches!(kept(p), Ok(Some(_))))
    }

    fn renews(&self) -> bool {
        self.key.is_none()
    }
}

/// The environment variable a personal API key of the platform is given
/// in, for a machine with no window and no keychain.
pub const API_KEY_VAR: &str = "LIMEN_TOKEN";

/// A personal API key of the platform (`apt_…`). It is held in memory
/// only, and has no way to be printed: not `Debug`, not `Display`.
#[derive(Clone)]
pub struct ApiKey(String);

impl ApiKey {
    /// `text` as a key: `apt_` and then letters and digits, as the
    /// platform makes them. The error never repeats what was given.
    pub fn parse(text: &str) -> Result<ApiKey, String> {
        let unset = format!(
            "Unset {API_KEY_VAR} to use the sign-in made in Limen's window. Nothing was asked \
             of the website, and the keychain was not opened"
        );
        if text.is_empty() {
            return Err(format!("{API_KEY_VAR} is set and is empty. {unset}"));
        }
        let body = text.strip_prefix("apt_").unwrap_or_default();
        let well_made =
            (32..=128).contains(&body.len()) && body.bytes().all(|b| b.is_ascii_alphanumeric());
        if !well_made {
            return Err(format!(
                "{API_KEY_VAR} is not an API key of the platform: a key is apt_ and then 32 to \
                 128 letters and digits, with nothing before or after it ({} characters were \
                 given). {unset}",
                text.chars().count()
            ));
        }
        Ok(ApiKey(text.to_string()))
    }
}

/// The API key this run asks with, once [`take_api_key`] found one.
static API_KEY: std::sync::OnceLock<ApiKey> = std::sync::OnceLock::new();

/// The API key this run of `limen-cli` asks with, if it was given one.
pub fn api_key() -> Option<ApiKey> {
    API_KEY.get().cloned()
}

/// Take the API key out of the environment, for this run to ask with:
/// `limen-cli`, first thing. From then on the variable is not in this
/// process's environment, so no module and no program Limen starts is
/// handed it. `Ok(false)`: none was given. Empty or malformed is an error
/// — never a silent fall back to the keychain — and it is removed all the
/// same.
///
/// # Safety
/// It changes the environment: called before any thread is started.
pub unsafe fn take_api_key() -> Result<bool, String> {
    let given = std::env::var_os(API_KEY_VAR);
    // SAFETY: the caller's — nothing else reads the environment yet.
    unsafe { std::env::remove_var(API_KEY_VAR) };
    let Some(given) = given else {
        return Ok(false);
    };
    let key = match given.to_str() {
        Some(text) => ApiKey::parse(text)?,
        None => ApiKey::parse("?")?,
    };
    let _ = API_KEY.set(key);
    Ok(true)
}

/// Remove the API key from the environment without using it: the window,
/// which signs in itself. What it starts is not handed the key.
///
/// # Safety
/// It changes the environment: called before any thread is started.
pub unsafe fn drop_api_key() {
    // SAFETY: the caller's.
    unsafe { std::env::remove_var(API_KEY_VAR) };
}
