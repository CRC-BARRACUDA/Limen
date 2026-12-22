//! Where a module comes from, and how to fetch it.
//!
//! A [`SourceSpec`] is either a GitHub repo or a local path (copied). Local
//! paths make the resolver fully testable offline.
//!
//! GitHub repos are fetched as a **source tarball** over `curl` + `tar` — the
//! same tools the app self-update already uses — so installing and updating
//! modules needs **no `git` on the machine**. A non-GitHub git URL (e.g. a
//! private SSH remote) falls back to `git clone` when git is available.

use std::path::{Path, PathBuf};
use std::process::Command;

use anyhow::{bail, Context, Result};
use limen_proto::{DepSpec, NoConsole};

use crate::util::copy_tree;

/// A resolved location for one module.
#[derive(Debug, Clone)]
pub enum SourceSpec {
    /// A GitHub repository (`owner/repo`, or a full URL) at an optional
    /// version (git tag/branch).
    Git {
        repo: String,
        version: Option<String>,
    },
    /// A local directory (dev installs and offline tests).
    Path { path: PathBuf },
    /// A module of the Limen website's catalogue, by its name. It has no
    /// other address: its files are asked of the website, which is the only
    /// place they come from.
    Website { name: String },
}

impl SourceSpec {
    /// Parse a user-supplied ref: an existing/`./`/`/`/`file:` path becomes
    /// [`SourceSpec::Path`], otherwise it's a git `owner/repo[@version]`.
    pub fn parse_ref(input: &str) -> Self {
        if let Some(rest) = input.strip_prefix("file:") {
            return SourceSpec::Path { path: PathBuf::from(rest) };
        }
        if looks_like_path(input) || Path::new(input).exists() {
            return SourceSpec::Path { path: PathBuf::from(input) };
        }
        match input.split_once('@') {
            Some((repo, version)) => SourceSpec::Git {
                repo: repo.to_string(),
                version: Some(version.to_string()),
            },
            None => SourceSpec::Git {
                repo: input.to_string(),
                version: None,
            },
        }
    }

    /// Interpret a manifest `[dependencies]` entry, resolving any relative
    /// `path` against the depending module's directory (`base_dir`).
    pub fn from_dep(dep: &DepSpec, base_dir: &Path) -> Result<Self> {
        match dep {
            DepSpec::Short(s) => Ok(Self::parse_ref(s)),
            DepSpec::Detailed(d) => {
                if let Some(path) = &d.path {
                    let p = PathBuf::from(path);
                    let resolved = if p.is_absolute() { p } else { base_dir.join(p) };
                    Ok(SourceSpec::Path { path: resolved })
                } else if let Some(repo) = &d.repo {
                    Ok(SourceSpec::Git {
                        repo: repo.clone(),
                        version: d.version.clone(),
                    })
                } else {
                    bail!("dependency must set either `repo` or `path`")
                }
            }
        }
    }

    /// Short source-kind tag stored in the lockfile.
    pub fn kind(&self) -> &'static str {
        match self {
            SourceSpec::Git { .. } => "git",
            SourceSpec::Path { .. } => "path",
            SourceSpec::Website { .. } => "website",
        }
    }

    /// Where it is from, as the lockfile keeps it: the repository, the
    /// path, or — the website's — the module's name.
    pub fn reference(&self) -> String {
        match self {
            SourceSpec::Git { repo, .. } => repo.clone(),
            SourceSpec::Path { path } => path.to_string_lossy().into_owned(),
            SourceSpec::Website { name } => name.clone(),
        }
    }

    /// A human-readable description for logs.
    pub fn describe(&self) -> String {
        match self {
            SourceSpec::Git { repo, version: Some(v) } => format!("git {repo}@{v}"),
            SourceSpec::Git { repo, version: None } => format!("git {repo}"),
            SourceSpec::Path { path } => format!("path {}", path.display()),
            SourceSpec::Website { name } => format!("{name} from the website"),
        }
    }

    /// Where an **update** of a lockfile's entry is fetched from. No version
    /// is named: the newest is what an update is for.
    pub fn from_lock_latest(entry: &crate::lockfile::LockEntry) -> Self {
        match entry.source.as_str() {
            crate::lockfile::PATH => SourceSpec::Path {
                path: PathBuf::from(&entry.path),
            },
            crate::lockfile::GIT => SourceSpec::Git {
                repo: entry.repo.clone(),
                version: None,
            },
            _ => SourceSpec::Website {
                name: entry.name.clone(),
            },
        }
    }

    /// Fetch this source into `dest` (which must not already exist).
    pub fn fetch(&self, dest: &Path) -> Result<GitMeta> {
        match self {
            // The registry asks the website itself: it needs what the
            // website says of the version, not only its files.
            SourceSpec::Website { name } => {
                bail!("{name} is fetched from the website, by the registry")
            }
            SourceSpec::Path { path } => {
                if !path.is_dir() {
                    bail!("local module path {} is not a directory", path.display());
                }
                copy_tree(path, dest)
                    .with_context(|| format!("copying module from {}", path.display()))?;
                Ok(GitMeta::default())
            }
            SourceSpec::Git { repo, version } => match github_slug(repo) {
                // A GitHub repo: fetch its source tarball (no git needed).
                Some(slug) => fetch_tarball(&slug, version.as_deref(), dest),
                // Some other git remote (private SSH, self-hosted): fall back to git.
                None => clone_git(repo, version.as_deref(), dest),
            },
        }
    }
}

