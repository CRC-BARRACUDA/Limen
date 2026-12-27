//! Where a module comes from, and how to fetch it.
//!
//! Two places, and no third: the Limen website, by the module's name, and a
//! local directory, copied — the developer's own. A repository is not one of
//! them: `owner/repo` is refused, and said why.

use std::path::{Path, PathBuf};
use std::process::Command;

use anyhow::{bail, Context, Result};
use limen_proto::{DepSpec, NoConsole};

use crate::util::copy_tree;

/// A resolved location for one module.
#[derive(Debug, Clone)]
pub enum SourceSpec {
    /// A local directory (dev installs and offline tests).
    Path { path: PathBuf },
    /// A module of the Limen website's catalogue, by its name. It has no
    /// other address: its files are asked of the website, which is the only
    /// place they come from.
    Website { name: String },
}

/// A dependency, read: where the module comes from, and — the website's —
/// which versions of it will do ([`SourceSpec::from_dep`]).
#[derive(Debug, Clone)]
pub struct Wanted {
    pub source: SourceSpec,
    /// A version requirement, as `semver` reads one. `None` for a local
    /// path, which is taken as it is.
    pub requirement: Option<String>,
}

/// What a reference that names a repository is answered with.
pub(crate) fn no_repositories(reference: &str) -> String {
    format!(
        "Limen no longer installs from GitHub or any other repository ({reference}). A module of the \
         team's is added by its name, e.g. `limen-cli add sysinfo`"
    )
}

/// What a module of another owner than the team is answered with: the
/// website may have it, and this Limen does not install it.
pub(crate) fn no_other_publishers(owner: &str, name: &str) -> String {
    format!(
        "{owner}/{name} is a module of another publisher ({owner}): modules of other publishers are \
         not supported in this version of Limen yet"
    )
}

impl SourceSpec {
    /// Parse a user-supplied ref: an existing/`./`/`/`/`file:` path is a
    /// [`SourceSpec::Path`], a name a module of the website's. A repository
    /// — `owner/repo`, a URL — is an error.
    pub fn parse_ref(input: &str) -> Result<Self> {
        if let Some(rest) = input.strip_prefix("file:") {
            return Ok(SourceSpec::Path {
                path: whole_path(Path::new(rest)),
            });
        }
        if looks_like_path(input) || Path::new(input).exists() {
            return Ok(SourceSpec::Path {
                path: whole_path(Path::new(input)),
            });
        }
        match catalogue_name(input) {
            Some((name, _)) => Ok(SourceSpec::Website {
                name: name.to_string(),
            }),
            None => bail!("{}", no_repositories(input)),
        }
    }

    /// Read the entry `key = dep` of a manifest's `table` — `dependencies`
    /// or `optional.dependencies` — as where the module comes from and
    /// which versions of it will do. A relative `path` is resolved against
    /// the depending module's directory (`base_dir`).
    ///
    /// A dependency is a module of the website's, by its name, or a local
    /// `path`. One written as a repository is refused, with the line to
    /// change ([`limen_proto::dependency`]); so is another publisher's
    /// module, which this Limen does not install.
    pub fn from_dep(table: &str, key: &str, dep: &DepSpec, base_dir: &Path) -> Result<Wanted> {
        match limen_proto::dependency(table, key, dep).map_err(anyhow::Error::msg)? {
            limen_proto::Dependency::Path { path } => {
                let p = PathBuf::from(path);
                let path = if p.is_absolute() { p } else { base_dir.join(p) };
                Ok(Wanted {
                    source: SourceSpec::Path { path },
                    requirement: None,
                })
            }
            limen_proto::Dependency::Module {
                owner: Some(owner),
                name,
                ..
            } => bail!("{}", no_other_publishers(&owner, &name)),
            limen_proto::Dependency::Module {
                owner: None,
                name,
                requirement,
            } => Ok(Wanted {
                source: SourceSpec::Website { name },
                requirement: Some(requirement),
            }),
        }
    }

