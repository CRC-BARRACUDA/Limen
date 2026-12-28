//! A website that is not the website: a server on this machine answering
//! the calls the registry makes, with what a test puts there.
//!
//! One for the whole test binary — where the website is, is one setting for
//! the process — so a test holds it while it uses it ([`site`]). Anything
//! asked of it that is not the website's API is on record too: nothing is.

// Shared by several test binaries, none of which uses all of it.
#![allow(dead_code)]

use std::collections::HashMap;
use std::io::{Read, Write};
use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock};

use limen_sign::{KeyStatus, Keyring, TrustedKey};

/// What the server says to one request.
#[derive(Clone, Default)]
pub struct Reply {
    pub status: u16,
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
    /// How long the server stops half way through the body.
    pub pause: std::time::Duration,
    /// Sent without a `Content-Length`.
    pub unsized_: bool,
}

impl Reply {
    pub fn new(status: u16, body: impl Into<Vec<u8>>) -> Self {
        Reply {
            status,
            headers: Vec::new(),
            body: body.into(),
            pause: std::time::Duration::ZERO,
            unsized_: false,
        }
    }

    /// The same answer, sent without saying how long it is: no
    /// `Content-Length`, and the connection closed when it is all sent.
    pub fn unsized_(mut self) -> Self {
        self.unsized_ = true;
        self
    }

    /// The same answer, sent slowly: half of it, then a wait of `ms`
    /// milliseconds, then the rest — a download that is under way for a while.
    pub fn slowly(mut self, ms: u64) -> Self {
        self.pause = std::time::Duration::from_millis(ms);
        self
    }

    pub fn header(mut self, name: &str, value: &str) -> Self {
        self.headers.push((name.into(), value.into()));
        self
    }
}

/// A native module's library as the website publishes it: its file name,
/// its bytes, and its signature when it has one.
pub type Library<'a> = (&'a str, Vec<u8>, Option<Vec<u8>>);

#[derive(Default)]
pub struct Fake {
    pub base: String,
    /// What each path answers, in turn: the last answer is then repeated.
    routes: Mutex<HashMap<String, Vec<Reply>>>,
    /// Every request: its path, and its headers as they were sent.
    asked: Mutex<Vec<(String, String)>>,
    /// What only a member is shown: a path's beginning, and the token of
    /// the one who is a member there (`*`: whoever is signed in).
    members: Mutex<Vec<(String, String)>>,
}

/// The team, as the website names the owner of its modules.
pub const TEAM: &str = r#"{"kind":"team","slug":"barracuda","name":"Barracuda"}"#;

/// The server, started on first use.
pub fn server() -> &'static Fake {
    static FAKE: OnceLock<&'static Fake> = OnceLock::new();
    FAKE.get_or_init(|| {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let fake: &'static Fake = Box::leak(Box::new(Fake {
            base: format!("http://{}", listener.local_addr().unwrap()),
            ..Fake::default()
        }));
        std::thread::spawn(move || {
            for stream in listener.incoming().flatten() {
                std::thread::spawn(move || fake.answer(stream));
            }
        });
        fake
    })
}