/// Whether a reference is written as a path — whether or not anything is
/// there. `.\module` and `C:\work\module` are paths as `./module` is: one
/// that is mistyped is a directory that is not there, and is told so, and is
/// not looked for anywhere else under that name.
fn looks_like_path(input: &str) -> bool {
    let drive = {
        let b = input.as_bytes();
        b.len() >= 2 && b[0].is_ascii_alphabetic() && b[1] == b':'
    };
    input.starts_with("./") || input.starts_with("../") || input.starts_with('/') || input.contains('\\') || drive
}

/// A reference that is a module's name in the website's catalogue — `sysinfo`,
/// `sysinfo@0.2.0` — and the version asked for, if one was.
///
/// What is not a path and not a repository: no `/`, so it is neither
/// `owner/repo` nor a URL. A directory of that name comes first, as it always
/// has — a local path has always meant "mine" — which is why this is asked
/// only of what is not on the disk.
pub(crate) fn catalogue_name(input: &str) -> Option<(&str, Option<&str>)> {
    if input.starts_with("file:") || looks_like_path(input) || input.contains('/') || input.starts_with("git@") {
        return None;
    }
    let (name, version) = match input.split_once('@') {
        Some((name, version)) => (name, Some(version)),
        None => (input, None),
    };
    (!name.is_empty() && !Path::new(input).exists()).then_some((name, version))
}

/// Git revision a module was installed from.
#[derive(Debug, Clone, Default)]
pub struct GitMeta {
    pub branch: String,
    pub commit: String,
}

/// The `owner/repo` slug if `repo` points at GitHub (shorthand or a github.com
/// URL), else `None` — meaning "not a GitHub repo, use plain git".
pub(crate) fn github_slug(repo: &str) -> Option<String> {
    let slug = if let Some(rest) = repo
        .strip_prefix("https://github.com/")
        .or_else(|| repo.strip_prefix("http://github.com/"))
        .or_else(|| repo.strip_prefix("git@github.com:"))
    {
        rest
    } else if repo.contains("://") || repo.ends_with(".git") {
        // Some other remote (GitLab, self-hosted, SSH) — not a GitHub tarball.
        return None;
    } else {
        repo
    };
    let slug = slug.trim_end_matches('/').trim_end_matches(".git");
    let (owner, name) = slug.split_once('/')?;
    // Reject nested paths (`owner/repo/tree/...`) and empty parts.
    if owner.is_empty() || name.is_empty() || name.contains('/') {
        return None;
    }
    Some(format!("{owner}/{name}"))
}

/// A repository in one spelling, to tell whether two references are the same
/// one. `owner/repo`, `https://github.com/owner/repo` and `…/repo.git` are one
/// repository, and GitHub does not tell `Owner/Repo` from `owner/repo`. Any
/// other remote is itself, less a trailing `/` or `.git`: what is alike there
/// is not ours to say.
pub fn same_repository(a: &str, b: &str) -> bool {
    fn key(reference: &str) -> String {
        match github_slug(reference) {
            Some(slug) => format!("github.com/{}", slug.to_lowercase()),
            None => reference.trim().trim_end_matches('/').trim_end_matches(".git").to_string(),
        }
    }
    key(a) == key(b)
}

