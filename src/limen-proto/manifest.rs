//! The `limen.toml` manifest schema.
//!
//! Every module ships a `limen.toml` declaring who it is, how to launch it, the
//! capabilities it **provides**, and the capabilities it **requires** from other
//! modules. The host reads these to build the dependency graph and to wire the
//! capability broker, so a module never needs to know *how* its dependencies are
//! implemented — only which capabilities it needs.
//!
//! ```toml
//! [module]
//! name = "usb"
//! version = "0.1.0"
//! language = "python"     # python | lua | js | native
//! entry = "main.py"
//! abi = "rpc"             # rpc (default, over stdio) | native (in-process C-ABI)
//! os = ["windows"]        # optional; omitted = every platform
//!
//! [provides]
//! capabilities = ["usb.enumerate"]
//!
//! [requires.capabilities]
//! "crowdstrike.rtr" = ">=1.0"
//! ```

use std::collections::BTreeMap;
use std::path::Path;

use anyhow::Context;
use serde::Deserialize;

/// The implementation language of a module. Determines how the host launches it
/// (which interpreter, or run the native binary/library directly).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Language {
    Python,
    Lua,
    Js,
    /// A compiled artifact (Rust, C, Go, …) — a self-contained executable when
    /// `abi = "rpc"`, or a dynamic library when `abi = "native"`.
    Native,
}

/// How the host talks to the module.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum Abi {
    /// JSON-RPC over stdio in a child process (the safe, language-agnostic
    /// default — the only transport wired up in Phase 1).
    #[default]
    Rpc,
    /// In-process dynamic library exposing Limen's stable C ABI (Phase 2).
    Native,
}

/// The `[module]` table.
#[derive(Debug, Clone, Deserialize)]
pub struct ModuleMeta {
    pub name: String,
    pub version: String,
    pub language: Language,
    /// Path to the entry point, relative to the manifest's directory (a script
    /// for interpreted languages, a binary/library name for `native`).
    pub entry: String,
    #[serde(default)]
    pub abi: Abi,
    /// A pretty display name for the module list (the default/English one;
    /// localizable via `locales/<lang>.toml` `[module] title`). Falls back to
    /// `name` (the identifier) when absent.
    #[serde(default)]
    pub display_name: Option<String>,
    /// One-line human description (shown in the module list).
    #[serde(default)]
    pub description: Option<String>,
    /// Module authors (shown in the module list).
    #[serde(default)]
    pub authors: Vec<String>,
    /// Free-form tags for grouping and filtering in the module manager, e.g.
    /// `["security", "inventory", "ukraine"]`. Lowercase single words by
    /// convention; the manager matches them in its search box and lets the user
    /// click one to filter by it.
    #[serde(default)]
    pub tags: Vec<String>,
    /// The module's GitHub repo (`owner/repo` or a full URL), for the
    /// "view on GitHub" action in the module list.
    #[serde(default)]
    pub repo: Option<String>,
    /// The platforms this module runs on, spelled as [`std::env::consts::OS`]
    /// does: `"windows"`, `"linux"`, `"macos"`. Empty — the default, and what a
    /// module that says nothing gets — means every platform.
    ///
    /// Declaring this is not a hint, it is a filter: the host drops a module
    /// that does not name the platform it finds itself on, so it never reaches
    /// the module manager, the tabs, or the dependency graph. A module whose
    /// subject exists on one OS only is the case for it — one that reads the
    /// Windows licensing store answers with an empty list elsewhere, which a
    /// user reads as "nothing is licensed" rather than "wrong machine".
    #[serde(default)]
    pub os: Vec<String>,
    /// Which Limen the module needs: a version requirement, as Rust's
    /// `semver` reads one — `limen = ">=1.0.0"`. None, the default, means
    /// any.
    ///
    /// A module that needs another Limen than the one that reads this is
    /// not installed, not offered as an update and not loaded, and it is
    /// said which Limen it needs ([`ModuleMeta::needs_another_limen`]).
    #[serde(default)]
    pub limen: Option<String>,
}