    /// Short source-kind tag stored in the lockfile.
    pub fn kind(&self) -> &'static str {
        match self {
            SourceSpec::Path { .. } => "path",
            SourceSpec::Website { .. } => "website",
        }
    }

    /// Where it is from, as the lockfile keeps it: the path, or — the
    /// website's — the module's name.
    pub fn reference(&self) -> String {
        match self {
            SourceSpec::Path { path } => path.to_string_lossy().into_owned(),
            SourceSpec::Website { name } => name.clone(),
        }
    }

    /// A human-readable description for logs.
    pub fn describe(&self) -> String {
        match self {
            SourceSpec::Path { path } => format!("path {}", path.display()),
            SourceSpec::Website { name } => format!("{name} from the website"),
        }
    }

    /// Where an **update** of a lockfile's entry is fetched from. No version
    /// is named: the newest is what an update is for.
    ///
    /// `None` for what an older Limen installed from a repository: it runs,
    /// and there is nowhere to update it from.
    pub fn from_lock_latest(entry: &crate::lockfile::LockEntry) -> Option<Self> {
        match entry.source.as_str() {
            crate::lockfile::PATH => Some(SourceSpec::Path {
                path: PathBuf::from(&entry.path),
            }),
            crate::lockfile::GIT => None,
            _ => Some(SourceSpec::Website {
                name: entry.name.clone(),
            }),
        }
    }

    /// Copy a local directory into `dest` (which must not already exist).
    /// The website's module is fetched by the registry itself: it needs what
    /// the website says of the version, not only its files.
    pub fn fetch(&self, dest: &Path) -> Result<()> {
        match self {
            SourceSpec::Website { name } => {
                bail!("{name} is fetched from the website, by the registry")
            }
            SourceSpec::Path { path } => {
                if !path.is_dir() {
                    bail!(
                        "{} is not a directory: it was written as a path, and is not looked for \
                         as a module's name. Nothing was installed",
                        path.display()
                    );
                }
                // Looked at before a file of it is copied: a directory that
                // is no module is not copied to find that out.
                if !path.join("limen.toml").is_file() {
                    bail!(
                        "{} is not a module: there is no limen.toml in it",
                        path.display()
                    );
                }
                // And one that holds the place it is copied to would be
                // copied into itself, copy within copy.
                if let (Ok(from), Some(to)) = (path.canonicalize(), nearest_existing(dest))
                    && to.starts_with(&from)
                {
                    bail!(
                        "{} holds Limen's own folder ({}): a module is copied whole, and this \
                         directory would be copied into itself. A module's directory holds the \
                         module only",
                        path.display(),
                        to.display()
                    );
                }
                copy_tree(path, dest)
                    .with_context(|| format!("copying module from {}", path.display()))
            }
        }
    }
}

/// A path as it is from anywhere: what `./module` names depends on where it
/// was said, and a record of it is read later, from somewhere else.
fn whole_path(path: &Path) -> PathBuf {
    path.canonicalize()
        .or_else(|_| std::path::absolute(path))
        .unwrap_or_else(|_| path.to_path_buf())
}

/// The nearest directory above `path` — or `path` itself — that is there,
/// with every link in it followed.
fn nearest_existing(path: &Path) -> Option<PathBuf> {
    path.ancestors().find_map(|at| at.canonicalize().ok())
}

/// Whether a reference is written as a path — whether or not anything is
/// there. `.\module` and `C:\work\module` are paths as `./module` is: one
/// that is mistyped is a directory that is not there, and is told so, and is
/// not looked for anywhere else under that name. Anything with a backslash
/// or a drive letter, or that starts with `.` or `/`, is one; `owner/name`
/// is not.
fn looks_like_path(input: &str) -> bool {
    let drive = {
        let b = input.as_bytes();
        b.len() >= 2 && b[0].is_ascii_alphabetic() && b[1] == b':'
    };
    // No module's name starts with a dot, and none holds a backslash: what
    // does is a path — `.`, `..`, `.\mod`, `mod\sub` — or a mistake.
    input.starts_with('.') || input.starts_with('/') || input.contains('\\') || drive
}

