//! What a module is: its manifest read into a spec, and the order they load in.

use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use anyhow::{anyhow, bail, Result};
use limen_proto::{Abi, Language, Manifest, Permissions};


/// How a module is launched, chosen from its manifest.
#[derive(Debug, Clone)]
pub enum Launch {
    /// A scripted module: run `<interpreter> <script>`. The interpreter is
    /// resolved at start time (bundled or system), so a missing interpreter is
    /// non-fatal — the module is skipped and Quick Setup is offered.
    Script {
        runtime: crate::runtimes::Runtime,
        script: String,
    },
    /// A compiled binary that speaks JSON-RPC over stdio (path to run).
    Binary(String),
    /// A dynamic library loaded in-process (path to the `.so`/`.dll`/`.dylib`).
    Native(String),
    /// The manifest read, but there is nothing to launch — the library was not
    /// built, the entry names a file that is not there. The module is still
    /// listed, because a module the user installed and cannot see is worse than
    /// one that says why it will not run.
    Unavailable(String),
}

/// Everything the host needs to launch and wire one module — derived from its
/// `limen.toml`.
#[derive(Debug, Clone)]
pub struct ModuleSpec {
    /// What the module goes by in Limen, and what everything of its own is
    /// kept under — its secrets, its data, its approval. The name its
    /// manifest gives, for the team's modules and the user's own; an
    /// organization's module goes by owner and name, `org1/sysinfo`, so that
    /// it is never taken for the team's `sysinfo` or another organization's.
    pub name: String,
    /// The organization whose module this is; `None` for the team's and the
    /// user's own.
    pub owner: Option<String>,
    /// Pretty display name for the module list (falls back to `name`).
    pub display_name: Option<String>,
    pub version: String,
    /// One-line human description.
    pub description: Option<String>,
    /// Module authors.
    pub authors: Vec<String>,
    /// Free-form tags for grouping/filtering in the module manager.
    pub tags: Vec<String>,
    /// GitHub repo (`owner/repo` or full URL), if the module has one.
    pub repo: Option<String>,
    /// Platforms the module declared it runs on (empty = all). Carried so the
    /// decision is inspectable rather than made and forgotten at discovery.
    pub os: Vec<String>,
    pub capabilities: Vec<String>,
    /// capability -> semver requirement (hard dependencies).
    pub requires: BTreeMap<String, String>,
    /// Optional capabilities: used if a provider is loaded, never required.
    pub optional: BTreeMap<String, String>,
    /// Where a provider of an optional capability comes from, by module name.
    /// Never installed with the module — offered when a button needs it.
    pub optional_deps: BTreeMap<String, limen_proto::OptionalDep>,
    /// What the module declares it needs to do.
    pub permissions: Permissions,
    /// Implementation language (selects the SDK search-path env on spawn).
    pub language: Language,
    /// How to launch this module.
    pub launch: Launch,
    /// Working directory (the module's own folder).
    pub cwd: PathBuf,
}

impl ModuleSpec {
    /// Build a spec from the `limen.toml` in `dir`: the team's module, or
    /// the user's own.
    pub fn from_manifest_dir(dir: &Path) -> Result<Self> {
        Self::from_manifest_dir_of(dir, None)
    }

    /// Build a spec from the `limen.toml` in `dir`, the module being
    /// `owner`'s — an organization's — or, with none, the team's or the
    /// user's own. Whose it is comes from where Limen installed it, never
    /// from what the module says of itself.
    pub fn from_manifest_dir_of(dir: &Path, owner: Option<&str>) -> Result<Self> {
        let manifest = Manifest::from_dir(dir)?;
        if let Some(owner) = owner {
            // Each half is one plain word: together they are a name no
            // module's own name can be, and a folder's name twice over.
            let plain = |s: &str| {
                !s.is_empty()
                    && s.chars()
                        .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
                    && s.chars().next().is_some_and(|c| c.is_ascii_alphanumeric())
            };
            if !plain(owner) || !plain(&manifest.module.name) {
                bail!(
                    "{:?} of {owner:?} cannot be loaded: an owner and a module's name are letters, \
                     digits, '-', '_' and '.'",
                    manifest.module.name
                );
            }
        }
        // A module that cannot be launched is still a module. Failing here
        // would abort the whole load — one un-built folder among ten and the
        // app has no modules at all — so the reason is carried on the spec and
        // surfaced when the user opens it.
        // And so is one that needs another Limen than this: it is listed,
        // never started, and says which Limen it needs.
        let launch = match manifest.module.needs_another_limen() {
            Some(why) => {
                Launch::Unavailable(format!("{why}. It was not loaded; update Limen to use it"))
            }
            None => build_launch(dir, &manifest)
                .unwrap_or_else(|e| Launch::Unavailable(format!("{e:#}"))),
        };
        Ok(Self {
            name: match owner {
                Some(owner) => format!("{owner}/{}", manifest.module.name),
                None => manifest.module.name,
            },
            owner: owner.map(str::to_string),
            display_name: manifest.module.display_name,
            version: manifest.module.version,
            description: manifest.module.description,
            authors: manifest.module.authors,
            tags: manifest.module.tags,
            repo: manifest.module.repo,
            os: manifest.module.os,
            capabilities: manifest.provides.capabilities,
            requires: manifest.requires.capabilities,
            optional: manifest.optional.capabilities,
            optional_deps: manifest.optional.dependencies,
            permissions: manifest.permissions,
            language: manifest.module.language,
            launch,
            cwd: dir.to_path_buf(),
        })
    }

