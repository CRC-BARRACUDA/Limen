//! The [`Engine`]: discover modules, start them, and run/inspect capabilities.

use std::path::PathBuf;

use anyhow::{Context, Result};
use limen_host::{Host, Logger, ModuleSpec};
use serde_json::Value;

pub struct Engine {
    host: Host,
    started: bool,
    /// Which copy runs in place of which, among what Limen keeps itself:
    /// `local/x runs in place of barracuda/x`.
    own_notes: Vec<String>,
    /// What changed hands among the organizations' modules that provide
    /// one capability, a line each ([`crate::holders`]).
    holder_notes: Vec<String>,
    /// The workspace whose versions are the ones loaded, by its id.
    workspace: Option<String>,
}

impl Engine {
    /// Discover and load every module found under `search_dirs`. Each entry may
    /// be a modules root (with module subdirectories) or a single module dir.
    /// Does not launch anything — call [`Engine::start`].
    ///
    /// Of two copies of one module the one found first runs: `search_dirs`
    /// are read in the order given ([`crate::Config::search_dirs`]), never
    /// by the alphabet. [`Engine::in_place`] says which runs in place of
    /// which.
    ///
    /// Of each installed module, the version of the workspace this run
    /// works in ([`crate::workspace::here`]) is the one that is loaded:
    /// see [`Engine::load_in`].
    pub fn load(search_dirs: &[PathBuf]) -> Result<Self> {
        let here = crate::workspace::here();
        Self::load_in(search_dirs, here.as_ref().map(|w| w.id.as_str()))
    }

    /// [`Engine::load`], in the workspace with this id — `None`: in no
    /// workspace. Of what Limen installed, the version recorded for that
    /// workspace is loaded; a module with none there is not.
    pub fn load_in(search_dirs: &[PathBuf], workspace: Option<&str>) -> Result<Self> {
        let (module_dirs, own_notes) = collect_in(search_dirs, &crate::paths::home(), workspace)?;
        // Zero modules is fine — a fresh or portable install may have none yet.
        // The app starts empty rather than failing.
        let chosen = chosen_providers();
        let (held, holder_notes) = held_in(&module_dirs, workspace, &chosen);
        let host = Host::load_held(&module_dirs, chosen, held)?;
        Ok(Self {
            host,
            started: false,
            own_notes,
            holder_notes,
            workspace: workspace.map(str::to_string),
        })
    }

    /// The workspace whose versions are the ones loaded, by its id.
    pub fn workspace(&self) -> Option<&str> {
        self.workspace.as_deref()
    }

    /// Go by another workspace's versions from the next
    /// [`Engine::refresh`] on. What is loaded now stays as it is.
    pub fn set_workspace(&mut self, workspace: Option<&str>) {
        self.workspace = workspace.map(str::to_string);
    }

    /// Install a log sink for host + module logs (call before [`Engine::start`]).
    pub fn set_logger(&mut self, logger: Logger) {
        self.host.set_logger(logger);
    }

    /// Launch all modules (idempotent).
    pub fn start(&mut self) -> Result<()> {
        if !self.started {
            self.host.start().context("starting modules")?;
            self.started = true;
        }
        Ok(())
    }

    /// Look at `search_dirs` again and start the modules that are not running,
    /// leaving the running ones as they are — but for those named in `restart`,
    /// which are started again from disk. See [`Host::refresh`].
    pub fn refresh(&mut self, search_dirs: &[PathBuf], restart: &[String]) -> Result<()> {
        let (module_dirs, own_notes) = collect_in(
            search_dirs,
            &crate::paths::home(),
            self.workspace.as_deref(),
        )?;
        self.own_notes = own_notes;
        let chosen = chosen_providers();
        let (held, holder_notes) = held_in(&module_dirs, self.workspace.as_deref(), &chosen);
        self.holder_notes = holder_notes;
        self.host.set_held(held);
        self.host.set_chosen(chosen);
        self.host
            .refresh_of(&module_dirs, restart)
            .context("starting modules")
    }

