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

/// How a request is made, and what it says. It is never authenticated: a
/// request that carries the user's sign-in is [`ask_signed_in`]'s, and no
/// other can be given a token.
#[derive(Default)]
pub(crate) struct Ask<'a> {
    pub accept: Option<&'a str>,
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

/// A download that arrived and could not be written where it was to go:
/// this machine's trouble, not the server's.
#[derive(Debug)]
pub(crate) struct CannotWrite(pub String);

impl std::fmt::Display for CannotWrite {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for CannotWrite {}

const META: &[u8] = b"\n@@LIMEN_META@@ ";

/// An error body is small. One that is not is not an error body, and is not
/// read into memory.
const MAX_ERROR_BODY: u64 = 64 * 1024;

/// How long an answer kept in memory is waited for, in seconds.
static PATIENCE: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(60);

/// Wait this long for an answer, and no longer (`None`: a minute, as ever).
/// For tests, which cannot wait a minute for a server that says nothing.
#[doc(hidden)]
pub fn set_patience(seconds: Option<u64>) {
    PATIENCE.store(seconds.unwrap_or(60), std::sync::atomic::Ordering::Relaxed);
}

/// How many times an address may send a request on to another of its own.
const MAX_REDIRECTS: usize = 5;

/// The host an address names, in lower case: `limen.example` of
/// `https://user@Limen.example:8443/api`.
pub(crate) fn host_of(url: &str) -> String {
    let rest = url.split_once("://").map_or(url, |(_, rest)| rest);
    let authority = rest.split(['/', '?', '#']).next().unwrap_or("");
    let host = authority.rsplit_once('@').map_or(authority, |(_, h)| h);
    let host = match host.strip_prefix('[') {
        // `[::1]:8080`
        Some(v6) => v6.split(']').next().unwrap_or(""),
        None => host.split(':').next().unwrap_or(""),
    };
    host.to_lowercase()
}

/// An address's protocol, host and port — the port its protocol has when it
/// names none. `None`: not `http` or `https`, or a port that is not a number.
pub(crate) fn origin_of(url: &str) -> Option<(String, String, u16)> {
    let (scheme, rest) = url.split_once("://")?;
    let scheme = scheme.to_ascii_lowercase();
    let default = match scheme.as_str() {
        "http" => 80,
        "https" => 443,
        _ => return None,
    };
    let authority = rest.split(['/', '?', '#']).next().unwrap_or("");
    let host_port = authority.rsplit_once('@').map_or(authority, |(_, h)| h);
    let port = match host_port.strip_prefix('[') {
        Some(v6) => v6.split_once(']').map_or("", |(_, after)| after),
        None => host_port.split_once(':').map_or("", |(_, port)| port),
    };
    let port = match port.strip_prefix(':').unwrap_or(port) {
        "" => default,
        number => number.parse().ok()?,
    };
    let host = host_of(url);
    (!host.is_empty()).then_some((scheme, host, port))
}

/// Whether an answer from `from` may send the request on to `to`: only to
/// the same host, by `http` or `https`, on the same port — or from `http`
/// to `https`, each on its own port — and never from `https` to `http`.
/// The error says what `to` is instead.
pub(crate) fn may_follow(from: &str, to: &str) -> std::result::Result<(), String> {
    let asked = origin_of(from);
    let Some((scheme, host, port)) = origin_of(to) else {
        return Err(format!("another site ({})", host_of(to)));
    };
    let Some((from_scheme, from_host, from_port)) = asked else {
        return Err(format!("another site ({host})"));
    };
    if host != from_host {
        return Err(format!("another site ({host})"));
    }
    let upgraded = from_scheme == "http" && scheme == "https" && from_port == 80 && port == 443;
    if (scheme == from_scheme && port == from_port) || upgraded {
        return Ok(());
    }
    Err(format!(
        "another port or protocol of the site ({scheme}://{host}:{port})"
    ))
}

/// A GET whose answer is read whatever its status. An error is no answer at
/// all: curl could not run, reached nobody, or was not answered in time.
///
/// A redirect is followed only to the host that was asked, on the port and
/// by the protocol it was asked on — another path, or `http` to `https`
/// ([`may_follow`]). One that leads anywhere else is an error, and nothing
/// is asked there: what is asked for is asked of the website, and it is not
/// for an answer to send the request to GitHub, or to another service of
/// the same machine. The address is given to curl as it is written: braces
/// and brackets in it are not curl's to expand into other addresses.
pub(crate) fn ask(url: &str, how: Ask) -> Result<Response> {
    let mut at = url.to_string();
    for _ in 0..=MAX_REDIRECTS {
        let (answer, onward) = ask_once(&at, &how)?;
        let Some(onward) = onward.filter(|_| matches!(answer.status, 301 | 302 | 303 | 307 | 308))
        else {
            return Ok(answer);
        };
        if let Err(where_to) = may_follow(&at, &onward) {
            bail!(
                "{at} sends the request on to {where_to}, and Limen asks the website only: \
                 not followed"
            );
        }
        at = onward;
    }
    bail!("{url} sends the request on and on: given up after {MAX_REDIRECTS} redirects")
}

/// One request, and where its answer says to go instead, if it says so.
fn ask_once(url: &str, how: &Ask) -> Result<(Response, Option<String>)> {
    let mut cmd = Command::new("curl");
    // The address as it is written, with nothing in it expanded (`{a,b}`,
    // `[1-9]` are curl's way to ask several), and by http or https only.
    cmd.args(["-sS", "--globoff", "--proto", "=http,https"]);
    if how.impatient {
        cmd.args(["--connect-timeout", "10"]);
        match how.to_file {
            Some(_) => cmd.args(["--speed-limit", "1024", "--speed-time", "30"]),
            None => cmd.arg("--max-time").arg(
                PATIENCE
                    .load(std::sync::atomic::Ordering::Relaxed)
                    .to_string(),
            ),
        };
    }
    with_headers(&mut cmd, how.accept);
    if let Some(etag) = how.etag {
        cmd.arg("-H").arg(format!("If-None-Match: {etag}"));
    }
    if let Some(file) = how.to_file {
        let _ = std::fs::remove_file(file);
        cmd.arg("-o").arg(file);
    }
    // The status and two headers, after the body (`%header{}` is curl 7.84+;
    // an older curl echoes the template, which is read as no header).
    // And last, where a redirect leads: nothing in it is followed by curl.
    cmd.arg("-w")
        .arg("\n@@LIMEN_META@@ %{http_code} %header{retry-after}|%header{etag}|%{redirect_url}");
    let out = cmd
        .arg(url)
        .no_console()
        .output()
        .context("running curl (is it installed and on PATH?)")?;
    if !out.status.success() {
        if let Some(file) = how.to_file {
            let _ = std::fs::remove_file(file);
            // curl's "could not write what was received": the disk is
            // full, or the place cannot be written to. The server answered.
            if out.status.code() == Some(23) {
                return Err(CannotWrite(format!(
                    "{} could not be written ({}): is the disk full, or the folder read-only?",
                    file.display(),
                    String::from_utf8_lossy(&out.stderr).trim()
                ))
                .into());
            }
        }
        bail!("no answer from {url}: {}", String::from_utf8_lossy(&out.stderr).trim());
    }
    let (mut answer, onward) = answered(out.stdout, url)?;
    // What went to the file in place of what was asked for — an error's
    // body — is the answer's body, and the file is not left to be taken for
    // a download.
    if let Some(file) = how.to_file
        && !(200..300).contains(&answer.status)
    {
        if std::fs::metadata(file).is_ok_and(|m| m.len() <= MAX_ERROR_BODY) {
            answer.body = std::fs::read(file).unwrap_or_default();
        }
        let _ = std::fs::remove_file(file);
    }
    Ok((answer, onward))
}

/// What curl wrote, read as the answer and — last — where a redirect leads.
fn answered(stdout: Vec<u8>, url: &str) -> Result<(Response, Option<String>)> {
    let at = stdout
        .windows(META.len())
        .rposition(|w| w == META)
        .with_context(|| format!("no answer from {url}"))?;
    let meta = String::from_utf8_lossy(&stdout[at + META.len()..]).into_owned();
    let (status, headers) = meta.trim().split_once(' ').unwrap_or((meta.trim(), ""));
    let status: u16 = status.parse().with_context(|| format!("no answer from {url}"))?;
    let mut fields = headers.splitn(3, '|');
    let retry_after = fields.next().unwrap_or("");
    let etag = fields.next().unwrap_or("");
    let onward = fields
        .next()
        .map(str::trim)
        .filter(|to| to.contains("://"))
        .map(String::from);
    let retry_after = retry_after.trim().parse().ok();
    let etag = Some(etag.trim()).filter(|e| e.starts_with('"') || e.starts_with("W/")).map(String::from);
    let mut body = stdout;
    body.truncate(at);
    Ok((
        Response {
            status,
            body,
            retry_after,
            etag,
        },
        onward,
    ))
}

/// The headers every request carries: who we are and what we accept. Never
/// who the user is.
fn with_headers(cmd: &mut Command, accept: Option<&str>) {
    cmd.args(["-H", "User-Agent: limen"]);
    if let Some(a) = accept {
        cmd.arg("-H").arg(format!("Accept: {a}"));
    }
}

/// A curl config value: in double quotes, with `\` and `"` escaped.
fn quoted(value: &str) -> String {
    format!("\"{}\"", value.replace('\\', "\\\\").replace('"', "\\\""))
}

/// The one request that carries the user's sign-in: a GET of `url` with
/// `token` as its bearer, the answer read whatever its status.
///
/// The token is handed to curl on its standard input, never as an argument:
/// it is in no process list. And the request goes where it was sent and no
/// further: a redirect is not followed — not to another site, and not to
/// another address of this one — and is an error, so the token is never
/// sent on by what an answer says. Which addresses may be asked this way
/// is the caller's to keep narrow: the website's `/workspaces…` only.
pub(crate) fn ask_signed_in(url: &str, token: &str, to_file: Option<&Path>) -> Result<Response> {
    use std::io::Write;
    use std::process::Stdio;
    // One line of the config is one header: a token that is not one line
    // is not a token, and is not let write lines of its own.
    if token.is_empty() || token.chars().any(|c| c.is_control() || c == ' ') {
        bail!("the sign-in's token is not one a request can carry: nothing was asked");
    }
    let config = format!(
        "url = {}\nheader = \"User-Agent: limen\"\nheader = \"Accept: application/json\"\nheader = {}\n",
        quoted(url),
        quoted(&format!("Authorization: Bearer {token}"))
    );
    let mut cmd = Command::new("curl");
    cmd.args(["-sS", "--globoff", "--proto", "=http,https"])
        .args(["--connect-timeout", "10"]);
    // A file is given as long as it keeps coming; an answer, so long.
    match to_file {
        Some(file) => {
            let _ = std::fs::remove_file(file);
            cmd.args(["--speed-limit", "1024", "--speed-time", "30"])
                .arg("-o")
                .arg(file);
        }
        None => {
            cmd.arg("--max-time").arg(
                PATIENCE
                    .load(std::sync::atomic::Ordering::Relaxed)
                    .to_string(),
            );
        }
    }
    let mut child = cmd
        .arg("-w")
        .arg("\n@@LIMEN_META@@ %{http_code} %header{retry-after}|%header{etag}|%{redirect_url}")
        .args(["--config", "-"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .no_console()
        .spawn()
        .context("running curl (is it installed and on PATH?)")?;
    child
        .stdin
        .take()
        .context("curl's stdin")?
        .write_all(config.as_bytes())
        .context("handing curl its request")?;
    let out = child.wait_with_output().context("waiting for curl")?;
    if !out.status.success() {
        if let Some(file) = to_file {
            let _ = std::fs::remove_file(file);
            if out.status.code() == Some(23) {
                return Err(CannotWrite(format!(
                    "{} could not be written ({}): is the disk full, or the folder read-only?",
                    file.display(),
                    String::from_utf8_lossy(&out.stderr).trim()
                ))
                .into());
            }
        }
        bail!(
            "no answer from {url}: {}",
            String::from_utf8_lossy(&out.stderr).trim()
        );
    }
    let (mut answer, onward) = answered(out.stdout, url)?;
    // What went to the file in place of what was asked for — an error's
    // body — is the answer's body, and is not left to be taken for a
    // download.
    if let Some(file) = to_file
        && !(200..300).contains(&answer.status)
    {
        if std::fs::metadata(file).is_ok_and(|m| m.len() <= MAX_ERROR_BODY) {
            answer.body = std::fs::read(file).unwrap_or_default();
        }
        let _ = std::fs::remove_file(file);
    }
    if matches!(answer.status, 300..=399) && answer.status != 304 {
        bail!(
            "{url} sends the request on{}, and a request that carries the sign-in is never \
             sent on: not followed",
            onward
                .map(|to| format!(" to {}", host_of(&to)))
                .unwrap_or_default()
        );
    }
    Ok(answer)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_redirect_stays_on_the_host_the_port_and_the_protocol() {
        let site = "https://limen.example/api/v1/modules";
        // Another path of the same site, however the site is written.
        for to in [
            "https://limen.example/api/v1/elsewhere",
            "https://LIMEN.example:443/x",
            "https://user@limen.example/x",
        ] {
            assert_eq!(may_follow(site, to), Ok(()), "{to}");
        }
        // From http to https, each on its own port; and on one port.
        assert_eq!(
            may_follow("http://limen.example/a", "https://limen.example/a"),
            Ok(())
        );
        assert_eq!(
            may_follow("http://127.0.0.1:8080/a", "http://127.0.0.1:8080/b"),
            Ok(())
        );

        // Another host, in each way one can be written.
        for to in [
            "https://elsewhere.test/a/b",
            "https://limen.example.evil.test/x",
            "https://limen.example@evil.test/x",
            "https://evil.test/limen.example",
            "//evil.test/x",
            "https:///x",
        ] {
            let why = may_follow(site, to).unwrap_err();
            assert!(why.starts_with("another site"), "{to}: {why}");
        }
        // The same host, and not the service that was asked.
        for (from, to) in [
            (site, "http://limen.example/x"),
            (site, "https://limen.example:8443/x"),
            (site, "https://limen.example:22/x"),
            ("http://127.0.0.1:8080/a", "http://127.0.0.1:9090/a"),
            ("http://127.0.0.1:8080/a", "https://127.0.0.1:8080/a"),
            ("http://127.0.0.1:8080/a", "https://127.0.0.1/a"),
        ] {
            let why = may_follow(from, to).unwrap_err();
            assert!(why.starts_with("another port or protocol"), "{to}: {why}");
        }
        // Neither http nor https, and a port that is no number: nowhere.
        for to in [
            "gopher://limen.example/x",
            "file:///etc/passwd",
            "ftp://limen.example/x",
            "https://limen.example:{443/,1@evil.test:443/}",
            "https://limen.example:44a/x",
        ] {
            assert!(may_follow(site, to).is_err(), "{to}");
        }
    }
}