    /// The name the module's own manifest gives it: `sysinfo` of
    /// `org1/sysinfo`.
    pub fn manifest_name(&self) -> &str {
        match &self.owner {
            Some(_) => self.name.rsplit('/').next().unwrap_or(&self.name),
            None => &self.name,
        }
    }

    /// Whether this module is loaded in-process as a dynamic library. Such
    /// modules can't hot-swap their code, so updating one needs an app restart.
    pub fn is_native_lib(&self) -> bool {
        matches!(self.launch, Launch::Native(_))
    }

    /// Whether this module runs on the platform Limen is running on. A module
    /// that named no platforms runs everywhere; one that named some and not
    /// this one is dropped at discovery, never listed and never started.
    pub fn runs_here(&self) -> bool {
        self.os.is_empty()
            || self
                .os
                .iter()
                .any(|d| limen_proto::os_matches(d, std::env::consts::OS))
    }
}

/// Whether `capability` is there for `owner` to use: provided by a module that
/// is running, in a version `owner` said it can work with.
///
/// `loaded` is what is running, not what is installed — a provider that is on
/// disk and failed to start provides nothing. A requirement that does not parse
/// is not held against the user: the capability counts as met.
pub fn optional_met(
    owner: Option<&ModuleSpec>,
    capability: &str,
    specs: &[ModuleSpec],
    loaded: &std::collections::HashSet<String>,
) -> bool {
    if !loaded.contains(capability) {
        return false;
    }
    let Some(req) = owner.and_then(|o| o.optional.get(capability)) else {
        return true;
    };
    let Some(provider) = specs.iter().find(|s| s.capabilities.iter().any(|c| c == capability))
    else {
        return true;
    };
    match (semver::VersionReq::parse(req), semver::Version::parse(&provider.version)) {
        (Ok(req), Ok(have)) => req.matches(&have),
        _ => true,
    }
}

/// Decide how to launch a module. `native` + `abi = "native"` loads in-process;
/// everything else (scripted languages, and compiled binaries with `abi = rpc`)
/// runs as a subprocess.
pub(crate) fn build_launch(dir: &Path, manifest: &Manifest) -> Result<Launch> {
    // What is started is a file of the module: the files the user approved,
    // by their digest. An `entry` that leads out of the module's directory
    // would start something else under the module's name.
    let entry = Path::new(&manifest.module.entry);
    let inside = entry.components().next().is_some()
        && entry
            .components()
            .all(|part| matches!(part, std::path::Component::Normal(_)))
        && !manifest.module.entry.contains(['\\', ':']);
    if !inside {
        bail!(
            "{}: its entry, {:?}, is not a file inside the module",
            manifest.module.name,
            manifest.module.entry
        );
    }
    match (manifest.module.language, manifest.module.abi) {
        (Language::Native, Abi::Native) => Ok(Launch::Native(native_library(
            dir,
            &manifest.module.entry,
            &crate::sdk::limen_home(),
        )?)),
        (Language::Native, _) => {
            // A compiled binary that speaks RPC over stdio.
            Ok(Launch::Binary(resolve_native(dir, &manifest.module.entry)?))
        }
        (lang, _) => {
            // A scripted module: remember its runtime + script; resolve the
            // interpreter at start time.
            let runtime = crate::runtimes::Runtime::for_language(lang)
                .ok_or_else(|| anyhow!("unsupported scripted language for {}", manifest.module.name))?;
            let script = abspath(dir.join(&manifest.module.entry));
            Ok(Launch::Script { runtime, script })
        }
    }
}