/// The version of this Limen.
pub fn limen_version() -> String {
    LIMEN_VERSION
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .clone()
        .unwrap_or_else(|| env!("CARGO_PKG_VERSION").to_string())
}

static LIMEN_VERSION: std::sync::Mutex<Option<String>> = std::sync::Mutex::new(None);

/// Say that this Limen is of another version than the one it was built as
/// (`None`: as built). For tests: nothing else calls it.
#[doc(hidden)]
pub fn set_limen_version(version: Option<&str>) {
    *LIMEN_VERSION.lock().unwrap_or_else(|e| e.into_inner()) = version.map(str::to_string);
}

/// Whether a Limen of version `limen` is one that `requirement` — a
/// module's `limen` — asks for.
///
/// A pre-release of Limen counts as its release: 1.0.0-rc.1 is 1.0.0 here,
/// so that a module made for 1.0.0 runs on the builds that lead up to it.
/// An error is a requirement, or a version, that cannot be read.
pub fn limen_satisfies(requirement: &str, limen: &str) -> Result<bool, String> {
    let wanted = semver::VersionReq::parse(requirement.trim())
        .map_err(|e| format!("{requirement:?} is not a version requirement ({e})"))?;
    let mut version = semver::Version::parse(limen.trim())
        .map_err(|e| format!("{limen:?} is not a version ({e})"))?;
    version.pre = semver::Prerelease::EMPTY;
    version.build = semver::BuildMetadata::EMPTY;
    Ok(wanted.matches(&version))
}

/// What there is to say when a module that asks for the Limen `requirement`
/// meets this one, and this is not it: "needs Limen >=1.2.0; this is Limen
/// 1.0.0". `None` when this Limen will do — or nothing was asked for.
pub fn needs_another_limen(requirement: Option<&str>) -> Option<String> {
    let requirement = requirement?;
    let limen = limen_version();
    match limen_satisfies(requirement, &limen) {
        Ok(true) => None,
        Ok(false) => Some(format!(
            "needs Limen {}; this is Limen {limen}",
            requirement.trim()
        )),
        // What cannot be read cannot be met: not run on a guess.
        Err(why) => Some(format!(
            "says which Limen it needs in a way this Limen ({limen}) cannot read: {why}"
        )),
    }
}

impl ModuleMeta {
    /// Why this Limen is not one the module runs on, if it is not:
    /// "sysinfo 2.0.0 needs Limen >=1.2.0; this is Limen 1.0.0".
    pub fn needs_another_limen(&self) -> Option<String> {
        needs_another_limen(self.limen.as_deref())
            .map(|why| format!("{} {} {why}", self.name, self.version))
    }

    /// Whether this module runs on `os` — a [`std::env::consts::OS`] value.
    /// A module that named no platforms runs everywhere.
    pub fn runs_on(&self, os: &str) -> bool {
        self.os.is_empty() || self.os.iter().any(|d| os_matches(d, os))
    }

    /// Whether it runs on the platform this binary was built for.
    pub fn runs_here(&self) -> bool {
        self.runs_on(std::env::consts::OS)
    }
}

/// Whether a manifest's declared platform names the running one. Public
/// because two crates decide this — the manifest schema here, and the host's
/// spec — and a rule spelled twice is a rule that drifts.
pub fn os_matches(declared: &str, os: &str) -> bool {
    normalise_os(declared) == os
}

/// The spellings a manifest author actually writes, mapped onto the ones
/// [`std::env::consts::OS`] uses. Matching the constant exactly would be the
/// simpler rule, but it fails silently — `os = ["Windows"]` would drop the
/// module on every platform including Windows, and nothing would say why.
/// macOS is where the variety is real: Rust's name, Apple's, and the kernel's
/// all name one platform.
fn normalise_os(name: &str) -> String {
    match name.trim().to_ascii_lowercase().as_str() {
        "macos" | "mac" | "osx" | "darwin" => "macos".to_string(),
        "win" | "win32" | "windows" => "windows".to_string(),
        other => other.to_string(),
    }
}

