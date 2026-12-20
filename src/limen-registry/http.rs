//! Every HTTP request this crate makes, in one place.
//!
//! Through `curl` rather than an HTTP+TLS stack of our own, and through here
//! rather than by each caller building its own command. That is not tidiness:
//! the token that raises GitHub's rate limit from 60 requests an hour to 5,000
//! — and that is the difference between reaching a private repository and not —
//! was attached by one of the four call sites and forgotten by the other three.
//! A request built anywhere else is a request that quietly goes out
//! unauthenticated.

use std::path::Path;
use std::process::{Command, Output};
use std::sync::RwLock;

use anyhow::{bail, Context, Result};
use limen_proto::NoConsole;

/// An optional GitHub token applied to every request when set — raising the rate
/// limit from 60/hour (unauthenticated, per IP) to 5,000/hour, and making
/// private repositories reachable at all. Set from Developer mode; `None` is the
/// unauthenticated default.
static TOKEN: RwLock<Option<String>> = RwLock::new(None);

/// Set (or clear) the token. A blank token clears it.
pub fn set_token(token: Option<String>) {
    let cleaned = token.map(|t| t.trim().to_string()).filter(|t| !t.is_empty());
    *TOKEN.write().unwrap() = cleaned;
}

/// The token in force, if any.
pub(crate) fn token() -> Option<String> {
    TOKEN.read().ok().and_then(|t| t.clone())
}

/// Where GitHub is, when not at its own address: a test puts a server of its
/// own there. `None` — always, outside tests — is GitHub.
static GITHUB: RwLock<Option<String>> = RwLock::new(None);

/// Send what is meant for GitHub to `base` instead: its API under `/api`, a
/// repository's raw files under `/raw`. For tests.
#[doc(hidden)]
pub fn set_github_base(base: Option<String>) {
    *GITHUB.write().unwrap() = base.map(|b| b.trim_end_matches('/').to_string());
}

/// The address of a GitHub API call: `path` begins with `/`.
pub(crate) fn api(path: &str) -> String {
    match GITHUB.read().ok().and_then(|b| b.clone()) {
        Some(base) => format!("{base}/api{path}"),
        None => format!("https://api.github.com{path}"),
    }
}

/// The address of a file as a repository holds it: `path` begins with `/`.
pub(crate) fn raw(path: &str) -> String {
    match GITHUB.read().ok().and_then(|b| b.clone()) {
        Some(base) => format!("{base}/raw{path}"),
        None => format!("https://raw.githubusercontent.com{path}"),
    }
}

/// What a server answered: not only whether it did.
///
/// "No such release" and "ask again in an hour" are both failures to `curl -f`,
/// and they call for opposite things. A caller that has to tell them apart
/// asks through [`request`] and reads the status.
pub(crate) struct Response {
    pub status: u16,
    pub body: Vec<u8>,
}

impl Response {
    /// The `message` of a GitHub error body, or the status alone.
    pub(crate) fn github_error(&self) -> String {
        serde_json::from_slice::<serde_json::Value>(&self.body)
            .ok()
            .and_then(|v| v.get("message").and_then(|m| m.as_str()).map(String::from))
            .map(|m| format!("GitHub: {m} (HTTP {})", self.status))
            .unwrap_or_else(|| format!("GitHub answered HTTP {}", self.status))
    }
}

const META: &[u8] = b"\n@@LIMEN_META@@ ";

/// A GET whose answer is read whatever its status. An error is no answer at
/// all: curl could not run, or reached nobody.
pub(crate) fn request(accept: Option<&str>, url: &str) -> Result<Response> {
    let mut cmd = Command::new("curl");
    cmd.args(["-sSL"]);
    with_headers(&mut cmd, accept, token().as_deref());
    // The status, after the body.
    cmd.arg("-w").arg("\n@@LIMEN_META@@ %{http_code}");
    let out = cmd
        .arg(url)
        .no_console()
        .output()
        .context("running curl (is it installed and on PATH?)")?;
    if !out.status.success() {
        bail!("no answer from {url}: {}", String::from_utf8_lossy(&out.stderr).trim());
    }
    let at = out
        .stdout
        .windows(META.len())
        .rposition(|w| w == META)
        .with_context(|| format!("no answer from {url}"))?;
    let meta = String::from_utf8_lossy(&out.stdout[at + META.len()..]).into_owned();
    let status = meta.trim().parse().with_context(|| format!("no answer from {url}"))?;
    let mut body = out.stdout;
    body.truncate(at);
    Ok(Response { status, body })
}

/// The headers every request carries: who we are, what we accept, and who we
/// are authenticated as.
pub(crate) fn with_headers(cmd: &mut Command, accept: Option<&str>, token: Option<&str>) {
    cmd.args(["-H", "User-Agent: limen"]);
    if let Some(a) = accept {
        cmd.arg("-H").arg(format!("Accept: {a}"));
    }
    if let Some(t) = token {
        cmd.arg("-H").arg(format!("Authorization: Bearer {t}"));
    }
}

/// A GET, returning curl's raw output.
pub(crate) fn get(flags: &[&str], accept: Option<&str>, url: &str) -> std::io::Result<Output> {
    let mut cmd = Command::new("curl");
    cmd.args(flags);
    with_headers(&mut cmd, accept, token().as_deref());
    cmd.arg(url).no_console().output()
}

/// Download a URL to a file, removing a partial file if it fails.
///
/// A half-written file left behind is worse than none: the next run finds it and
/// takes it for a complete download.
pub(crate) fn download(url: &str, dest: &Path) -> Result<()> {
    let mut cmd = Command::new("curl");
    cmd.args(["-fsSL"]);
    with_headers(&mut cmd, None, token().as_deref());
    let status = cmd
        .arg("-o")
        .arg(dest)
        .arg(url)
        .no_console()
        .status()
        .context("running curl (is it installed and on PATH?)")?;
    if !status.success() {
        let _ = std::fs::remove_file(dest);
        bail!("download failed: {url}");
    }
    Ok(())
}