/// Whether the module in `dir` is one Limen installed, `home` being Limen's
/// folder: under `<home>/modules/`, and not in `local/` there, which holds
/// the user's own. Anything outside `<home>/modules/` — a search directory
/// of the user's, a module being written — is the user's own too.
pub(crate) fn installed_by_limen(dir: &Path, home: &Path) -> bool {
    let whole = |p: &Path| {
        p.canonicalize()
            .unwrap_or_else(|_| PathBuf::from(abspath(p.to_path_buf())))
    };
    let modules = whole(&home.join("modules"));
    match whole(dir).strip_prefix(&modules) {
        Ok(inside) => inside
            .components()
            .next()
            .is_some_and(|owner| owner.as_os_str() != "local"),
        Err(_) => false,
    }
}

/// Locate a native module's **dynamic library**, trying the platform's
/// `lib<name>.so` / `<name>.dll` conventions next to the manifest, then — for
/// the user's own modules only — in the module's build output, then next to
/// the host binary.
///
/// A module Limen installed has its library beside its manifest: the file
/// the website published for this machine, checked against its signature
/// and on record in the lockfile's digest. Its `target/` is in no digest
/// and under no signature, so a library found there would be loaded as the
/// team's without being it: it is not looked for. `home` is Limen's folder,
/// by which the two are told apart ([`installed_by_limen`]).
#[doc(hidden)]
pub fn native_library(dir: &Path, entry: &str, home: &Path) -> Result<String> {
    let candidates = [
        entry.to_string(),
        format!(
            "{}{entry}{}",
            std::env::consts::DLL_PREFIX,
            std::env::consts::DLL_SUFFIX
        ),
        format!("{entry}{}", std::env::consts::DLL_SUFFIX),
    ];

    // A module is an independent crate: its `cargo build` puts the library in
    // its own target/. Search (in order) the module dir, its build output —
    // the user's own modules only — then next to the host binary.
    let installed = installed_by_limen(dir, home);
    let mut bases: Vec<PathBuf> = vec![dir.to_path_buf()];
    if !installed {
        bases.push(dir.join("target").join("debug"));
        bases.push(dir.join("target").join("release"));
    }
    if let Ok(exe) = std::env::current_exe()
        && let Some(exe_dir) = exe.parent() {
            bases.push(exe_dir.to_path_buf());
        }

    for base in &bases {
        for name in &candidates {
            let p = base.join(name);
            if p.exists() {
                return Ok(abspath(p));
            }
        }
    }

    // Fallback: scan the dirs for any platform library whose name carries the
    // module's name — so a release-style asset dropped in as-is (e.g.
    // `limen-devices-0.3.0-linux-x86_64.so`) still resolves without renaming.
    // Prefer one that also names this arch (in case several are present).
    let suffix = std::env::consts::DLL_SUFFIX;
    let arch = std::env::consts::ARCH;
    for require_arch in [true, false] {
        for base in &bases {
            let Ok(entries) = std::fs::read_dir(base) else {
                continue;
            };
            for e in entries.flatten() {
                let name = e.file_name().to_string_lossy().into_owned();
                if name.ends_with(suffix)
                    && name.contains(entry)
                    && (!require_arch || name.contains(arch))
                {
                    return Ok(abspath(e.path()));
                }
            }
        }
    }

    if installed {
        bail!(
            "could not find the native library for {entry:?} beside the module's manifest: the \
             website has none for this machine, or it was removed. A library built in the module's \
             target/ is not loaded from a module Limen installed; to build it yourself, add the \
             sources as your own module (limen-cli add ./dir). (looked in {bases:?})"
        );
    }
    bail!("could not find native library for {entry:?} — did you `cargo build` the module? (looked in {bases:?})")
}

/// Make a path absolute (lexically, without touching the filesystem), falling
/// back to the original string if that fails.
pub(crate) fn abspath(p: PathBuf) -> String {
    std::path::absolute(&p)
        .unwrap_or(p)
        .to_string_lossy()
        .into_owned()
}

/// Locate a native (compiled) module's executable: next to its manifest, else
/// next to the host binary (where Cargo puts sibling binaries), else trust PATH.
pub(crate) fn resolve_native(dir: &Path, entry: &str) -> Result<String> {
    let candidates = [
        entry.to_string(),
        format!("{entry}{}", std::env::consts::EXE_SUFFIX),
    ];
    for name in &candidates {
        let p = dir.join(name);
        if p.exists() {
            return Ok(abspath(p));
        }
    }
    if let Ok(exe) = std::env::current_exe()
        && let Some(exe_dir) = exe.parent() {
            for name in &candidates {
                let p = exe_dir.join(name);
                if p.exists() {
                    return Ok(abspath(p));
                }
            }
        }
    Ok(entry.to_string())
}

