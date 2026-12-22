//! Discover modules published in a GitHub organization.
//!
//! Lists the org's repos via the GitHub REST API and keeps the ones that are
//! modules — a candidate must be tagged with the `limen-module` topic (or, as a
//! fallback, named `limen-<name>` and not an SDK/contract library) **and**
//! actually contain a `limen.toml` manifest at its root. Repos without the
//! manifest (e.g. empty or non-module repos) are never shown. The module name is
//! the repo name with the `limen-` prefix stripped.
//!
//! Uses `curl` so we don't pull in an HTTP+TLS stack. Unauthenticated (public
//! repos only; subject to GitHub's anonymous rate limit — note that the manifest
//! check costs one extra request per candidate repo).

use std::collections::HashMap;
use std::path::PathBuf;
use std::process::Command;
use std::sync::RwLock;

use anyhow::{bail, Context, Result};
use limen_proto::NoConsole;

use crate::choice::Tried;
use serde::{Deserialize, Serialize};



/// Verify a token by making one authenticated request (`GET /rate_limit`, which
/// needs no scope). `Ok(())` if GitHub accepts it (HTTP 200); `Err(reason)` if it
/// doesn't (401/403/…) or the request couldn't be made — so a bad token is never
/// saved.
pub fn test_token(token: &str) -> Result<(), String> {
    let t = token.trim();
    if t.is_empty() {
        return Err("empty token".into());
    }
    let mut cmd = Command::new("curl");
    cmd.args(["-sS", "--max-time", "15"]);
    crate::http::with_headers(&mut cmd, Some("application/vnd.github+json"), Some(t));
    let out = cmd
        .args([
            "-w",
            "\n@@LIMEN_META@@ %{http_code}",
        ])
        .arg(crate::http::api("/rate_limit"))
        .no_console()
        .output()
        .map_err(|e| format!("running curl: {e}"))?;
    let text = String::from_utf8_lossy(&out.stdout);
    let (body, meta) = text.rsplit_once("\n@@LIMEN_META@@ ").ok_or("no response from GitHub")?;
    match meta.trim() {
        "200" => Ok(()),
        "401" => Err("invalid token — GitHub returned 401 (bad credentials)".into()),
        code => {
            // Surface GitHub's own message when present (e.g. 403 blocked/SSO).
            if let Ok(v) = serde_json::from_str::<serde_json::Value>(body)
                && let Some(m) = v.get("message").and_then(|m| m.as_str())
            {
                return Err(format!("GitHub: {m} ({code})"));
            }
            Err(format!("token rejected (HTTP {code})"))
        }
    }
}

// --------------------------------------------------------------------------- //
// Conditional requests (ETag / If-None-Match)
// --------------------------------------------------------------------------- //
/// Where the ETag+body cache lives (set once from settings). Without it, requests
/// still work — just not conditionally.
static CACHE_DIR: RwLock<Option<PathBuf>> = RwLock::new(None);

/// Set the directory for the registry's conditional-request cache. Enables ETag /
/// `If-None-Match`: unchanged data returns `304` (free against the rate limit when
/// authenticated) and the cached body is reused.
pub fn set_cache_dir(dir: PathBuf) {
    *CACHE_DIR.write().unwrap() = Some(dir);
}

#[derive(Clone, Serialize, Deserialize)]
pub(crate) struct CacheEntry {
    pub(crate) etag: String,
    pub(crate) body: String,
}

fn cache_path() -> Option<PathBuf> {
    CACHE_DIR.read().unwrap().clone().map(|d| d.join("registry-cache.json"))
}

pub(crate) fn load_cache() -> HashMap<String, CacheEntry> {
    cache_path()
        .and_then(|p| std::fs::read_to_string(p).ok())
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or_default()
}

pub(crate) fn save_cache(cache: &HashMap<String, CacheEntry>) {
    if let Some(p) = cache_path()
        && let Ok(s) = serde_json::to_string(cache)
    {
        let _ = std::fs::write(p, s);
    }
}

