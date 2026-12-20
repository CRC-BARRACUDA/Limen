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
    /// The seconds a `Retry-After` header asked for, when it gave a number.
    pub retry_after: Option<u64>,
    /// The answer's `ETag`, when it had one.
    pub etag: Option<String>,
}

/// How a request is made: who it is authenticated as, and what else it says.
#[derive(Default)]
pub(crate) struct Ask<'a> {
    pub accept: Option<&'a str>,
    /// A token to send. Each server gets its own or none: GitHub's is never
    /// sent anywhere else.
    pub token: Option<&'a str>,
    /// Send `If-None-Match`: a `304` then answers "what you have is current".
    pub etag: Option<&'a str>,
    /// Give up on a server that does not answer, so that a caller with
    /// somewhere else to go can go there: ten seconds to connect, and, for
    /// an answer kept in memory, a minute in all. A download is given up on
    /// when it stalls, not when it is merely long.
    pub impatient: bool,
    /// Write the body here instead of keeping it. An answer that is not a
    /// success is still read into `body`, and nothing is left here.
    pub to_file: Option<&'a Path>,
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

/// An error body is small. One that is not is not an error body, and is not
/// read into memory.
const MAX_ERROR_BODY: u64 = 64 * 1024;

/// A GET to GitHub whose answer is read whatever its status. An error is no
/// answer at all: curl could not run, or reached nobody.
pub(crate) fn request(accept: Option<&str>, url: &str) -> Result<Response> {
    ask(url, Ask { accept, token: token().as_deref(), ..Ask::default() })
}

/// A GET whose answer is read whatever its status. An error is no answer at
/// all: curl could not run, reached nobody, or was not answered in time.
pub(crate) fn ask(url: &str, how: Ask) -> Result<Response> {
    let mut cmd = Command::new("curl");
    cmd.args(["-sSL"]);
    if how.impatient {
        cmd.args(["--connect-timeout", "10"]);
        match how.to_file {
            Some(_) => cmd.args(["--speed-limit", "1024", "--speed-time", "30"]),
            None => cmd.args(["--max-time", "60"]),
        };
    }
    with_headers(&mut cmd, how.accept, how.token);
    if let Some(etag) = how.etag {
        cmd.arg("-H").arg(format!("If-None-Match: {etag}"));
    }
    if let Some(file) = how.to_file {
        let _ = std::fs::remove_file(file);
        cmd.arg("-o").arg(file);
    }
    // The status and two headers, after the body (`%header{}` is curl 7.84+;
    // an older curl echoes the template, which is read as no header).
    cmd.arg("-w").arg("\n@@LIMEN_META@@ %{http_code} %header{retry-after}|%header{etag}");
    let out = cmd
        .arg(url)
        .no_console()
        .output()
        .context("running curl (is it installed and on PATH?)")?;
    if !out.status.success() {
        if let Some(file) = how.to_file {
            let _ = std::fs::remove_file(file);
        }
        bail!("no answer from {url}: {}", String::from_utf8_lossy(&out.stderr).trim());
    }
    let at = out
        .stdout
        .windows(META.len())
        .rposition(|w| w == META)
        .with_context(|| format!("no answer from {url}"))?;
    let meta = String::from_utf8_lossy(&out.stdout[at + META.len()..]).into_owned();
    let (status, headers) = meta.trim().split_once(' ').unwrap_or((meta.trim(), ""));
    let status: u16 = status.parse().with_context(|| format!("no answer from {url}"))?;
    let (retry_after, etag) = headers.split_once('|').unwrap_or((headers, ""));
    let retry_after = retry_after.trim().parse().ok();
    let etag = Some(etag.trim()).filter(|e| e.starts_with('"') || e.starts_with("W/")).map(String::from);
    let mut body = out.stdout;
    body.truncate(at);
    // What went to the file in place of what was asked for — an error's
    // body — is the answer's body, and the file is not left to be taken for
    // a download.
    if let Some(file) = how.to_file
        && !(200..300).contains(&status)
    {
        if std::fs::metadata(file).is_ok_and(|m| m.len() <= MAX_ERROR_BODY) {
            body = std::fs::read(file).unwrap_or_default();
        }
        let _ = std::fs::remove_file(file);
    }
    Ok(Response { status, body, retry_after, etag })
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