/// Topologically sort modules so every provider starts before its dependents,
/// validating that each required capability exists and satisfies its semver
/// requirement. Rejects duplicate providers and dependency cycles.
/// Resolve module startup order. A module that can't be satisfied — a required
/// capability with no (working) provider, a semver mismatch, a duplicate
/// capability, or a dependency cycle — is **isolated**: recorded in the returned
/// `failed` map and excluded from the order, rather than failing the whole engine.
/// The returned specs include the failed modules (appended, unordered) so the GUI
/// still lists them and shows the reason in their tab.
/// Where two modules provide one capability, put the one the user chose
/// for it (`chosen`: capability → module) before the others, so that it is
/// the one [`resolve_order`] keeps. A choice of a module that is not here,
/// or does not provide the capability, changes nothing. `fixed` says which
/// modules stay where they are — one that is running is not put aside for
/// a choice made since.
pub(crate) fn put_chosen_first(
    specs: &mut Vec<ModuleSpec>,
    chosen: &BTreeMap<String, String>,
    fixed: impl Fn(&ModuleSpec) -> bool,
) {
    for (capability, module) in chosen {
        let provides = |s: &ModuleSpec| s.capabilities.iter().any(|c| c == capability);
        let Some(first) = specs.iter().position(provides) else {
            continue;
        };
        let Some(wanted) = specs.iter().position(|s| &s.name == module && provides(s)) else {
            continue;
        };
        if wanted > first && !fixed(&specs[first]) {
            let spec = specs.remove(wanted);
            specs.insert(first, spec);
        }
    }
}

/// Which of the organizations' modules that provide one capability holds
/// it. Neither an install nor an update moves a capability from one
/// organization's module to another's: only the user does. The user's own
/// choice, their own copy and the team's module come before any of this.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Held {
    /// This module holds it: it runs, the others do not.
    By(String),
    /// Its holder is installed and is not loaded — its version was
    /// revoked, say. The capability does not pass to another by itself.
    NotLoaded { holder: String, why: String },
    /// Several provide it and none holds it: none runs until the user
    /// chooses.
    Nobody,
}

/// Among the organizations' modules that provide a capability, put its
/// holder first (`held`: capability → who), so that it is the one
/// [`resolve_order`] keeps — and say why the others are put aside where
/// nobody is to run. A capability the user chose a module for, and one
/// that the team's module or the user's own provides, are left alone:
/// those come first whoever holds it. `fixed`: as for [`put_chosen_first`].
pub(crate) fn put_holders_first(
    specs: &mut Vec<ModuleSpec>,
    held: &BTreeMap<String, Held>,
    chosen: &BTreeMap<String, String>,
    fixed: impl Fn(&ModuleSpec) -> bool,
) -> HashMap<String, String> {
    let mut aside: HashMap<String, String> = HashMap::new();
    for (capability, held) in held {
        let provides = |s: &ModuleSpec| s.capabilities.iter().any(|c| c == capability);
        let is_chosen = chosen
            .get(capability)
            .is_some_and(|module| specs.iter().any(|s| &s.name == module && provides(s)));
        if is_chosen || specs.iter().any(|s| s.owner.is_none() && provides(s)) {
            continue;
        }
        let theirs: Vec<String> = specs
            .iter()
            .filter(|s| s.owner.is_some() && provides(s))
            .map(|s| s.name.clone())
            .collect();
        match held {
            Held::By(holder) => {
                let first = specs.iter().position(|s| s.owner.is_some() && provides(s));
                let at = specs.iter().position(|s| &s.name == holder && provides(s));
                if let (Some(first), Some(at)) = (first, at)
                    && at > first
                    && !fixed(&specs[first])
                {
                    let spec = specs.remove(at);
                    specs.insert(first, spec);
                }
            }
            Held::NotLoaded { holder, why } => {
                for name in &theirs {
                    aside.entry(name.clone()).or_insert_with(|| {
                        format!(
                            "capability {capability} is held by **{holder}**, which is not \
                             loaded: {why}. It does not pass to another module by itself. To \
                             run this one in its place: limen-cli prefer {name}"
                        )
                    });
                }
            }
            Held::Nobody if theirs.len() > 1 => {
                for name in &theirs {
                    let others: Vec<&str> = theirs
                        .iter()
                        .map(String::as_str)
                        .filter(|other| other != name)
                        .collect();
                    aside.entry(name.clone()).or_insert_with(|| {
                        format!(
                            "capability {capability} is also provided by {}, and none of \
                             them was chosen: none runs. To run this one: limen-cli prefer \
                             {name}",
                            others.join(", ")
                        )
                    });
                }
            }
            Held::Nobody => {}
        }
    }
    aside
}

