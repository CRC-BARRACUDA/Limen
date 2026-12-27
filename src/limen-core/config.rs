//! Engine settings, persisted to `~/.limen/settings.json`.
//!
//! Everything has a sensible default, so the file is optional. Only fields the
//! user changes need to be present.
//!
//! The file says which version of Limen last wrote it (`version`). When that
//! is not this version — Limen was updated, or the file predates the field —
//! [`Config::load`] fills in every field the file lacks with its default and
//! writes the file back once, so the user can see (and edit) what the new
//! version reads. Values already there are kept as they are, and so are keys
//! this version does not know.

use std::collections::BTreeMap;
use std::path::PathBuf;

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::paths;

fn default_true() -> bool {
    true
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Config {
    /// The version of Limen that last wrote this file. Set on every save.
    #[serde(default)]
    pub version: Option<String>,

    /// Extra directories to search for modules, in addition to the default
    /// `~/.limen/modules`. Each entry may be a modules root (containing module
    /// subdirectories) or a single module directory.
    #[serde(default)]
    pub module_dirs: Vec<PathBuf>,

    /// Global UI scale, as a percentage (100 = default). 0/absent means default.
    #[serde(default)]
    pub ui_scale_percent: u32,

    /// Whether UI animations are enabled. Defaults to on.
    #[serde(default = "default_true")]
    pub animations: bool,

    /// Whether passing notices are shown in the corner. Defaults to on.
    #[serde(default = "default_true")]
    pub alerts: bool,

    /// UI language code (e.g. `"en"`, `"uk"`). Absent = detect from the OS locale,
    /// falling back to English.
    #[serde(default)]
    pub language: Option<String>,

    /// Modules the user marked as favourites, by name.
    ///
    /// Kept as a list rather than a flag on the module because a module is a
    /// directory on disk that installs, updates and is removed — it is not the
    /// place for a preference *about* it. A name that no longer resolves to an
    /// installed module is simply not shown; it is left in the file so that
    /// removing a module and putting it back does not silently lose the mark.
    #[serde(default)]
    pub favorites: Vec<String>,

    /// User-made categories: category name -> the modules in it.
    ///
    /// The grouping lives here rather than in each module's manifest because it
    /// is the operator's, not the author's: two people running the same fleet
    /// will group the same modules differently, and a category has to be able to
    /// hold modules from repositories that have never heard of each other.
    ///
    /// A `BTreeMap` so the file has a stable order and stops churning between
    /// saves, and so the menus list categories the same way every time.
    #[serde(default)]
    pub categories: BTreeMap<String, Vec<String>>,

    /// The platform's API root to sign in to (`https://auth…/api`). Absent =
    /// this build's [environment](crate::environment) — local for a debug
    /// build, production for a release one. `LIMEN_PLATFORM_URL` wins.
    #[serde(default)]
    pub platform_url: Option<String>,

    /// Limen's public OAuth2 client id on the platform. Absent = the one built
    /// in for that platform (production has one); with none, signing in is
    /// off. `LIMEN_PLATFORM_CLIENT_ID` wins.
    #[serde(default)]
    pub platform_client_id: Option<String>,

    /// Who is signed in, as the platform last said — shown at once on start,
    /// before the session is checked. Not a secret: the refresh token is in the
    /// OS keychain, never here.
    #[serde(default)]
    pub account: Option<crate::account::Account>,

    /// The Avatar Decoration service's API. Absent =
    /// this build's [environment](crate::environment). `LIMEN_AVATAR_URL` wins.
    #[serde(default)]
    pub avatar_url: Option<String>,

    /// The files host avatars and frames are served from. Absent =
    /// this build's [environment](crate::environment). `LIMEN_AVATAR_ASSET_BASE` wins.
    #[serde(default)]
    pub avatar_asset_base: Option<String>,

    /// The Limen website's API root (`https://limen…/api/v1`): where modules
    /// and Limen's own releases come from. Absent = this build's
    /// [environment](crate::environment). `LIMEN_WEBSITE_URL` wins.
    #[serde(default)]
    pub website_url: Option<String>,

    /// Lock the vault after this many minutes without use. Absent = 15;
    /// 0 = never.
    #[serde(default)]
    pub vault_lock_minutes: Option<u32>,

    /// Where the vault's key file was last, when it needs one — offered again
    /// at the next unlock. The path only: the file itself is never copied.
    #[serde(default)]
    pub vault_keyfile: Option<String>,

    /// The user's own OpenPGP key, by fingerprint: what reports and the like
    /// are signed with, through the installed GnuPG. Chosen on the OpenPGP
    /// page. Absent = none chosen.
    #[serde(default)]
    pub gpg_key: Option<String>,

    /// Which of that key's user ids to sign as, when it has several. Absent =
    /// its first.
    #[serde(default)]
    pub gpg_user_id: Option<String>,

    /// The `gpg` program to use, when it is not an installed one: a portable
    /// GnuPG, say. The path of the program itself. Absent = the installed one.
    #[serde(default)]
    pub gpg_path: Option<String>,

    /// Where several installed modules provide one capability — the team's
    /// `sysinfo` and an organization's fork of it — which of them runs:
    /// capability → the module, by what it goes by (`sysinfo`,
    /// `org1/sysinfo`). Only one can; with no choice made the team's does.
    /// A choice of a module that is no longer there is simply not used.
    #[serde(default)]
    pub providers: BTreeMap<String, String>,

    /// The workspace Limen works in — the window and `limen-cli` both: it
    /// decides which modules are offered, its private ones among them, and
    /// which versions. Absent = no workspace: the team's modules, as for
    /// somebody who is not signed in.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub workspace: Option<CurrentWorkspace>,
}

/// A workspace as the settings keep it: the id it is asked for by, and its
/// short name and its name as they were when it was chosen.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct CurrentWorkspace {
    pub id: String,
    #[serde(default)]
    pub slug: String,
    #[serde(default)]
    pub name: String,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            version: None,
            module_dirs: Vec::new(),
            ui_scale_percent: 0,
            animations: true,
            alerts: true,
            language: None,
            favorites: Vec::new(),
            categories: BTreeMap::new(),
            platform_url: None,
            platform_client_id: None,
            account: None,
            avatar_url: None,
            avatar_asset_base: None,
            website_url: None,
            vault_lock_minutes: None,
            vault_keyfile: None,
            gpg_key: None,
            gpg_user_id: None,
            gpg_path: None,
            providers: BTreeMap::new(),
            workspace: None,
        }
    }
}

