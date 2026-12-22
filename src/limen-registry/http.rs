//! Every HTTP request this crate makes, in one place.
//!
//! Through `curl` rather than an HTTP+TLS stack of our own, and through here
//! rather than by each caller building its own command: what every request
//! carries, and how long it is waited for, is then said once.

use std::path::Path;
use std::process::Command;

use anyhow::{bail, Context, Result};
use limen_proto::NoConsole;

/// What a server answered: not only whether it did.
///
/// "No such release" and "ask again in an hour" are both failures to `curl -f`,
/// and they call for opposite things: the status is read.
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
    /// A token to send, when the server wants one.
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

const META: &[u8] = b"\n@@LIMEN_META@@ ";

/// An error body is small. One that is not is not an error body, and is not
/// read into memory.
const MAX_ERROR_BODY: u64 = 64 * 1024;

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
fn with_headers(cmd: &mut Command, accept: Option<&str>, token: Option<&str>) {
    cmd.args(["-H", "User-Agent: limen"]);
    if let Some(a) = accept {
        cmd.arg("-H").arg(format!("Accept: {a}"));
    }
    if let Some(t) = token {
        cmd.arg("-H").arg(format!("Authorization: Bearer {t}"));
    }
}