/// A reference that is a module's name in the website's catalogue — `sysinfo`,
/// `sysinfo@0.2.0` — and the version asked for, if one was.
///
/// What is not a path and not a repository: no `/`, so it is neither
/// `owner/repo` nor a URL — those are refused, not looked up. A directory of that name comes first, as it always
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

/// A reference that is a module's full name — `barracuda/sysinfo`,
/// `org1/scan@2.0.0` — as its owner, its name and the version asked for.
/// Not what is on the disk, as with [`catalogue_name`].
pub(crate) fn full_name(input: &str) -> Option<(&str, &str, Option<&str>)> {
    let (owner, rest) = input.split_once('/')?;
    let (name, version) = match rest.split_once('@') {
        Some((name, version)) => (name, Some(version)),
        None => (rest, None),
    };
    let plain = crate::migrate::plain_name;
    (plain(owner) && plain(name) && version.is_none_or(plain) && !Path::new(input).exists())
        .then_some((owner, name, version))
}

/// The `owner/repo` slug if `repo` points at GitHub (shorthand or a github.com
/// URL), else `None`. Nothing is fetched from a repository any more: this
/// reads what an older Limen recorded, and what a catalogue entry links to.
pub(crate) fn github_slug(repo: &str) -> Option<String> {
    let slug = if let Some(rest) = repo
        .strip_prefix("https://github.com/")
        .or_else(|| repo.strip_prefix("http://github.com/"))
        .or_else(|| repo.strip_prefix("git@github.com:"))
    {
        rest
    } else if repo.contains("://") || repo.ends_with(".git") {
        // Some other remote (GitLab, self-hosted, SSH).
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

/// Unpack a module's source archive — a `.tar.gz` holding one top directory —
/// so that the directory's contents become `dest` (which must not exist yet).
/// The archive is removed whether or not it could be read. Returns the top
/// directory's name (`<name>-<version>`).
pub(crate) fn unpack_archive(tarball: &Path, dest: &Path) -> Result<String> {
    let parent = dest.parent().unwrap_or_else(|| Path::new("."));
    let name = dest.file_name().and_then(|s| s.to_str()).unwrap_or("module");
    let staging = parent.join(format!(".{name}.staging"));
    let _ = std::fs::remove_dir_all(&staging);
    std::fs::create_dir_all(&staging)
        .with_context(|| format!("creating {}", staging.display()))?;
    // By its own list first, before a file of it is written: only plain
    // files and directories. A link in it is what a later entry would be
    // written through.
    if let Err(e) = lists_only_plain(tarball) {
        let _ = std::fs::remove_file(tarball);
        let _ = std::fs::remove_dir_all(&staging);
        return Err(e);
    }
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
    // And as it is on the disk now, before anything in it is opened, read
    // or moved: the top directory too.
    match crate::util::not_plain(&staging) {
        Ok(None) => {}
        Ok(Some(odd)) => {
            let _ = std::fs::remove_dir_all(&staging);
            bail!("{}", refused_as_not_plain(&odd));
        }
        Err(e) => {
            let _ = std::fs::remove_dir_all(&staging);
            return Err(e);
        }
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

/// The single directory directly inside `dir` (an archive's one root): a
/// directory itself, not a link to one.
fn single_child_dir(dir: &Path) -> Option<PathBuf> {
    std::fs::read_dir(dir)
        .ok()?
        .filter_map(|e| e.ok())
        .find(|e| e.file_type().is_ok_and(|kind| kind.is_dir()))
        .map(|e| e.path())
}

/// What is said of an archive that holds something else than plain files
/// and directories; `odd` names it ([`crate::util::not_plain`]).
pub(crate) fn refused_as_not_plain(odd: &str) -> String {
    format!(
        "the archive is refused: {odd}. An archive from the website holds plain files and \
         directories only — no links, FIFOs or devices. Nothing of it was kept"
    )
}

/// Whether `tarball` lists nothing but plain files and directories: read
/// from tar's own long listing, where the first letter of a line is what
/// the entry is. Nothing is unpacked.
pub(crate) fn lists_only_plain(tarball: &Path) -> Result<()> {
    let out = Command::new("tar")
        .arg("-tvzf")
        .arg(tarball)
        .no_console()
        .output()
        .context("running tar (is it installed and on PATH?)")?;
    if !out.status.success() {
        bail!("the archive cannot be read (tar exit {})", out.status);
    }
    for line in String::from_utf8_lossy(&out.stdout).lines() {
        let what = match line.chars().next() {
            Some('-' | 'd') | None => continue,
            Some('l') => "a link",
            Some('h') => "a hard link",
            Some(_) => "not a file (a FIFO, a device or a socket)",
        };
        // The entry's name is the last thing on the line, before where a
        // link leads.
        let named = line.split(" -> ").next().unwrap_or(line);
        let named = named.split(" link to ").next().unwrap_or(named);
        let name = named.split_whitespace().last().unwrap_or("an entry");
        bail!("{}", refused_as_not_plain(&format!("{name} is {what}")));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn github_slug_recognizes_github_and_rejects_others() {
        // Shorthand and github.com URLs → a clean owner/repo slug.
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
        // Non-GitHub remotes → None.
        assert_eq!(github_slug("https://gitlab.com/owner/repo"), None);
        assert_eq!(github_slug("git@example.com:owner/repo.git"), None);
        // Malformed shorthands → None.
        assert_eq!(github_slug("justaword"), None);
        assert_eq!(github_slug("owner/repo/extra"), None);
    }

    #[test]
    fn a_reference_is_a_path_a_repository_or_a_name() {
        // A name in the catalogue: a bare word, with a version or without.
        assert!(
            matches!(SourceSpec::parse_ref("sysinfo"), Ok(SourceSpec::Website { name }) if name == "sysinfo")
        );
        assert_eq!(catalogue_name("sysinfo"), Some(("sysinfo", None)));
        assert_eq!(catalogue_name("sysinfo@0.2.0"), Some(("sysinfo", Some("0.2.0"))));
        // A repository, in any spelling, is not one.
        for repo in ["owner/repo", "owner/repo@1.0.0", "https://github.com/owner/repo", "git@github.com:owner/repo.git"] {
            assert_eq!(catalogue_name(repo), None, "{repo}");
            let said = format!("{:#}", SourceSpec::parse_ref(repo).unwrap_err());
            assert!(
                said.contains("Limen no longer installs from GitHub"),
                "{said}"
            );
        }
        // An owner and a name, with a version or without; not a URL, and not
        // what has more parts.
        assert_eq!(full_name("org1/scan"), Some(("org1", "scan", None)));
        assert_eq!(
            full_name("barracuda/sysinfo@0.2.0"),
            Some(("barracuda", "sysinfo", Some("0.2.0")))
        );
        for not in [
            "sysinfo",
            "a/b/c",
            "../x",
            "a/..",
            "https://github.com/a/b",
            "git@github.com:a/b.git",
            "/a",
        ] {
            assert_eq!(full_name(not), None, "{not}");
        }
        // Nor is anything written as a path — there or not: a mistyped path
        // is a missing directory, not a module to look up.
        for path in ["./nope", "../nope", "/nope", "file:nope", r".\nope", r"C:\work\nope", "C:nope", r"nope\sub"] {
            assert_eq!(catalogue_name(path), None, "{path}");
            assert!(
                matches!(SourceSpec::parse_ref(path), Ok(SourceSpec::Path { .. })),
                "{path}"
            );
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