    /// Which copy of a module runs in place of which, a line each: nothing
    /// when every module is here once.
    pub fn in_place(&self) -> Vec<String> {
        let home = crate::paths::home();
        let mut lines = self.own_notes.clone();
        for copy in self.host.in_place() {
            lines.push(format!(
                "{}: {} ({}) runs in place of {} ({})",
                copy.name,
                shown(&copy.runs, &home),
                copy.runs_version,
                shown(&copy.hidden, &home),
                copy.hidden_version
            ));
        }
        lines
    }

    /// Whether the module in `dir` is not run because another copy of it is:
    /// where that copy is, then.
    pub fn runs_in_place_of(&self, name: &str, dir: &std::path::Path) -> Option<String> {
        let runs = self.modules().iter().find(|m| m.name == name)?;
        let same = match (runs.cwd.canonicalize(), dir.canonicalize()) {
            (Ok(a), Ok(b)) => a == b,
            _ => runs.cwd == dir,
        };
        (!same).then(|| shown(&runs.cwd, &crate::paths::home()))
    }

    /// What changed hands among the organizations' modules that provide
    /// one capability since the record was last written, a line each: a
    /// holder was removed and another holds it now, or none does.
    pub fn holder_notes(&self) -> &[String] {
        &self.holder_notes
    }

    /// A line for each contested capability ([`Engine::contested`]):
    /// which module runs, which do not, and how to choose another.
    pub fn contest_lines(&self) -> Vec<String> {
        let mut lines = Vec::new();
        for (capability, modules) in self.contested() {
            let (runs, aside) = (&modules[0], &modules[1..]);
            lines.push(match runs.is_empty() {
                true => format!(
                    "{capability}: none of {} runs: several provide it, and none was chosen",
                    aside.join(", ")
                ),
                false => format!(
                    "{capability}: {runs} runs, {} {} not",
                    aside.join(", "),
                    if aside.len() == 1 { "does" } else { "do" }
                ),
            });
            for module in aside {
                lines.push(format!("  to run {module}: limen-cli prefer {module}"));
            }
        }
        lines
    }

    /// The capabilities that several of the modules here provide, each with
    /// those modules: the one that runs first, then the ones it runs in
    /// place of. Only one can provide a capability; which is the user's to
    /// choose ([`crate::Config::providers`]). Where none of them runs —
    /// several organizations' modules, and none holds it — the first is
    /// empty, and all of them follow.
    pub fn contested(&self) -> Vec<(String, Vec<String>)> {
        let mut by_capability: std::collections::BTreeMap<String, Vec<String>> = Default::default();
        // The one that was not put aside first.
        let aside = self.failed_modules();
        let mut modules: Vec<&ModuleSpec> = self.modules().iter().collect();
        modules.sort_by_key(|m| aside.contains_key(&m.name));
        for module in modules {
            for capability in &module.capabilities {
                by_capability
                    .entry(capability.clone())
                    .or_default()
                    .push(module.name.clone());
            }
        }
        by_capability
            .into_iter()
            .filter(|(_, modules)| modules.len() > 1)
            .map(|(capability, mut modules)| {
                if aside.contains_key(&modules[0]) {
                    modules.insert(0, String::new());
                }
                (capability, modules)
            })
            .collect()
    }

    /// Every capability a running module provides.
    pub fn capabilities(&self) -> Vec<String> {
        self.host.capabilities()
    }

    /// Installed modules, in dependency (startup) order.
    pub fn modules(&self) -> &[ModuleSpec] {
        self.host.module_specs()
    }

    /// Runtimes a module needed but that were unavailable at start (module
    /// skipped) — drives Quick Setup.
    pub fn missing_runtimes(&self) -> &[limen_host::runtimes::Runtime] {
        self.host.missing_runtimes()
    }

    /// Runtimes needed by loaded scripted modules that aren't bundled yet.
    /// Installing them makes the app portable (no system-interpreter dependency).
    pub fn unbundled_runtimes(&self) -> Vec<limen_host::runtimes::Runtime> {
        self.host.unbundled_runtimes()
    }

    /// Modules that failed to start (name -> error). Isolated failures — the rest
    /// of the engine still runs; the GUI shows the error in the module's tab.
    pub fn failed_modules(&self) -> &std::collections::HashMap<String, String> {
        self.host.failed_modules()
    }