/// Resolve the startup order. `aside`: the modules put aside beforehand, each
/// with why — they provide nothing, and are listed with the rest.
pub(crate) fn resolve_order(
    specs: &[ModuleSpec],
    aside: HashMap<String, String>,
) -> (Vec<ModuleSpec>, HashMap<String, String>) {
    let mut failed = aside;

    // capability -> index of the module providing it. A duplicate provider is a
    // conflict: keep the first, fail the later one — and say how the user
    // makes it the one that runs.
    let mut provider: HashMap<&str, usize> = HashMap::new();
    for (i, spec) in specs.iter().enumerate() {
        if failed.contains_key(&spec.name) {
            continue;
        }
        for cap in &spec.capabilities {
            match provider.get(cap.as_str()) {
                Some(prev) => {
                    failed.insert(
                        spec.name.clone(),
                        format!(
                            "capability {cap} is already provided by **{}**, and one module provides it \
                             at a time. To run this one in its place: limen-cli prefer {}",
                            specs[*prev].name, spec.name
                        ),
                    );
                }
                None => {
                    provider.insert(cap, i);
                }
            }
        }
    }

    // Fail any module whose requirements can't be met — repeat until stable, so a
    // failed provider cascades to everything that depends on it.
    loop {
        let mut changed = false;
        for spec in specs.iter() {
            if failed.contains_key(&spec.name) {
                continue;
            }
            let mut reason = None;
            for (cap, req) in &spec.requires {
                reason = match provider.get(cap.as_str()) {
                    None => Some(format!("requires capability **{cap}**, but no module provides it")),
                    Some(&j) if failed.contains_key(&specs[j].name) => {
                        Some(format!("requires {cap} from **{}**, which failed to load", specs[j].name))
                    }
                    Some(&j) => match (
                        semver::VersionReq::parse(req),
                        semver::Version::parse(&specs[j].version),
                    ) {
                        (Ok(rq), Ok(hv)) if !rq.matches(&hv) => Some(format!(
                            "requires {cap} {req}, but **{}** is v{}",
                            specs[j].name, specs[j].version
                        )),
                        (Err(_), _) => Some(format!("bad version requirement {req:?} for {cap}")),
                        (_, Err(_)) => Some(format!("**{}** has invalid version", specs[j].name)),
                        _ => None,
                    },
                };
                if reason.is_some() {
                    break;
                }
            }
            if let Some(r) = reason {
                failed.insert(spec.name.clone(), r);
                changed = true;
            }
        }
        if !changed {
            break;
        }
    }

    // Dependencies (among still-good modules), for the topological sort.
    let is_good = |i: usize, failed: &HashMap<String, String>| !failed.contains_key(&specs[i].name);
    let deps: Vec<Vec<usize>> = specs
        .iter()
        .enumerate()
        .map(|(i, spec)| {
            if !is_good(i, &failed) {
                return Vec::new();
            }
            spec.requires
                .keys()
                .filter_map(|cap| provider.get(cap.as_str()).copied())
                .filter(|&j| is_good(j, &failed))
                .collect()
        })
        .collect();

    // Kahn-style topo sort: emit a good module once all its deps are emitted.
    // Anything left over is in a cycle — fail it.
    let mut order_idx: Vec<usize> = Vec::new();
    let mut emitted: std::collections::HashSet<usize> = std::collections::HashSet::new();
    loop {
        let mut added = false;
        #[allow(clippy::needless_range_loop)]
        for i in 0..specs.len() {
            if !is_good(i, &failed) || emitted.contains(&i) {
                continue;
            }
            if deps[i].iter().all(|j| emitted.contains(j)) {
                order_idx.push(i);
                emitted.insert(i);
                added = true;
            }
        }
        if !added {
            break;
        }
    }
    for (i, spec) in specs.iter().enumerate() {
        if is_good(i, &failed) && !emitted.contains(&i) {
            failed.insert(spec.name.clone(), "part of a dependency cycle".to_string());
        }
    }

    // Good modules in dependency order, then the failed ones (still listed).
    let mut result: Vec<ModuleSpec> = order_idx.into_iter().map(|i| specs[i].clone()).collect();
    for spec in specs {
        if failed.contains_key(&spec.name) {
            result.push(spec.clone());
        }
    }
    (result, failed)
}

// --------------------------------------------------------------------------- //
// Language SDK injection.
//
// The scripted-language SDKs are embedded in the host binary and extracted to
// ~/.limen/sdk/<lang>/ at startup, so a module can `import limen_sdk` (etc.)
// with no vendoring. When spawning a module we set the interpreter's search-path
// env var to that directory.
// --------------------------------------------------------------------------- //