/// The `[provides]` table.
#[derive(Debug, Clone, Default, Deserialize)]
pub struct Provides {
    #[serde(default)]
    pub capabilities: Vec<String>,
}

/// The `[requires]` table. `capabilities` maps a capability name to a semver
/// requirement string (e.g. `">=1.0"`). This is *runtime* wiring — the host
/// matches it against whatever modules are installed.
#[derive(Debug, Clone, Default, Deserialize)]
pub struct Requires {
    #[serde(default)]
    pub capabilities: BTreeMap<String, String>,
}

/// A `[dependencies]` entry: which *package* to install so a required capability
/// is present. Distinct from `[requires.capabilities]` (runtime): this is what
/// the GitHub manager resolves and downloads. Either a short git ref string
/// (`"owner/repo@1.2.0"`) or a detailed table.
#[derive(Debug, Clone, Deserialize)]
#[serde(untagged)]
pub enum DepSpec {
    /// Shorthand git ref: `"owner/repo"` or `"owner/repo@version"`.
    Short(String),
    Detailed(DetailedDep),
}

/// The table form of a dependency. Exactly one of `repo` (GitHub) or `path`
/// (local, resolved relative to the depending module) should be set.
#[derive(Debug, Clone, Default, Deserialize)]
pub struct DetailedDep {
    #[serde(default)]
    pub repo: Option<String>,
    #[serde(default)]
    pub path: Option<String>,
    #[serde(default)]
    pub version: Option<String>,
}

/// The `[optional]` table: what a module can use but does not need.
///
/// `capabilities` is the runtime half, as in `[requires]`: a capability and the
/// version of it the module can work with. `dependencies` is the other half —
/// where a provider of it comes from — and is what lets the host *offer* the
/// module, rather than leave the user to work out which one was meant:
///
/// ```toml
/// [optional.capabilities]
/// "report.build" = ">=0.1"
///
/// [optional.dependencies]
/// report = "CRC-BARRACUDA/limen-report"
/// ```
///
/// Nothing here is installed with the module. It is installed when the user
/// presses a button that needs it and says yes.
#[derive(Debug, Clone, Default, Deserialize)]
pub struct Optional {
    #[serde(default)]
    pub capabilities: BTreeMap<String, String>,
    /// Keyed by module name, as `[dependencies]` is.
    #[serde(default)]
    pub dependencies: BTreeMap<String, OptionalDep>,
}

/// An `[optional.dependencies]` entry. The forms of [`DepSpec`], and one thing
/// more in the table form: which optional capabilities this module is for.
#[derive(Debug, Clone, Deserialize)]
#[serde(untagged)]
pub enum OptionalDep {
    /// Shorthand git ref: `"owner/repo"` or `"owner/repo@version"`.
    Short(String),
    Detailed(DetailedOptionalDep),
}

/// The table form of an optional dependency.
#[derive(Debug, Clone, Default, Deserialize)]
pub struct DetailedOptionalDep {
    #[serde(default)]
    pub repo: Option<String>,
    #[serde(default)]
    pub path: Option<String>,
    #[serde(default)]
    pub version: Option<String>,
    /// The optional capabilities this module is installed for. A module with
    /// one optional function has no need of it; one with several says here
    /// which module each of them wants, so that asking for a report does not
    /// offer the antivirus lookup too.
    #[serde(default)]
    pub provides: Vec<String>,
}

impl OptionalDep {
    /// Where to install it from, in the shape the package manager reads.
    pub fn dep(&self) -> DepSpec {
        match self {
            OptionalDep::Short(s) => DepSpec::Short(s.clone()),
            OptionalDep::Detailed(d) => DepSpec::Detailed(DetailedDep {
                repo: d.repo.clone(),
                path: d.path.clone(),
                version: d.version.clone(),
            }),
        }
    }

    /// The capabilities it was named for; empty when it named none.
    pub fn provides(&self) -> &[String] {
        match self {
            OptionalDep::Short(_) => &[],
            OptionalDep::Detailed(d) => &d.provides,
        }
    }