impl Fake {
    fn answer(&self, mut stream: std::net::TcpStream) {
        let mut seen = Vec::new();
        let mut buf = [0u8; 2048];
        while !seen.windows(4).any(|w| w == b"\r\n\r\n") {
            match stream.read(&mut buf) {
                Ok(0) | Err(_) => return,
                Ok(n) => seen.extend_from_slice(&buf[..n]),
            }
        }
        let head = String::from_utf8_lossy(&seen).into_owned();
        let path = head.split_whitespace().nth(1).unwrap_or("/").to_string();
        self.asked.lock().unwrap().push((path.clone(), head.clone()));
        // What only a member is shown: nobody without a token, and not
        // somebody with another's.
        let bearer = head
            .lines()
            .find_map(|l| l.strip_prefix("Authorization: Bearer "))
            .map(|t| t.trim().to_string());
        let guard = {
            let members = self.members.lock().unwrap();
            let lower = path.to_lowercase();
            // The closest rule: one workspace's over all workspaces'.
            members
                .iter()
                .filter(|(prefix, _)| lower.starts_with(prefix))
                .max_by_key(|(prefix, _)| prefix.len())
                .cloned()
        };
        let refused = match (&guard, &bearer) {
            (None, _) => None,
            (Some(_), None) => Some(
                Reply::new(
                    401,
                    r#"{"error":"unauthorized","error_description":"sign in"}"#,
                )
                .header("WWW-Authenticate", "Bearer"),
            ),
            (Some((_, token)), Some(sent)) if token == "*" || token == sent => None,
            (Some(_), Some(_)) => Some(Reply::new(
                404,
                r#"{"error":"workspace_not_found","error_description":"no such workspace"}"#,
            )),
        };
        let mut reply = if let Some(refused) = refused {
            refused
        } else {
            let mut routes = self.routes.lock().unwrap();
            match routes.get_mut(&path.to_lowercase()) {
                Some(turns) if turns.len() > 1 => turns.remove(0),
                Some(turns) => turns[0].clone(),
                None => Reply::new(404, r#"{"message":"Not Found","error":"not_found"}"#),
            }
        };
        // An answer with an ETag is not sent again to one who has it.
        let etag = reply.headers.iter().find(|(n, _)| n.eq_ignore_ascii_case("etag")).map(|(_, v)| v.clone());
        if let Some(etag) = etag
            && head.lines().any(|l| l.to_lowercase().starts_with("if-none-match:") && l.contains(&etag))
        {
            reply = Reply::new(304, "").header("ETag", &etag);
        }
        let headers: String = reply.headers.iter().map(|(n, v)| format!("{n}: {v}\r\n")).collect();
        let length = match reply.unsized_ {
            true => String::new(),
            false => format!("Content-Length: {}\r\n", reply.body.len()),
        };
        let _ = stream.write_all(
            format!(
                "HTTP/1.1 {} X\r\n{headers}{length}Connection: close\r\n\r\n",
                reply.status
            )
            .as_bytes(),
        );
        let (first, rest) = reply.body.split_at(reply.body.len() / 2);
        let _ = stream.write_all(first);
        if !reply.pause.is_zero() {
            let _ = stream.flush();
            std::thread::sleep(reply.pause);
        }
        let _ = stream.write_all(rest);
    }

    /// What is under `prefix` is shown to the one whose token is `token`
    /// only (`*`: to whoever is signed in): asked with no token it answers
    /// `401`, with another's `404 workspace_not_found` — as the website
    /// does for one who is not a member.
    pub fn members_only(&self, prefix: &str, token: &str) {
        let mut members = self.members.lock().unwrap();
        members.retain(|(p, _)| p != &prefix.to_lowercase());
        members.push((prefix.to_lowercase(), token.to_string()));
    }

    /// Nothing is for members only any more: what an earlier test of
    /// this process closed is open to anybody again.
    pub fn open_to_anybody(&self) {
        self.members.lock().unwrap().clear();
    }

    /// What a member of the workspace `id` is shown as the list of
    /// modules: these entries ([`entry`]), under `/site`.
    pub fn listed_in(&self, id: &str, entries: &[String]) {
        self.put(
            &format!("/site/api/v1/workspaces/{id}/modules"),
            200,
            format!(r#"{{"modules":[{}]}}"#, entries.join(",")),
        );
    }

    /// The versions taken back that anybody could have installed, as the
    /// website lists them now ([`revocation`]).
    pub fn revoked(&self, entries: &[String]) {
        self.put(
            "/site/api/v1/revocations",
            200,
            format!(r#"{{"revocations":[{}]}}"#, entries.join(",")),
        );
    }

    /// The versions taken back that the members of the workspace `id`
    /// could have installed.
    pub fn revoked_in(&self, id: &str, entries: &[String]) {
        self.put(
            &format!("/site/api/v1/workspaces/{id}/revocations"),
            200,
            format!(r#"{{"revocations":[{}]}}"#, entries.join(",")),
        );
    }

    /// [`Fake::publish_of`], on the member's routes of the workspace `id`:
    /// a version its members are shown, `visibility` `private` or
    /// `public`. It is also the latest there.
    #[allow(clippy::too_many_arguments)]
    pub fn publish_in(
        &self,
        id: &str,
        org: &Org,
        name: &str,
        version: &str,
        dir: &Path,
        signature: Option<&[u8]>,
        visibility: &str,
    ) {
        let source = archive(&format!("{name}-{version}"), dir);
        let module = format!("/site/api/v1/workspaces/{id}/modules/{}/{name}", org.slug);
        let at = format!("{module}/versions/{version}");
        let signed = signature
            .map(|s| format!(r#""{}""#, base64(s)))
            .unwrap_or("null".into());
        let document = format!(
            r#"{{"name":"{name}","owner":{},"repo":"","version":"{version}",
                "visibility":"{visibility}","commit":"0123456789abcdef",
                "signature":{signed},"source":{{"size":{},"sha256":"{}"}},"assets":[]}}"#,
            org.owner(),
            source.len(),
            sha256(&source),
        );
        self.put(&format!("{at}/source"), 200, source);
        self.put(&at, 200, document.clone());
        self.put(&format!("{module}/versions/latest"), 200, document);
    }

    pub fn put(&self, path: &str, status: u16, body: impl Into<Vec<u8>>) {
        self.say(path, vec![Reply::new(status, body)]);
    }

    /// `path` answers with these, one after the other; the last from then on.
    pub fn say(&self, path: &str, turns: Vec<Reply>) {
        self.routes.lock().unwrap().insert(path.to_lowercase(), turns);
    }

    /// Everything under `from` answers under `to` as well, as it is now:
    /// a corner of the website for one test, which the others do not
    /// change the rules of.
    pub fn mirror(&self, from: &str, to: &str) {
        let (from, to) = (from.to_lowercase(), to.to_lowercase());
        let mut routes = self.routes.lock().unwrap();
        let copied: Vec<(String, Vec<Reply>)> = routes
            .iter()
            .filter_map(|(path, turns)| {
                let rest = path.strip_prefix(&from)?;
                Some((format!("{to}{rest}"), turns.clone()))
            })
            .collect();
        routes.extend(copied);
    }

    /// What `path` answers now: its body, as text.
    pub fn document(&self, path: &str) -> String {
        let routes = self.routes.lock().unwrap();
        let reply = routes
            .get(&path.to_lowercase())
            .and_then(|turns| turns.first());
        String::from_utf8_lossy(&reply.expect("a route").body).into_owned()
    }

    /// What was asked for, of the paths that name `slug`.
    pub fn asked(&self, slug: &str) -> Vec<String> {
        self.asked.lock().unwrap().iter().filter(|(p, _)| p.contains(slug)).map(|(p, _)| p.clone()).collect()
    }

    /// The requests, headers and all, for the paths that name `slug`.
    pub fn requests(&self, slug: &str) -> Vec<String> {
        self.asked.lock().unwrap().iter().filter(|(p, _)| p.contains(slug)).map(|(_, h)| h.clone()).collect()
    }

    /// The website's catalogue lists these: name, repository, newest version.
    pub fn catalogue(&self, modules: &[(&str, &str, &str)]) {
        let modules: Vec<_> = modules.iter().map(|(n, r, v)| (*n, *r, *v, None)).collect();
        self.catalogue_for(&modules);
    }

    /// [`Fake::catalogue`], each module with the Limen its manifest asks
    /// for, if it asks.
    pub fn catalogue_for(&self, modules: &[(&str, &str, &str, Option<&str>)]) {
        let entries: Vec<String> = modules
            .iter()
            .map(|(name, repo, version, limen)| {
                let limen = limen
                    .map(|l| format!(r#""limen":"{l}","#))
                    .unwrap_or_default();
                format!(
                    r#"{{"name":"{name}","owner":{TEAM},"repo":"{repo}","version":"{version}",{limen}
                        "visibility":"public","language":"python"}}"#
                )
            })
            .collect();
        self.put("/site/api/v1/modules", 200, format!(r#"{{"modules":[{}]}}"#, entries.join(",")));
    }

    /// The website publishes `version` of module `name`: the tree in `dir`
    /// as its source, `signature` over its statement, and `libraries` — file
    /// name, bytes, signature — for this machine. It is also the latest.
    pub fn publish(
        &self,
        name: &str,
        repo: &str,
        version: &str,
        dir: &Path,
        signature: Option<&[u8]>,
        libraries: &[Library],
    ) {
        let source = archive(&format!("{name}-{version}"), dir);
        self.publish_as(name, repo, version, dir, signature, libraries, source);
    }

    /// [`Fake::publish`], with the archive that is handed out given as it
    /// is: `source`, whatever is in it. `dir` is only where the manifest's
    /// `limen` is read from.
    #[allow(clippy::too_many_arguments)]
    pub fn publish_as(
        &self,
        name: &str,
        repo: &str,
        version: &str,
        dir: &Path,
        signature: Option<&[u8]>,
        libraries: &[Library],
        source: Vec<u8>,
    ) {
        let at = format!("/site/api/v1/modules/barracuda/{name}/versions/{version}");
        let signed = |s: Option<&[u8]>| s.map(|s| format!(r#""{}""#, base64(s))).unwrap_or("null".into());
        let assets: Vec<String> = libraries
            .iter()
            .map(|(filename, bytes, sig)| {
                self.put(&format!("{at}/assets/{filename}"), 200, bytes.clone());
                format!(
                    r#"{{"os":"{}","arch":"{}","filename":"{filename}","size":{},"sha256":"{}","signature":{}}}"#,
                    std::env::consts::OS,
                    std::env::consts::ARCH,
                    bytes.len(),
                    sha256(bytes),
                    signed(sig.as_deref())
                )
            })
            .collect();
        // As the website does: `limen` of the manifest, as written.
        let limen = std::fs::read_to_string(dir.join("limen.toml"))
            .ok()
            .and_then(|manifest| {
                let line = manifest.lines().find(|l| l.starts_with("limen = "))?;
                Some(format!(r#""limen":"{}","#, line.split('"').nth(1)?))
            })
            .unwrap_or_default();
        let document = format!(
            r#"{{"name":"{name}","owner":{TEAM},"repo":"{repo}","version":"{version}",{limen}
                "visibility":"public","commit":"0123456789abcdef",
                "signature":{},"source":{{"size":{},"sha256":"{}"}},"assets":[{}]}}"#,
            signed(signature),
            source.len(),
            sha256(&source),
            assets.join(",")
        );
        self.put(&format!("{at}/source"), 200, source);
        self.put(&at, 200, document.clone());
        self.put(
            &format!("/site/api/v1/modules/barracuda/{name}/versions/latest"),
            200,
            document,
        );
    }

    /// The website publishes `version` of `<org>/<name>` as that
    /// organization's: the tree in `dir`, with `signature` as the one over
    /// its statement — whatever it is over, and by whomever. It is also
    /// the latest.
    pub fn publish_of(
        &self,
        org: &Org,
        name: &str,
        version: &str,
        dir: &Path,
        signature: Option<&[u8]>,
    ) {
        let source = archive(&format!("{name}-{version}"), dir);
        let at = format!(
            "/site/api/v1/modules/{}/{name}/versions/{version}",
            org.slug
        );
        let signed = signature
            .map(|s| format!(r#""{}""#, base64(s)))
            .unwrap_or("null".into());
        let document = format!(
            r#"{{"name":"{name}","owner":{},"repo":"","version":"{version}",
                "visibility":"public","commit":"0123456789abcdef",
                "signature":{signed},"source":{{"size":{},"sha256":"{}"}},"assets":[]}}"#,
            org.owner(),
            source.len(),
            sha256(&source),
        );
        self.put(&format!("{at}/source"), 200, source);
        self.put(&at, 200, document.clone());
        self.put(
            &format!("/site/api/v1/modules/{}/{name}/versions/latest", org.slug),
            200,
            document,
        );
    }

    /// The organization's list of signing keys, as the website has it now:
    /// each key with its state (`active`, `retired`, `compromised`).
    pub fn keys_of(&self, org: &Org, keys: &[(&limen_sign::testing::Signer, &str)]) {
        let listed: Vec<String> = keys
            .iter()
            .map(|(signer, state)| {
                serde_json::json!({
                    "fingerprint": signer.fingerprint, "key_user_id": format!("{} release key", org.slug),
                    "state": state, "armored": signer.armored, "added_at": "2026-12-01T10:00:00Z",
                })
                .to_string()
            })
            .collect();
        self.put(
            &format!("/site/api/v1/workspaces/{}/keys", org.id),
            200,
            format!(
                r#"{{"workspace_id":"{}","keys":[{}]}}"#,
                org.id,
                listed.join(",")
            ),
        );
    }

    /// [`Fake::publish`] for a module with no library, signed by the team
    /// ([`team_signed`]): a release as the website has them.
    pub fn release(&self, name: &str, repo: &str, version: &str, dir: &Path) {
        self.publish(name, repo, version, dir, Some(&team_signed(dir)), &[]);
    }

    /// The website's page of module `name`: these versions of it, oldest
    /// first, each with the Limen it asks for, if it asks.
    pub fn offers(&self, name: &str, versions: &[(&str, Option<&str>)]) {
        let listed: Vec<String> = versions
            .iter()
            .map(|(version, limen)| {
                let limen = limen
                    .map(|l| format!(r#","limen":"{l}""#))
                    .unwrap_or_default();
                format!(r#"{{"version":"{version}","platforms":[]{limen}}}"#)
            })
            .collect();
        let latest = versions
            .last()
            .map(|(v, _)| format!(r#""{v}""#))
            .unwrap_or("null".into());
        self.put(
            &format!("/site/api/v1/modules/barracuda/{name}"),
            200,
            format!(
                r#"{{"name":"{name}","owner":{TEAM},"repo":"","latest":{latest},"versions":[{}]}}"#,
                listed.join(",")
            ),
        );
    }

    /// [`Fake::offers`], of an organization's module as the members of
    /// the workspace `id` are shown it: these versions, oldest first.
    pub fn offers_in(&self, id: &str, org: &Org, name: &str, versions: &[&str]) {
        let listed: Vec<String> = versions
            .iter()
            .map(|version| format!(r#"{{"version":"{version}","platforms":[]}}"#))
            .collect();
        let latest = versions
            .last()
            .map(|v| format!(r#""{v}""#))
            .unwrap_or("null".into());
        self.put(
            &format!("/site/api/v1/workspaces/{id}/modules/{}/{name}", org.slug),
            200,
            format!(
                r#"{{"name":"{name}","owner":{},"repo":"","latest":{latest},"versions":[{}]}}"#,
                org.owner(),
                listed.join(",")
            ),
        );
    }

    /// The website's API root on this server: one corner of it a test, so
    /// that tests do not answer each other's questions. The registry asks
    /// one website at a time, so [`site`] is held while a test uses it.
    pub fn site_api(&self) -> String {
        format!("{}/site/api/v1", self.base)
    }
}

/// The website on this server, for one test at a time: the registry is
/// pointed at it for as long as what is returned is held.
pub fn site() -> (std::sync::MutexGuard<'static, ()>, &'static Fake) {
    static ONE_AT_A_TIME: Mutex<()> = Mutex::new(());
    let held = ONE_AT_A_TIME.lock().unwrap_or_else(|e| e.into_inner());
    let fake = server();
    limen_registry::set_website(Some(fake.site_api()));
    (held, fake)
}

/// `dir` as a `.tar.gz` with one top directory, `top`.
pub fn archive(top: &str, dir: &Path) -> Vec<u8> {
    let work = tmp("tar");
    copy(dir, &work.join(top));
    let out = std::process::Command::new("tar")
        .arg("-czf")
        .arg("-")
        .arg("-C")
        .arg(&work)
        .arg(top)
        .output()
        .unwrap();
    assert!(out.status.success());
    let _ = std::fs::remove_dir_all(&work);
    out.stdout
}

pub fn sha256(bytes: &[u8]) -> String {
    use sha2::{Digest, Sha256};
    format!("{:x}", Sha256::digest(bytes))
}

pub fn base64(bytes: &[u8]) -> String {
    const ABC: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::new();
    for chunk in bytes.chunks(3) {
        let n = chunk.iter().fold(0u32, |n, b| (n << 8) | u32::from(*b)) << (8 * (3 - chunk.len()));
        for i in 0..4 {
            if i <= chunk.len() {
                out.push(ABC[((n >> (18 - 6 * i)) & 63) as usize] as char);
            } else {
                out.push('=');
            }
        }
    }
    out
}

/// Copy the tree `from` to `to`, made if it is not there.
pub fn copy(from: &Path, to: &Path) {
    std::fs::create_dir_all(to).unwrap();
    for entry in std::fs::read_dir(from).unwrap().flatten() {
        let dest = to.join(entry.file_name());
        if entry.path().is_dir() {
            copy(&entry.path(), &dest);
        } else {
            std::fs::copy(entry.path(), dest).unwrap();
        }
    }
}

/// A new, empty directory of this test run's own.
pub fn tmp(tag: &str) -> PathBuf {
    static N: AtomicU64 = AtomicU64::new(0);
    let dir = std::env::temp_dir().join(format!(
        "limen-registry-{}-{tag}-{}",
        std::process::id(),
        N.fetch_add(1, Ordering::SeqCst)
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

/// A module's tree, written out: a manifest of `name` at `version`.
pub fn module(name: &str, version: &str) -> PathBuf {
    let dir = tmp("module");
    std::fs::write(
        dir.join("limen.toml"),
        format!("[module]\nname = \"{name}\"\nversion = \"{version}\"\nlanguage = \"python\"\nentry = \"main.py\"\n"),
    )
    .unwrap();
    std::fs::write(dir.join("main.py"), "# stub\n").unwrap();
    dir
}

pub fn fixture(name: &str) -> PathBuf {
    PathBuf::from(format!("{}/tests/fixtures/{name}", env!("CARGO_MANIFEST_DIR")))
}

/// Trusting the throwaway key the fixtures were signed with, as "test team".
pub fn test_keys() -> Arc<Keyring> {
    let text = |n: &str| -> &'static str { Box::leak(std::fs::read_to_string(fixture(n)).unwrap().into_boxed_str()) };
    Arc::new(
        Keyring::from_keys(&[
            TrustedKey {
                name: "test team",
                fingerprint: text("fingerprint.txt").trim(),
                armored: text("key.asc"),
                status: KeyStatus::Active,
            },
            // And the key the tests sign with themselves.
            team().trusted("test team"),
        ])
        .unwrap(),
    )
}

/// Trusting only the key the tests sign with ([`team`]): for a test in
/// another crate, which has no fixtures.
pub fn team_keys() -> Arc<Keyring> {
    Arc::new(Keyring::from_keys(&[team().trusted("test team")]).unwrap())
}

/// The key that stands for the team's where a test signs what it made:
/// made in memory, new in each run, and trusted by [`test_keys`].
pub fn team() -> &'static limen_sign::testing::Signer {
    static KEY: OnceLock<limen_sign::testing::Signer> = OnceLock::new();
    KEY.get_or_init(|| limen_sign::testing::Signer::new("test team"))
}

/// A key nobody trusts.
pub fn stranger() -> &'static limen_sign::testing::Signer {
    static KEY: OnceLock<limen_sign::testing::Signer> = OnceLock::new();
    KEY.get_or_init(|| limen_sign::testing::Signer::new("a stranger"))
}

/// A module as a list of the website's has it: `owner` as the website
/// names it ([`TEAM`], [`Org::owner`]), `visibility` `public` or `private`.
pub fn entry(owner: &str, name: &str, version: &str, visibility: &str) -> String {
    format!(
        r#"{{"name":"{name}","owner":{owner},"repo":"","version":"{version}",
            "visibility":"{visibility}","language":"python"}}"#
    )
}

/// A version taken back, as a list of them has it: `reason` `revoked` —
/// by the platform, with its `note` — or `key_compromised`, by its
/// publisher.
pub fn revocation(owner: &str, name: &str, version: &str, reason: &str, note: &str) -> String {
    let by = match reason {
        "revoked" => "platform",
        _ => "publisher",
    };
    let note = match note {
        "" => String::new(),
        note => format!(r#""note":{},"#, serde_json::json!(note)),
    };
    format!(
        r#"{{"name":"{name}","owner":{owner},"version":"{version}","by":"{by}",
            "reason":"{reason}",{note}"at":"2026-12-28T10:00:00Z"}}"#
    )
}

/// Somebody signed in, with this token and no other.
pub struct Bearer(pub &'static str);

impl limen_registry::SignedIn for Bearer {
    fn token(&self) -> Result<String, limen_registry::MemberError> {
        Ok(self.0.to_string())
    }
    fn renewed(&self) -> Result<String, limen_registry::MemberError> {
        Ok(self.0.to_string())
    }
}

/// An organization, as the website knows it.
pub struct Org {
    pub id: String,
    pub slug: String,
    pub name: String,
}

impl Org {
    pub fn new(slug: &str, name: &str) -> Org {
        Org {
            id: format!("id-of-{slug}"),
            slug: slug.into(),
            name: name.into(),
        }
    }

    /// As the website names it as an owner.
    pub fn owner(&self) -> String {
        serde_json::json!({"kind": "workspace", "id": self.id, "slug": self.slug, "name": self.name})
            .to_string()
    }
}

/// `signer`'s signature over the statement of the module in `dir` as
/// `slug`'s: the line that names the organization.
pub fn signed_as(signer: &limen_sign::testing::Signer, slug: &str, dir: &Path) -> Vec<u8> {
    let manifest = limen_proto::Manifest::from_dir(dir).unwrap();
    let statement = limen_registry::statement_of(
        slug,
        &manifest.module.name,
        &manifest.module.version,
        &limen_registry::digest_dir(dir).unwrap(),
    )
    .unwrap();
    signer.sign(statement.as_bytes())
}

/// `signer`'s signature over the statement of the module in `dir` in the
/// team's form: the line that names no owner.
pub fn signed_as_the_team(signer: &limen_sign::testing::Signer, dir: &Path) -> Vec<u8> {
    let manifest = limen_proto::Manifest::from_dir(dir).unwrap();
    let statement = limen_registry::statement(
        &manifest.module.name,
        &manifest.module.version,
        &limen_registry::digest_dir(dir).unwrap(),
    );
    signer.sign(statement.as_bytes())
}

/// The team's signature over the statement of the module in `dir`, as it
/// is: its name and version from its manifest, and the digest of its files.
pub fn team_signed(dir: &Path) -> Vec<u8> {
    let manifest = limen_proto::Manifest::from_dir(dir).unwrap();
    let statement = limen_registry::statement(
        &manifest.module.name,
        &manifest.module.version,
        &limen_registry::digest_dir(dir).unwrap(),
    );
    team().sign(statement.as_bytes())
}

/// The lockfile as Limen 0.36.0 keeps it: its own types, copied from its
/// `lockfile.rs` field for field, so that what it can and cannot read is
/// asked of its shape and not of ours.
pub mod before {
    use serde::{Deserialize, Serialize};

    /// One installed module, pinned.
    #[derive(Debug, Clone, Serialize, Deserialize)]
    pub struct LockEntry {
        pub name: String,
        pub version: String,
        /// `git` or `path`.
        pub source: String,
        /// Repo (for git) or path (for local) — enough to re-fetch on update.
        pub reference: String,
        /// `sha256:<hex>` of the installed tree.
        pub digest: String,
        #[serde(default)]
        pub branch: String,
        #[serde(default)]
        pub commit: String,
        #[serde(default, skip_serializing_if = "String::is_empty")]
        pub signed_by: String,
    }

    /// The whole lockfile.
    #[derive(Debug, Clone, Default, Serialize, Deserialize)]
    pub struct Lockfile {
        #[serde(default)]
        pub version: u32,
        #[serde(default, rename = "module")]
        pub modules: Vec<LockEntry>,
    }

    /// An entry as 0.36.0 makes one.
    pub fn entry(
        name: &str,
        version: &str,
        source: &str,
        reference: &str,
        digest: &str,
        signed_by: &str,
    ) -> LockEntry {
        let git = source == "git";
        LockEntry {
            name: name.into(),
            version: version.into(),
            source: source.into(),
            reference: reference.into(),
            digest: digest.into(),
            branch: if git {
                format!("v{version}")
            } else {
                String::new()
            },
            commit: if git { "abc1234".into() } else { String::new() },
            signed_by: signed_by.into(),
        }
    }

    /// The file 0.36.0 writes for these entries: `version = 1`, sorted by
    /// name, as its `save` does — spelled out, so that a test binary needs
    /// no TOML writer for it.
    pub fn text(entries: &[LockEntry]) -> String {
        let mut sorted = entries.to_vec();
        sorted.sort_by(|a, b| a.name.cmp(&b.name));
        let mut text = String::from("version = 1\n");
        for e in sorted {
            text += &format!(
                "\n[[module]]\nname = {:?}\nversion = {:?}\nsource = {:?}\nreference = {:?}\ndigest = {:?}\nbranch = {:?}\ncommit = {:?}\n",
                e.name, e.version, e.source, e.reference, e.digest, e.branch, e.commit
            );
            if !e.signed_by.is_empty() {
                text += &format!("signed_by = {:?}\n", e.signed_by);
            }
        }
        text
    }
}