/// A conditional GET: sends `If-None-Match` from the cache; on `304` returns the
/// cached body (which doesn't count against the rate limit when authenticated),
/// on `2xx` caches the new ETag + body. Returns the effective body — or, on an
/// error status, the error body for the caller to inspect. `None` only if curl
/// couldn't run at all.
fn conditional_get(flags: &[&str], accept: Option<&str>, url: &str) -> Option<String> {
    let mut cache = load_cache();
    let prev = cache.get(url).cloned();

    let mut cmd = Command::new("curl");
    cmd.args(flags);
    crate::http::with_headers(&mut cmd, accept, crate::http::token().as_deref());
    if let Some(p) = &prev
        && !p.etag.is_empty()
    {
        cmd.arg("-H").arg(format!("If-None-Match: {}", p.etag));
    }
    // Append `\n@@LIMEN_META@@ <status> <etag>` after the body (curl 7.84+ for
    // %header{}; older curl yields no etag → we simply don't cache).
    cmd.arg("-w").arg("\n@@LIMEN_META@@ %{http_code} %header{etag}");
    let out = cmd.arg(url).no_console().output().ok()?;

    let text = String::from_utf8_lossy(&out.stdout).into_owned();
    let (body, meta) = text.rsplit_once("\n@@LIMEN_META@@ ")?;
    let mut it = meta.trim().splitn(2, ' ');
    let code = it.next().unwrap_or("");
    let raw_etag = it.next().unwrap_or("").trim();
    // Only accept a real ETag (`"…"` or weak `W/"…"`), never the literal `-w`
    // template a pre-7.84 curl would echo back.
    let etag = if raw_etag.starts_with('"') || raw_etag.starts_with("W/") {
        raw_etag.to_string()
    } else {
        String::new()
    };

    if code == "304" {
        return prev.map(|p| p.body);
    }
    let body = body.to_string();
    if code.starts_with('2') && !etag.is_empty() {
        cache.insert(url.to_string(), CacheEntry { etag, body: body.clone() });
        save_cache(&cache);
    }
    Some(body)
}

/// A module available to install from the org. Its metadata is read from the
/// repo's `limen.toml` on GitHub, so the manager can show it **before** install.
#[derive(Debug, Clone)]
pub struct RemoteModule {
    /// Module name (repo name without the `limen-` prefix) — the identifier.
    pub name: String,
    /// Pretty display title for the card (localized), if the module supplies one.
    pub title: Option<String>,
    /// `owner/repo`: where its sources are. Empty for a module of the
    /// website's catalogue that has no repository. What tells one module
    /// from another is its name.
    pub repo: String,
    /// It is a module of the website's catalogue, installed by its name.
    /// Otherwise it is a repository on GitHub, installed by `repo`.
    pub by_name: bool,
    pub description: Option<String>,
    /// Browsable repo URL.
    pub url: String,
    /// Version declared in the manifest.
    pub version: Option<String>,
    /// Capabilities the module provides (from the manifest).
    pub capabilities: Vec<String>,
    /// Free-form tags from the manifest, for grouping/filtering in the manager.
    pub tags: Vec<String>,
    /// The tag of its latest release: what a fresh install fetches. `None`
    /// for a repository with no release, whose branch is installed instead.
    pub release: Option<String>,
    /// The repo's default branch on GitHub — set only when there is no
    /// release, and the branch is what an install would take.
    pub branch: Option<String>,
    /// Short commit of that branch's tip, likewise.
    pub commit: Option<String>,
}

#[derive(Deserialize)]
struct GhRepo {
    name: String,
    description: Option<String>,
    html_url: String,
    #[serde(default = "default_branch")]
    default_branch: String,
    #[serde(default)]
    topics: Vec<String>,
    #[serde(default)]
    archived: bool,
}

fn default_branch() -> String {
    "main".to_string()
}

/// Repos in the org that share the `limen-` prefix but are libraries, not modules.
const LIBRARY_REPOS: &[&str] = &["limen-proto", "limen-sdk-rust"];

/// The `module` topic that authoritatively marks a repo as a Limen module.
const MODULE_TOPIC: &str = "limen-module";

/// A repo that passed the module filter, before its manifest is fetched. The
/// GUI lists these first, then fetches each one's metadata in parallel (see
/// [`fetch_remote_module`]) so cards can appear as they arrive.
#[derive(Debug, Clone)]
pub struct RepoCandidate {
    pub org: String,
    /// Repo name (e.g. `limen-devices`).
    pub name: String,
    pub default_branch: String,
    pub description: Option<String>,
    pub html_url: String,
}

/// List the org's repos that *look* like modules (module topic or `limen-`
/// prefix, not archived) — **without** fetching their manifests. Cheap: one
/// request. The caller resolves each candidate via [`fetch_remote_module`].
pub fn list_org_module_repos(org: &str) -> Result<Vec<RepoCandidate>> {
    let url = crate::http::api(&format!("/orgs/{org}/repos?per_page=100&type=public"));
    // Conditional: a 304 (unchanged) reuses the cached body and, when
    // authenticated, doesn't count against the rate limit.
    let body = conditional_get(&["-sSL"], Some("application/vnd.github+json"), &url)
        .context("running curl (is it installed and on PATH?)")?;

    let repos: Vec<GhRepo> = match serde_json::from_str(&body) {
        Ok(v) => v,
        Err(_) => {
            // GitHub returns `{ "message": "..." }` on errors (rate limit, 404…).
            if let Ok(v) = serde_json::from_str::<serde_json::Value>(&body)
                && let Some(msg) = v.get("message").and_then(|m| m.as_str()) {
                    bail!("GitHub: {msg}");
                }
            bail!("unexpected response from GitHub for org {org}");
        }
    };

    Ok(repos
        .into_iter()
        .filter(|r| !r.archived && is_module(r))
        .map(|r| RepoCandidate {
            org: org.to_string(),
            name: r.name,
            default_branch: r.default_branch,
            description: r.description,
            html_url: r.html_url,
        })
        .collect())
}