/// Fetch a GitHub repo's **source tarball** via `curl` + `tar` (no `git`).
///
/// `version` is an optional git ref (tag or branch); with none, GitHub's API
/// serves the default branch. The archive holds a single top-level directory
/// (`owner-repo-<sha>`), from which we recover the short commit; the branch is
/// the requested ref, or the repo's default branch when unpinned.
fn fetch_tarball(slug: &str, version: Option<&str>, dest: &Path) -> Result<GitMeta> {
    let parent = dest.parent().unwrap_or_else(|| Path::new("."));
    std::fs::create_dir_all(parent)
        .with_context(|| format!("creating {}", parent.display()))?;
    let name = dest.file_name().and_then(|s| s.to_str()).unwrap_or("module");
    let tarball = parent.join(format!(".{name}.download.tar.gz"));
    let _ = std::fs::remove_file(&tarball);

    // The API `tarball` endpoint 302-redirects to codeload; `-L` follows it.
    let url = match version {
        Some(v) => crate::http::api(&format!("/repos/{slug}/tarball/{v}")),
        None => crate::http::api(&format!("/repos/{slug}/tarball")),
    };
    // Through the shared client, so a private repository's tarball is reachable
    // with a token set — this call used to send none.
    crate::http::download(&url, &tarball)?;
    let top = unpack_archive(&tarball, dest)?;
    // `owner-repo-<sha>` → the trailing segment is the abbreviated commit.
    let commit = top.rsplit('-').next().map(|s| s.chars().take(7).collect::<String>()).unwrap_or_default();

    let branch = match version {
        Some(v) => v.to_string(),
        None => default_branch(slug).unwrap_or_default(),
    };
    Ok(GitMeta { branch, commit })
}

/// Unpack a module's source archive — a `.tar.gz` holding one top directory —
/// so that the directory's contents become `dest` (which must not exist yet).
/// The archive is removed whether or not it could be read. Returns the top
/// directory's name: GitHub's is `owner-repo-<sha>`, the website's
/// `<name>-<version>`.
pub(crate) fn unpack_archive(tarball: &Path, dest: &Path) -> Result<String> {
    let parent = dest.parent().unwrap_or_else(|| Path::new("."));
    let name = dest.file_name().and_then(|s| s.to_str()).unwrap_or("module");
    let staging = parent.join(format!(".{name}.staging"));
    let _ = std::fs::remove_dir_all(&staging);
    std::fs::create_dir_all(&staging)
        .with_context(|| format!("creating {}", staging.display()))?;
    let status = Command::new("tar")
        .arg("-xzf")
        .arg(tarball)
        .arg("-C")
        .arg(&staging)
        .no_console()
        .status()
        .context("running tar (is it installed and on PATH?)");
    let _ = std::fs::remove_file(tarball);
    let status = status?;
    if !status.success() {
        let _ = std::fs::remove_dir_all(&staging);
        bail!("extracting the module tarball failed (tar exit {status})");
    }

    let top = single_child_dir(&staging).with_context(|| {
        let _ = std::fs::remove_dir_all(&staging);
        "module tarball had no top-level directory".to_string()
    })?;
    let top_name = top.file_name().and_then(|s| s.to_str()).unwrap_or_default().to_string();

    // Move the extracted tree to `dest` (rename within the same dir is cheap;
    // fall back to a copy if that ever crosses a filesystem boundary).
    if std::fs::rename(&top, dest).is_err() {
        copy_tree(&top, dest)
            .with_context(|| format!("installing module into {}", dest.display()))?;
    }
    let _ = std::fs::remove_dir_all(&staging);
    Ok(top_name)
}

/// The single directory directly inside `dir` (a GitHub tarball's one root).
fn single_child_dir(dir: &Path) -> Option<PathBuf> {
    std::fs::read_dir(dir)
        .ok()?
        .filter_map(|e| e.ok())
        .map(|e| e.path())
        .find(|p| p.is_dir())
}

/// The repo's default branch, via the GitHub API. `None` on any error.
fn default_branch(slug: &str) -> Option<String> {
    let url = crate::http::api(&format!("/repos/{slug}"));
    let out = crate::http::get(&["-fsSL"], Some("application/vnd.github+json"), &url).ok()?;
    if !out.status.success() {
        return None;
    }
    let json: serde_json::Value = serde_json::from_slice(&out.stdout).ok()?;
    Some(json.get("default_branch")?.as_str()?.to_string())
}

/// `git clone --depth 1` the repo (optionally at a tag/branch), record the
/// checked-out branch + commit, then strip the `.git` directory so only the
/// module tree remains.
fn clone_git(repo: &str, version: Option<&str>, dest: &Path) -> Result<GitMeta> {
    let url = if repo.contains("://") || repo.ends_with(".git") {
        repo.to_string()
    } else {
        format!("https://github.com/{repo}.git")
    };

    let mut cmd = Command::new("git");
    cmd.args(["clone", "--depth", "1"]);
    if let Some(v) = version {
        cmd.args(["--branch", v]);
    }
    cmd.arg(&url).arg(dest);

    let status = cmd
        .no_console()
        .status()
        .context("running `git clone` (is git installed and on PATH?)")?;
    if !status.success() {
        bail!("git clone {url} failed (exit {status})");
    }

    // Capture the revision before the `.git` dir is removed.
    let commit = git_out(dest, &["rev-parse", "--short", "HEAD"]).unwrap_or_default();
    let branch = match git_out(dest, &["rev-parse", "--abbrev-ref", "HEAD"]) {
        // A tag checkout is detached (`HEAD`); fall back to the requested ref.
        Some(b) if b != "HEAD" => b,
        _ => version.unwrap_or_default().to_string(),
    };

    let _ = std::fs::remove_dir_all(dest.join(".git"));
    Ok(GitMeta { branch, commit })
}