    /// The source as the user would recognise it: the repository, or the path.
    pub fn source(&self) -> String {
        match self {
            OptionalDep::Short(s) => s.clone(),
            OptionalDep::Detailed(d) => {
                d.repo.clone().or_else(|| d.path.clone()).unwrap_or_default()
            }
        }
    }
}

/// Which of `deps` to install so that `capability` is provided: the entries
/// that name it, or — when none does — the entries that name nothing.
pub fn optional_deps_for<'a>(
    deps: &'a BTreeMap<String, OptionalDep>,
    capability: &str,
) -> Vec<(&'a String, &'a OptionalDep)> {
    let named: Vec<_> =
        deps.iter().filter(|(_, d)| d.provides().iter().any(|c| c == capability)).collect();
    if !named.is_empty() {
        return named;
    }
    deps.iter().filter(|(_, d)| d.provides().is_empty()).collect()
}

/// The `[permissions]` table — what a module declares it needs to do. The host
/// surfaces these for consent before running untrusted (e.g. GitHub-sourced)
/// code, given that a module can execute scripts across a fleet.
#[derive(Debug, Clone, Default, Deserialize)]
pub struct Permissions {
    /// Hosts/domains the module may reach over the network.
    #[serde(default)]
    pub network: Vec<String>,
    /// Filesystem paths the module may touch.
    #[serde(default)]
    pub filesystem: Vec<String>,
    /// May execute scripts on managed fleet hosts.
    #[serde(default)]
    pub run_hosts: bool,
    /// May spawn local subprocesses.
    #[serde(default)]
    pub subprocess: bool,
    /// The whole module requires elevated / administrator privileges (every
    /// method is gated). For finer control, use `elevated_methods` instead.
    #[serde(default)]
    pub admin: bool,
    /// Specific method names that require the user's approval before they run
    /// (e.g. `["restart_service"]`). The rest of the module runs freely; the
    /// consent prompt only appears when one of these is actually invoked.
    #[serde(default)]
    pub elevated_methods: Vec<String>,
    /// Some of the module's methods may need elevated / administrator privileges
    /// **on the host running Limen** to work fully (e.g. reading protected system
    /// state). This is purely a heads-up the UI surfaces — it does not gate,
    /// prompt, or list which methods. (Scripts run on *remote* fleet hosts via
    /// RTR are not this: they run elevated on the remote machine, not the host.)
    #[serde(default)]
    pub may_require_admin: bool,
    /// May ask the host to run a command with administrator / root privileges,
    /// via `host.elevate`.
    ///
    /// Declared separately from [`subprocess`](Self::subprocess) because it is a
    /// different thing to consent to: a module that may spawn processes runs
    /// them as you, while this one asks the operating system to run something as
    /// root. The host refuses `host.elevate` unless this is set, so a module
    /// cannot reach for it without having said so where the user can read it.
    #[serde(default)]
    pub elevate: bool,
    /// May keep secrets — tokens, passwords — in Limen's vault, through
    /// `host.secret_*`. Each module has a compartment of its own and reaches
    /// nothing else; the host refuses the calls unless this is set.
    #[serde(default)]
    pub secrets: bool,
    /// May have files signed with the user's own OpenPGP key, through
    /// `host.gpg_sign_file` — only files the user chose a place for through
    /// this module's save dialog. The key stays with the user's GnuPG; the
    /// host refuses the call unless this is set.
    #[serde(default)]
    pub gpg: bool,
}

impl Permissions {
    /// Whether any declared permission is security-relevant (worth consenting to).
    pub fn sensitive(&self) -> bool {
        self.admin
            || self.elevate
            || self.secrets
            || self.gpg
            || self.run_hosts
            || self.subprocess
            || !self.elevated_methods.is_empty()
            || !self.network.is_empty()
            || !self.filesystem.is_empty()
    }

    /// Whether invoking `method` needs the user's approval: the whole module is
    /// admin-gated, or the method is explicitly listed as elevated.
    pub fn method_needs_consent(&self, method: &str) -> bool {
        self.admin || self.elevated_methods.iter().any(|m| m == method)
    }