/// Settings an older Limen kept that this one has no use for: where the
/// module list was read from on GitHub, the token for it, and whether the
/// website was asked at all. Modules come from the website only.
const GONE: [&str; 3] = ["github_token", "default_org", "use_website"];

/// Take what is [`GONE`] out of `raw`. The token is a secret: it does not
/// stay in the file because nothing reads it. Whether anything was there.
fn forget(raw: &mut Value) -> bool {
    let Some(file) = raw.as_object_mut() else {
        return false;
    };
    // Each of them, not only the first that is there.
    let before = file.len();
    for key in GONE {
        file.remove(key);
    }
    file.len() != before
}

/// This build's version, as the settings file records it.
pub const VERSION: &str = env!("CARGO_PKG_VERSION");

/// When `raw` was written by another version, add each field it lacks, with
/// the value `cfg` (what it loaded as) has for it — its default — and stamp it
/// with this version. Present keys, known or not, are left alone. Whether
/// anything changed.
fn upgrade(raw: &mut Value, cfg: &Config) -> Result<bool> {
    let Some(file) = raw.as_object_mut() else {
        return Ok(false);
    };
    if file.get("version").and_then(Value::as_str) == Some(VERSION) {
        return Ok(false);
    }
    if let Value::Object(full) = serde_json::to_value(cfg)? {
        for (key, value) in full {
            file.entry(key).or_insert(value);
        }
    }
    file.insert("version".into(), Value::from(VERSION));
    Ok(true)
}

