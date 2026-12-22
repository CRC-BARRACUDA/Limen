//! A GitHub that is not GitHub: a server on this machine answering the calls
//! the registry makes, with what a test puts there.
//!
//! One for the whole test binary — where GitHub is, is one setting for the
//! process — so every test works in a repository of its own name.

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
}

impl Reply {
    pub fn new(status: u16, body: impl Into<Vec<u8>>) -> Self {
        Reply { status, headers: Vec::new(), body: body.into() }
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
}

/// The server, started on first use, with the registry pointed at it.
pub fn github() -> &'static Fake {
    static FAKE: OnceLock<&'static Fake> = OnceLock::new();
    FAKE.get_or_init(|| {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let fake: &'static Fake = Box::leak(Box::new(Fake {
            base: format!("http://{}", listener.local_addr().unwrap()),
            ..Fake::default()
        }));
        limen_registry::set_github_base(Some(fake.base.clone()));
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
        let mut reply = {
            let mut routes = self.routes.lock().unwrap();
            // As GitHub: `Owner/Repo` is `owner/repo`.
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
        let _ = stream.write_all(
            format!(
                "HTTP/1.1 {} X\r\n{headers}Content-Length: {}\r\nConnection: close\r\n\r\n",
                reply.status,
                reply.body.len()
            )
            .as_bytes(),
        );
        let _ = stream.write_all(&reply.body);
    }

    pub fn put(&self, path: &str, status: u16, body: impl Into<Vec<u8>>) {
        self.say(path, vec![Reply::new(status, body)]);
    }

    /// `path` answers with these, one after the other; the last from then on.
    pub fn say(&self, path: &str, turns: Vec<Reply>) {
        self.routes.lock().unwrap().insert(path.to_lowercase(), turns);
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
        let entries: Vec<String> = modules
            .iter()
            .map(|(name, repo, version)| {
                format!(
                    r#"{{"name":"{name}","owner":{{"kind":"team"}},"repo":"{repo}","version":"{version}",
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
        let at = format!("/site/api/v1/modules/{name}/versions/{version}");
        let source = archive(&format!("{name}-{version}"), dir);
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
        let document = format!(
            r#"{{"name":"{name}","owner":{{"kind":"team"}},"repo":"{repo}","version":"{version}",
                "visibility":"public","commit":"0123456789abcdef",
                "signature":{},"source":{{"size":{},"sha256":"{}"}},"assets":[{}]}}"#,
            signed(signature),
            source.len(),
            sha256(&source),
            assets.join(",")
        );
        self.put(&format!("{at}/source"), 200, source);
        self.put(&at, 200, document.clone());
        self.put(&format!("/site/api/v1/modules/{name}/versions/latest"), 200, document);
    }

    /// The website's API root on this server: one corner of it a test, so
    /// that tests do not answer each other's questions. The registry asks
    /// one website at a time, so [`site`] is held while a test uses it.
    pub fn site_api(&self) -> String {
        format!("{}/site/api/v1", self.base)
    }

    /// The repository's latest release is `tag`.
    pub fn latest(&self, slug: &str, tag: &str) {
        self.put(&format!("/api/repos/{slug}/releases/latest"), 200, format!(r#"{{"tag_name":"{tag}","assets":[]}}"#));
    }

    /// The tree in `dir` is what `slug` holds at `reference`: a tag, a branch.
    pub fn source(&self, slug: &str, reference: &str, dir: &Path) {
        self.put(&format!("/api/repos/{slug}/tarball/{reference}"), 200, tarball(slug, dir));
    }

    /// A release `tag` of `slug`: the tree in `dir` as its source, and
    /// `files` — name and bytes — attached to it.
    pub fn release(&self, slug: &str, tag: &str, dir: &Path, files: &[(&str, Vec<u8>)]) {
        self.source(slug, tag, dir);
        let assets: Vec<String> = files
            .iter()
            .map(|(name, bytes)| {
                let path = format!("/files/{slug}/{tag}/{name}");
                self.put(&path, 200, bytes.clone());
                format!(r#"{{"name":"{name}","browser_download_url":"{}{path}"}}"#, self.base)
            })
            .collect();
        self.put(
            &format!("/api/repos/{slug}/releases/tags/{tag}"),
            200,
            format!(r#"{{"tag_name":"{tag}","assets":[{}]}}"#, assets.join(",")),
        );
    }

    /// The manifest of the tree in `dir` is what `slug` holds at `reference`,
    /// read as a single file.
    pub fn manifest(&self, slug: &str, reference: &str, dir: &Path) {
        self.put(&format!("/raw/{slug}/{reference}/limen.toml"), 200, std::fs::read(dir.join("limen.toml")).unwrap());
    }

    /// The tip of the repository's default branch, `main`, is the tree in `dir`.
    pub fn branch(&self, slug: &str, dir: &Path) {
        self.put(&format!("/api/repos/{slug}"), 200, r#"{"default_branch":"main"}"#);
        self.put(&format!("/api/repos/{slug}/tarball"), 200, tarball(slug, dir));
    }
}

/// The website on this server, for one test at a time: the registry is
/// pointed at it for as long as what is returned is held.
pub fn site() -> (std::sync::MutexGuard<'static, ()>, &'static Fake) {
    static ONE_AT_A_TIME: Mutex<()> = Mutex::new(());
    let held = ONE_AT_A_TIME.lock().unwrap_or_else(|e| e.into_inner());
    let fake = github();
    limen_registry::set_website(Some(fake.site_api()));
    limen_registry::choice::forget();
    limen_registry::choice::set_stay(limen_registry::choice::STAY);
    (held, fake)
}

/// `dir` as GitHub archives a commit: one top directory, `owner-repo-<sha>`.
fn tarball(slug: &str, dir: &Path) -> Vec<u8> {
    archive(&format!("{}-abc1234def", slug.replace('/', "-")), dir)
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

fn copy(from: &Path, to: &Path) {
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
        Keyring::from_keys(&[TrustedKey {
            name: "test team",
            fingerprint: text("fingerprint.txt").trim(),
            armored: text("key.asc"),
            status: KeyStatus::Active,
        }])
        .unwrap(),
    )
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
