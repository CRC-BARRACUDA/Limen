//! A GitHub that is not GitHub: a server on this machine answering the calls
//! the registry makes, with what a test puts there.
//!
//! One for the whole test binary — where GitHub is, is one setting for the
//! process — so every test works in a repository of its own name.

use std::collections::HashMap;
use std::io::{Read, Write};
use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock};

use limen_sign::{KeyStatus, Keyring, TrustedKey};

#[derive(Default)]
pub struct Fake {
    pub base: String,
    routes: Mutex<HashMap<String, (u16, Vec<u8>)>>,
    asked: Mutex<Vec<String>>,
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
        let head = String::from_utf8_lossy(&seen);
        let path = head.split_whitespace().nth(1).unwrap_or("/").to_string();
        self.asked.lock().unwrap().push(path.clone());
        let (status, body) = self
            .routes
            .lock()
            .unwrap()
            // As GitHub: `Owner/Repo` is `owner/repo`.
            .get(&path.to_lowercase())
            .cloned()
            .unwrap_or((404, br#"{"message":"Not Found"}"#.to_vec()));
        let _ = stream.write_all(
            format!("HTTP/1.1 {status} X\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", body.len()).as_bytes(),
        );
        let _ = stream.write_all(&body);
    }

    pub fn put(&self, path: &str, status: u16, body: impl Into<Vec<u8>>) {
        self.routes.lock().unwrap().insert(path.to_lowercase(), (status, body.into()));
    }

    /// What was asked for, of the paths that name `slug`.
    pub fn asked(&self, slug: &str) -> Vec<String> {
        self.asked.lock().unwrap().iter().filter(|p| p.contains(slug)).cloned().collect()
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

/// `dir` as GitHub archives a commit: one top directory, `owner-repo-<sha>`.
fn tarball(slug: &str, dir: &Path) -> Vec<u8> {
    let work = tmp("tar");
    let top = format!("{}-abc1234def", slug.replace('/', "-"));
    copy(dir, &work.join(&top));
    let out = std::process::Command::new("tar")
        .arg("-czf")
        .arg("-")
        .arg("-C")
        .arg(&work)
        .arg(&top)
        .output()
        .unwrap();
    assert!(out.status.success());
    let _ = std::fs::remove_dir_all(&work);
    out.stdout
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