/// Run `git -C dir <args>` and return its trimmed stdout, if it succeeds.
fn git_out(dir: &Path, args: &[&str]) -> Option<String> {
    let out = Command::new("git").arg("-C").arg(dir).args(args).no_console().output().ok()?;
    if !out.status.success() {
        return None;
    }
    let s = String::from_utf8(out.stdout).ok()?.trim().to_string();
    (!s.is_empty()).then_some(s)
}

/// `github_slug` is private and stays that way: it is a small predicate whose
/// whole point is being internal, and making it public to move one test out
/// would be a poor trade.
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn github_slug_recognizes_github_and_rejects_others() {
        // Shorthand and github.com URLs → a clean owner/repo slug (tarball path).
        assert_eq!(github_slug("owner/repo").as_deref(), Some("owner/repo"));
        assert_eq!(
            github_slug("https://github.com/owner/repo").as_deref(),
            Some("owner/repo")
        );
        assert_eq!(
            github_slug("https://github.com/owner/repo.git").as_deref(),
            Some("owner/repo")
        );
        assert_eq!(
            github_slug("git@github.com:owner/repo.git").as_deref(),
            Some("owner/repo")
        );
        // Non-GitHub remotes → None (fall back to plain git).
        assert_eq!(github_slug("https://gitlab.com/owner/repo"), None);
        assert_eq!(github_slug("git@example.com:owner/repo.git"), None);
        // Malformed shorthands → None.
        assert_eq!(github_slug("justaword"), None);
        assert_eq!(github_slug("owner/repo/extra"), None);
    }

    #[test]
    fn a_reference_is_a_path_a_repository_or_a_name() {
        // A name in the catalogue: a bare word, with a version or without.
        assert_eq!(catalogue_name("sysinfo"), Some(("sysinfo", None)));
        assert_eq!(catalogue_name("sysinfo@0.2.0"), Some(("sysinfo", Some("0.2.0"))));
        // A repository, in any spelling, is not one.
        for repo in ["owner/repo", "owner/repo@1.0.0", "https://github.com/owner/repo", "git@github.com:owner/repo.git"] {
            assert_eq!(catalogue_name(repo), None, "{repo}");
            assert!(matches!(SourceSpec::parse_ref(repo), SourceSpec::Git { .. }), "{repo}");
        }
        // Nor is anything written as a path — there or not: a mistyped path
        // is a missing directory, not a module to look up.
        for path in ["./nope", "../nope", "/nope", "file:nope", r".\nope", r"C:\work\nope", "C:nope", r"nope\sub"] {
            assert_eq!(catalogue_name(path), None, "{path}");
            assert!(matches!(SourceSpec::parse_ref(path), SourceSpec::Path { .. }), "{path}");
        }
        // A directory of the name wins over the catalogue.
        let here = std::env::temp_dir().join(format!("limen-name-{}", std::process::id()));
        std::fs::create_dir_all(&here).unwrap();
        assert_eq!(catalogue_name(here.to_str().unwrap()), None);
        let _ = std::fs::remove_dir_all(&here);
        assert_eq!(catalogue_name(""), None);
        assert_eq!(catalogue_name("@1.0.0"), None);
    }

    #[test]
    fn a_repository_is_one_however_it_is_spelled() {
        for other in [
            "owner/repo",
            "Owner/Repo",
            "https://github.com/owner/repo",
            "https://github.com/OWNER/repo.git",
            "https://github.com/owner/repo/",
            "git@github.com:owner/repo.git",
        ] {
            assert!(same_repository("owner/repo", other), "{other}");
        }
        assert!(!same_repository("owner/repo", "other/repo"));
        assert!(!same_repository("owner/repo", "owner/repo2"));
        // GitHub's is not another host's of the same path.
        assert!(!same_repository("owner/repo", "https://gitlab.com/owner/repo"));
        assert!(same_repository("https://gitlab.com/owner/repo.git", "https://gitlab.com/owner/repo/"));
        // Elsewhere the case of a path may matter: not assumed alike.
        assert!(!same_repository("https://gitlab.com/Owner/repo", "https://gitlab.com/owner/repo"));
    }
}