    /// The self-description of the module providing `capability`.
    pub fn describe(&self, capability: &str) -> Result<Value> {
        self.host.describe(capability)
    }

    /// Invoke `method` on whichever module provides `capability`.
    pub fn run(&self, capability: &str, method: &str, params: Value) -> Result<Value> {
        self.host.invoke(capability, method, params)
    }

    /// Stop all modules.
    pub fn shutdown(&mut self) {
        self.host.shutdown();
    }
}

/// Who holds each capability among the organizations' modules in
/// `module_dirs`, in `workspace` ([`crate::holders`]): decided from the
/// record in Limen's home, which is brought up to date.
fn held_in(
    module_dirs: &[Found],
    workspace: Option<&str>,
    chosen: &std::collections::BTreeMap<String, String>,
) -> (
    std::collections::BTreeMap<String, limen_host::Held>,
    Vec<String>,
) {
    use crate::holders::{Holders, NotLoaded, Provider, decide};
    let home = crate::paths::home();
    let mut record = Holders::load(&home);
    let theirs: Vec<Found> = module_dirs
        .iter()
        .filter(|(_, owner)| owner.is_some())
        .cloned()
        .collect();
    if theirs.is_empty() && record.of(workspace).is_empty() {
        return Default::default();
    }
    // What each provides, by its manifest: nothing is started.
    let provides = |dirs: &[Found]| -> Vec<Provider> {
        Host::load_of(dirs)
            .map(|host| {
                host.module_specs()
                    .iter()
                    .map(|spec| Provider {
                        module: spec.name.clone(),
                        capabilities: spec.capabilities.clone(),
                    })
                    .collect()
            })
            .unwrap_or_default()
    };
    // A holder that is not among them: installed here and not loaded —
    // its version was revoked — or not here any more.
    let not_loaded = |holder: &str| -> Option<NotLoaded> {
        let lock = limen_registry::Lockfile::load(&home.join("limen.lock")).ok()?;
        let entry = lock.by_id(holder)?;
        let organization = entry.organization()?;
        let registry = match workspace {
            Some(id) => limen_registry::Registry::new(&home).of_workspace(id),
            None => limen_registry::Registry::new(&home),
        };
        let version = registry.runs(entry)?.version;
        let dir = home
            .join("modules")
            .join(&organization)
            .join(&entry.name)
            .join(&version);
        let capabilities = provides(&[(dir, Some(organization))])
            .into_iter()
            .next()?
            .capabilities;
        let why = match registry.stopped(entry) {
            Some(revoked) => format!("its version {version} is turned off: {}", revoked.why()),
            None => format!("its version {version} is installed, and is not loaded here"),
        };
        Some(NotLoaded { why, capabilities })
    };
    let mut held = record.of(workspace);
    let before = held.clone();
    let (answer, said) = decide(&mut held, &provides(&theirs), chosen, &not_loaded);
    if held != before {
        record.set(workspace, held);
        if let Err(e) = record.save(&home) {
            limen_proto::say!("[engine] who holds which capability was not written: {e}");
        }
    }
    (answer, said)
}

/// The user's choice among modules that provide one capability, from the
/// settings ([`crate::Config::providers`]).
fn chosen_providers() -> std::collections::BTreeMap<String, String> {
    crate::Config::chosen_providers()
}

/// Expand search roots into concrete module directories (those with a
/// `limen.toml`). A root that is itself a module is taken as-is; otherwise its
/// immediate subdirectories are scanned. Missing roots are skipped.
///
/// Limen's own `modules/` is laid out by owner, name and version, and is
/// read by the lockfile: see [`collect_module_dirs_in`].
#[doc(hidden)]
pub fn collect_module_dirs(search_dirs: &[PathBuf]) -> Result<Vec<PathBuf>> {
    collect_module_dirs_in(search_dirs, &crate::paths::home())
}

/// [`collect_module_dirs`], with Limen's home being `home`.
///
/// `<home>/modules` is read as [`limen_registry::loadable`] says: of what
/// Limen installed, the version the lockfile says runs; of the user's own,
/// what is in `local/`; one module a name. Any other root is as it always
/// was: a directory with a `limen.toml` is a module.
#[doc(hidden)]
pub fn collect_module_dirs_in(
    search_dirs: &[PathBuf],
    home: &std::path::Path,
) -> Result<Vec<PathBuf>> {
    collect_in(search_dirs, home, None)
        .map(|(dirs, _)| dirs.into_iter().map(|(dir, _)| dir).collect())
}