fn write(raw: &Value) -> Result<()> {
    let path = paths::settings_path();
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)
            .with_context(|| format!("creating {}", parent.display()))?;
    }
    let text = serde_json::to_string_pretty(raw)?;
    std::fs::write(&path, text).with_context(|| format!("writing {}", path.display()))
}

impl Config {
    /// Load settings, or defaults if the file is absent. The first load after
    /// an update fills in the fields the file lacks and writes it back.
    pub fn load() -> Result<Self> {
        let path = paths::settings_path();
        if !path.exists() {
            return Ok(Self::default());
        }
        let text = std::fs::read_to_string(&path)
            .with_context(|| format!("reading {}", path.display()))?;
        let mut raw: Value =
            serde_json::from_str(&text).with_context(|| format!("parsing {}", path.display()))?;
        let cfg: Self =
            serde_json::from_value(raw.clone()).with_context(|| format!("parsing {}", path.display()))?;
        let forgot = forget(&mut raw);
        if upgrade(&mut raw, &cfg)? || forgot {
            // Settings that load but cannot be written back are still settings.
            let _ = write(&raw);
        }
        Ok(cfg)
    }

    /// [`Config::providers`] as the file has them now, read without the
    /// file being touched: for the loader, which looks at the settings on
    /// every start and must never be what rewrites them. A file that is
    /// not there, or cannot be read, chooses nothing.
    pub fn chosen_providers() -> BTreeMap<String, String> {
        let Ok(text) = std::fs::read_to_string(paths::settings_path()) else {
            return BTreeMap::new();
        };
        let Ok(raw) = serde_json::from_str::<Value>(&text) else {
            return BTreeMap::new();
        };
        raw.get("providers")
            .and_then(Value::as_object)
            .map(|chosen| {
                chosen
                    .iter()
                    .filter_map(|(capability, module)| {
                        Some((capability.clone(), module.as_str()?.to_string()))
                    })
                    .collect()
            })
            .unwrap_or_default()
    }

    /// Write settings back to `~/.limen/settings.json`, stamped with this
    /// version.
    pub fn save(&self) -> Result<()> {
        let mut raw = serde_json::to_value(self)?;
        raw["version"] = Value::from(VERSION);
        write(&raw)
    }

    /// The website's API root, without a trailing `/`. `LIMEN_WEBSITE_URL`
    /// in the environment wins over the settings, and those over this
    /// build's environment. Always one: there is nothing to turn off.
    pub fn website_api(&self) -> Option<String> {
        self.website_api_with(std::env::var("LIMEN_WEBSITE_URL").ok())
    }

    /// [`Config::website_api`], given what the environment variable holds.
    #[doc(hidden)]
    pub fn website_api_with(&self, variable: Option<String>) -> Option<String> {
        let set = |v: Option<String>| v.map(|v| v.trim().to_string()).filter(|v| !v.is_empty());
        let url = set(variable)
            .or_else(|| set(self.website_url.clone()))
            .unwrap_or_else(|| crate::environment::current().website_api.to_string());
        Some(url.trim_end_matches('/').to_string())
    }

    /// The directories to search for modules, in the order that decides
    /// which of two copies of one module runs: the user's own in
    /// `modules/local/`, then the settings' `module_dirs` in their order,
    /// then what Limen installed. (`--modules-dir` comes before all of
    /// these and `./modules` after: both are the caller's to add.)
    pub fn search_dirs(&self) -> Vec<PathBuf> {
        let mut dirs = vec![paths::modules_dir().join("local")];
        dirs.extend(self.module_dirs.iter().cloned());
        dirs.push(paths::modules_dir());
        dirs
    }
}