    /// Human-readable descriptions of what the module is asking for. The most
    /// sensitive (admin) is listed first.
    pub fn summary(&self) -> Vec<String> {
        let mut out = Vec::new();
        if self.admin {
            out.push("administrator privileges".to_string());
        }
        if self.run_hosts {
            out.push("execute on fleet hosts".to_string());
        }
        if self.subprocess {
            out.push("spawn local processes".to_string());
        }
        if self.elevate {
            // Worded so it reads as what it is on the consent screen: the module
            // does not become root, it asks the OS to run something as root.
            out.push("run commands as administrator".to_string());
        }
        if self.secrets {
            out.push("keep secrets in Limen's vault".to_string());
        }
        if self.gpg {
            out.push("sign files you save with your OpenPGP key".to_string());
        }
        if !self.network.is_empty() {
            out.push(format!("network: {}", self.network.join(", ")));
        }
        if !self.filesystem.is_empty() {
            out.push(format!("filesystem: {}", self.filesystem.join(", ")));
        }
        out
    }
}

/// A parsed `limen.toml`.
#[derive(Debug, Clone, Deserialize)]
pub struct Manifest {
    pub module: ModuleMeta,
    #[serde(default)]
    pub provides: Provides,
    #[serde(default)]
    pub requires: Requires,
    /// Capabilities this module can *optionally* use if a provider is present —
    /// soft dependencies. Absent providers never block the module; it simply
    /// lights up the extra feature when one is loaded (`[optional.capabilities]`)
    /// — and where to get a provider when none is (`[optional.dependencies]`).
    #[serde(default)]
    pub optional: Optional,
    /// Packages to install (the manager's download graph). Keyed by module name.
    #[serde(default)]
    pub dependencies: BTreeMap<String, DepSpec>,
    /// What the module is permitted to do (surfaced for consent).
    #[serde(default)]
    pub permissions: Permissions,
}

impl Manifest {
    pub fn from_toml_str(s: &str) -> anyhow::Result<Self> {
        toml::from_str(s).context("parsing limen.toml")
    }

    /// Read and parse `<dir>/limen.toml`.
    pub fn from_dir(dir: &Path) -> anyhow::Result<Self> {
        let path = dir.join("limen.toml");
        let text = std::fs::read_to_string(&path)
            .with_context(|| format!("reading {}", path.display()))?;
        Self::from_toml_str(&text)
    }
}

/// A `[module]` field (`title` / `description`) translated for `lang`, read from
/// the module's own catalog. `None` for `"en"` (the manifest's own language) or
/// when no such file/key exists — the caller then keeps the manifest default.
///
/// Two places, because modules keep their catalogs in either: `resources/locales/`
/// is where a module that separates sources from data puts them, and `locales/`
/// is where the earlier ones do. A module's *own* screens are unaffected by the
/// difference — it embeds its catalog with `include_str!` at compile time — so a
/// module that moved its files would go on translating everything it draws while
/// its card silently reverted to English, which is a confusing way to find out.
fn localized_module_field(dir: &Path, lang: &str, field: &str) -> Option<String> {
    if lang == "en" {
        return None;
    }
    let name = format!("{lang}.toml");
    let text = std::fs::read_to_string(dir.join("resources").join("locales").join(&name))
        .or_else(|_| std::fs::read_to_string(dir.join("locales").join(&name)))
        .ok()?;
    let val: toml::Value = toml::from_str(&text).ok()?;
    val.get("module")?.get(field)?.as_str().map(str::to_string)
}

/// A module's card **description** translated for `lang` (falls back to the
/// manifest's default `description`).
pub fn localized_description(dir: &Path, lang: &str) -> Option<String> {
    localized_module_field(dir, lang, "description")
}

/// A module's card **display title** translated for `lang` (falls back to the
/// manifest's `display_name`, then its `name`).
pub fn localized_title(dir: &Path, lang: &str) -> Option<String> {
    localized_module_field(dir, lang, "title")
}