/// A module's directory, and the organization whose module it is: `None`
/// for the team's and the user's own.
type Found = (PathBuf, Option<String>);

/// [`collect_module_dirs_in`], each directory with the organization whose
/// module it holds: what [`limen_host::Host::load_of`] is given.
#[doc(hidden)]
pub fn collect_owned_in(search_dirs: &[PathBuf], home: &std::path::Path) -> Result<Vec<Found>> {
    collect_in(search_dirs, home, None).map(|(dirs, _)| dirs)
}

/// [`collect_module_dirs_in`], with what there is to say of two copies of
/// one module among those Limen keeps itself — and, for each directory,
/// whose module it holds. Only what Limen installed itself is ever an
/// organization's: a directory the user points at is their own.
fn collect_in(
    search_dirs: &[PathBuf],
    home: &std::path::Path,
    workspace: Option<&str>,
) -> Result<(Vec<Found>, Vec<String>)> {
    let installed = home.join("modules");
    let same = |a: &std::path::Path, b: &std::path::Path| match (a.canonicalize(), b.canonicalize())
    {
        (Ok(a), Ok(b)) => a == b,
        _ => a == b,
    };
    let mut found: Vec<Found> = Vec::new();
    let mut notes = Vec::new();
    let mut read_installed = false;
    // In the order the roots are given, which is what decides between two
    // copies of one module; within a root, by name.
    let add = |dirs: Vec<Found>, found: &mut Vec<Found>| {
        for (dir, owner) in dirs {
            if !found.iter().any(|(there, _)| same(there, &dir)) {
                found.push((dir, owner));
            }
        }
    };
    let own =
        |dirs: Vec<PathBuf>| -> Vec<Found> { dirs.into_iter().map(|dir| (dir, None)).collect() };
    for root in search_dirs {
        if !root.exists() {
            continue;
        }
        if root.join("limen.toml").is_file() {
            add(own(vec![root.clone()]), &mut found);
            continue;
        }
        if same(root, &installed) {
            // Limen's own folder, given twice — as itself, and as
            // `./modules` of where Limen was started — is read once: what
            // there is to say of it is said once.
            if std::mem::replace(&mut read_installed, true) {
                continue;
            }
            let kept = limen_registry::loadable(home, workspace);
            notes.extend(kept.notes);
            let whose = |dir: &PathBuf| {
                kept.owned
                    .iter()
                    .find(|(there, _)| there == dir)
                    .map(|(_, owner)| owner.clone())
            };
            let dirs = kept
                .dirs
                .iter()
                .map(|dir| (dir.clone(), whose(dir)))
                .collect();
            add(dirs, &mut found);
            continue;
        }
        let entries =
            std::fs::read_dir(root).with_context(|| format!("reading {}", root.display()))?;
        let mut here = Vec::new();
        for entry in entries {
            let path = entry?.path();
            if path.join("limen.toml").is_file() {
                here.push(path);
            }
        }
        here.sort();
        add(own(here), &mut found);
    }
    Ok((found, notes))
}

/// A module's directory as it is said to the user: `local/x` or
/// `barracuda/x` for one Limen keeps itself, the path for any other.
fn shown(dir: &std::path::Path, home: &std::path::Path) -> String {
    let modules = home.join("modules");
    let inside = match dir.strip_prefix(&modules) {
        Ok(rest) => Some(rest.to_path_buf()),
        Err(_) => match (dir.canonicalize(), modules.canonicalize()) {
            (Ok(dir), Ok(modules)) => dir.strip_prefix(modules).ok().map(PathBuf::from),
            _ => None,
        },
    };
    match inside {
        Some(rest) => rest
            .components()
            .take(2)
            .map(|c| c.as_os_str().to_string_lossy().into_owned())
            .collect::<Vec<_>>()
            .join("/"),
        None => dir.display().to_string(),
    }
}