/// Resolve one candidate into a [`RemoteModule`]: the module as a fresh
/// install would fetch it, which is its latest release. The manifest and the
/// translations are read at that release's tag, not at the branch, so the card
/// shows the version that would be installed and not one still being written.
///
/// `None` — the module is hidden — if it has no parseable manifest, if it is
/// the team's and not released yet (there is nothing to install), if GitHub
/// would not say what its latest release is, or if it's a native module with
/// no prebuilt binary for this platform. A repository outside the team's with
/// no release is shown at its branch, which is what its install takes.
/// Three-to-four HTTP requests; the GUI runs many of these concurrently.
pub fn fetch_remote_module(c: &RepoCandidate) -> Option<RemoteModule> {
    // The branch first: it is not a rate-limited call, and it is what tells a
    // module from any other repository, before a counted request is spent.
    let at_branch = fetch_manifest(&c.org, &c.name, &c.default_branch)?;
    let repo = format!("{}/{}", c.org, c.name);
    let release = match crate::release::latest_release_tag(&repo) {
        Ok(Some(tag)) => Some(tag),
        Ok(None) if crate::release::is_team(&repo) => return None,
        Ok(None) => None,
        Err(_) => return None,
    };
    let m = match &release {
        Some(tag) => fetch_manifest(&c.org, &c.name, tag)?,
        None => at_branch,
    };
    let at = release.as_deref().unwrap_or(&c.default_branch);
    // A native (compiled) module can only run where a prebuilt library for this
    // exact OS/arch/bitness exists in its release — plus a checksum. If not,
    // hide it from this platform's manager rather than offering a broken install.
    let native = m.module.language == limen_proto::Language::Native
        && m.module.abi == limen_proto::Abi::Native;
    if native && !crate::registry::native_release_ready(&repo, release.as_deref()) {
        return None;
    }
    // Prefer a title/description translated for the active UI language, fetched
    // from the repo's `locales/<lang>.toml`; fall back to the manifest defaults
    // (`display_name`/`description`, then the GitHub blurb). English is the
    // manifest's own language, so it needs no extra fetch.
    let manifest_title = m.module.display_name.clone();
    let manifest_desc = m.module.description.clone().or_else(|| c.description.clone());
    let lang = limen_proto::locale::current();
    let (title, description) = if lang == "en" {
        (manifest_title, manifest_desc)
    } else {
        let (lt, ld) = fetch_locale_meta(&c.org, &c.name, at, &lang);
        (lt.or(manifest_title), ld.or(manifest_desc))
    };
    Some(RemoteModule {
        name: c.name.strip_prefix("limen-").unwrap_or(&c.name).to_string(),
        title,
        repo,
        by_name: false,
        description,
        url: c.html_url.clone(),
        version: Some(m.module.version.clone()),
        capabilities: m.provides.capabilities.clone(),
        tags: m.module.tags.clone(),
        commit: match release {
            Some(_) => None,
            None => fetch_latest_commit(&c.org, &c.name, &c.default_branch),
        },
        branch: release.is_none().then(|| c.default_branch.clone()),
        release,
    })
}

/// The modules there are to install, from the website's catalogue: one
/// request for all of them, where GitHub takes several for each.
///
/// The catalogue is the team's, so it is asked only when `org` — the
/// organization the list is set to show — is the team's; a list pointed at
/// another organization is that organization's on GitHub, as before.
///
/// Shown as GitHub's list is: a module that does not run on this system is
/// left out, and so is a native one with no library for this machine — told
/// from the catalogue itself, with no request per module. The card's words
/// come in every language at once.
///
/// [`Tried::GitHub`] is for the caller to act on: list from GitHub instead.
pub fn list_website_modules(org: &str) -> Tried<Vec<RemoteModule>> {
    if !org.eq_ignore_ascii_case(crate::release::TEAM_ORG) {
        return Tried::GitHub { why: format!("the list is set to show {org}, and the website's is the Limen team's") };
    }
    let listed =
        match crate::choice::ask(|| crate::website::team_modules(crate::website::Wait::Yes)) {
            Tried::Website(listed) => listed,
            Tried::Refused(no) => return Tried::Refused(no),
            Tried::GitHub { why } => return Tried::GitHub { why },
        };
    let lang = limen_proto::locale::current();
    let os = std::env::consts::OS;
    let archs = crate::release::running_arch_aliases();
    let mut modules: Vec<RemoteModule> = listed
        .into_iter()
        .filter(|m| m.os.is_empty() || m.os.iter().any(|declared| limen_proto::os_matches(declared, os)))
        .filter(|m| {
            let native = m.language == "native" && m.abi == "native";
            !native || m.platforms.iter().any(|p| p.os == os && archs.contains(&p.arch.as_str()))
        })
        .map(|m| {
            let words = |pick: fn(&crate::website::Words) -> &Option<String>| {
                [lang.as_str(), "en"].iter().find_map(|l| m.locales.get(*l).and_then(|w| pick(w).clone()))
            };
            RemoteModule {
                title: words(|w| &w.title),
                description: words(|w| &w.description),
                // A link to the sources, where it has any.
                url: if m.repo.is_empty() {
                    String::new()
                } else {
                    format!("https://github.com/{}", m.repo)
                },
                by_name: true,
                // What an install fetches is this version, as published.
                release: Some(m.version.clone()),
                version: Some(m.version),
                name: m.name,
                repo: m.repo,
                capabilities: m.capabilities,
                tags: m.tags,
                branch: None,
                commit: None,
            }
        })
        .collect();
    modules.sort_by(|a, b| a.name.cmp(&b.name));
    Tried::Website(modules)
}

/// List the modules published under `org`, metadata included — sequential. The
/// GUI streams these in parallel instead (via the two functions above); this
/// stays for the CLI and tests.
pub fn list_org_modules(org: &str) -> Result<Vec<RemoteModule>> {
    let mut modules: Vec<RemoteModule> = list_org_module_repos(org)?
        .iter()
        .filter_map(fetch_remote_module)
        .collect();
    modules.sort_by(|a, b| a.name.cmp(&b.name));
    Ok(modules)
}

/// The short commit of `org/repo`'s `branch` tip on GitHub — the revision a
/// fresh install would fetch. `None` on any error.
fn fetch_latest_commit(org: &str, repo: &str, branch: &str) -> Option<String> {
    let url = crate::http::api(&format!("/repos/{org}/{repo}/commits/{branch}"));
    let body = conditional_get(&["-sSL"], Some("application/vnd.github+json"), &url)?;
    let json: serde_json::Value = serde_json::from_str(&body).ok()?;
    let sha = json.get("sha")?.as_str()?;
    Some(sha.chars().take(7).collect())
}

/// Fetch a module's translated `(title, description)` from its repo's
/// `locales/<lang>.toml` (`[module] title`/`description`) in a single request.
/// Either element is `None` if the module ships no such file (a 404 under `-f`)
/// or lacks that key — the caller then falls back to the manifest defaults.
fn fetch_locale_meta(
    org: &str,
    repo: &str,
    branch: &str,
    lang: &str,
) -> (Option<String>, Option<String>) {
    let get = || -> Option<(Option<String>, Option<String>)> {
        let url = crate::http::raw(&format!("/{org}/{repo}/{branch}/locales/{lang}.toml"));
        let out = crate::http::get(&["-fsSL"], None, &url).ok()?;
        if !out.status.success() {
            return None;
        }
        let text = String::from_utf8(out.stdout).ok()?;
        let val: toml::Value = toml::from_str(&text).ok()?;
        let module = val.get("module")?;
        let field = |k: &str| module.get(k).and_then(|v| v.as_str()).map(String::from);
        Some((field("title"), field("description")))
    };
    get().unwrap_or((None, None))
}

/// Fetch and parse `org/repo`'s root `limen.toml` at `branch` — a branch or a tag.
/// `None` if the repo has no manifest, it doesn't parse, or the fetch fails —
/// which also serves to exclude non-module repos.
fn fetch_manifest(org: &str, repo: &str, branch: &str) -> Option<limen_proto::Manifest> {
    let url = crate::http::raw(&format!("/{org}/{repo}/{branch}/limen.toml"));
    // raw.githubusercontent is a CDN (not the rate-limited API); auth is harmless
    // and lets private-repo manifests resolve too.
    let out = crate::http::get(&["-fsSL"], None, &url).ok()?;
    if !out.status.success() {
        return None;
    }
    let text = String::from_utf8(out.stdout).ok()?;
    toml::from_str::<limen_proto::Manifest>(&text).ok()
}

fn is_module(repo: &GhRepo) -> bool {
    if repo.topics.iter().any(|t| t == MODULE_TOPIC) {
        return true;
    }
    repo.name.starts_with("limen-") && !LIBRARY_REPOS.contains(&repo.name.as_str())
}
