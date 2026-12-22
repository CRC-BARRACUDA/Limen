//! The [`Engine`]: discover modules, start them, and run/inspect capabilities.

use std::path::PathBuf;

use anyhow::{Context, Result};
use limen_host::{Host, Logger, ModuleSpec};
use serde_json::Value;

pub struct Engine {
    host: Host,
    started: bool,
}

impl Engine {
    /// Discover and load every module found under `search_dirs`. Each entry may
    /// be a modules root (with module subdirectories) or a single module dir.
    /// Does not launch anything — call [`Engine::start`].
    pub fn load(search_dirs: &[PathBuf]) -> Result<Self> {
        let module_dirs = collect_module_dirs(search_dirs)?;
        // Zero modules is fine — a fresh or portable install may have none yet.
        // The app starts empty rather than failing.
        let host = Host::load(&module_dirs)?;
        Ok(Self { host, started: false })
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
        let module_dirs = collect_module_dirs(search_dirs)?;
        self.host.refresh(&module_dirs, restart).context("starting modules")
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

/// Expand search roots into concrete module directories (those with a
/// `limen.toml`). A root that is itself a module is taken as-is; otherwise its
/// immediate subdirectories are scanned. Missing roots are skipped.
///
/// Limen's own `modules/` holds a directory a version below that
/// (`modules/<name>/<version>/`) for what it installed: see
/// [`collect_module_dirs_in`].
#[doc(hidden)]
pub fn collect_module_dirs(search_dirs: &[PathBuf]) -> Result<Vec<PathBuf>> {
    collect_module_dirs_in(search_dirs, &crate::paths::home())
}

/// [`collect_module_dirs`], with Limen's home being `home`.
///
/// In `<home>/modules` a module that Limen installed is a directory of its
/// versions, and the one handed on is the version the lockfile says runs —
/// never another that happens to be on the disk. Everything else is as in
/// any root: a directory with a `limen.toml` is a module. That covers a
/// local copy, a module put there by hand, and one an older Limen installed
/// that has not been moved to a directory of its version yet.
#[doc(hidden)]
pub fn collect_module_dirs_in(
    search_dirs: &[PathBuf],
    home: &std::path::Path,
) -> Result<Vec<PathBuf>> {
    let installed = home.join("modules");
    let same = |a: &std::path::Path, b: &std::path::Path| match (a.canonicalize(), b.canonicalize())
    {
        (Ok(a), Ok(b)) => a == b,
        _ => a == b,
    };
    let mut found = Vec::new();
    for root in search_dirs {
        if !root.exists() {
            continue;
        }
        if root.join("limen.toml").is_file() {
            found.push(root.clone());
            continue;
        }
        // What runs of each installed module, by the lockfile. One that
        // cannot be read — a newer Limen's — names no version: such modules
        // are not loaded, and it is said why.
        let versions = same(root, &installed)
            .then(|| limen_registry::Lockfile::load(&home.join("limen.lock")))
            .and_then(|lock| {
                lock.map_err(|e| eprintln!("[engine] installed modules are not loaded: {e:#}"))
                    .ok()
            });
        let entries =
            std::fs::read_dir(root).with_context(|| format!("reading {}", root.display()))?;
        // A module caught halfway through the move to a directory of its
        // version: used only if the move left nothing else of that name.
        let mut halfway = Vec::new();
        let mut here = Vec::new();
        for entry in entries {
            let path = entry?.path();
            let name = path
                .file_name()
                .and_then(|n| n.to_str())
                .unwrap_or_default()
                .to_string();
            if let Some(of) = name.strip_prefix(limen_registry::STAGING) {
                halfway.push((of.to_string(), path));
            } else if path.join("limen.toml").is_file() {
                here.push((name, path));
            } else if let Some(version) = versions
                .as_ref()
                .and_then(|lock| lock.entry(&name))
                .and_then(|module| module.active_version(None))
                // A directory's name in there, and nothing that leads out.
                && limen_registry::plain_name(version)
                && path.join(version).join("limen.toml").is_file()
            {
                here.push((name, path.join(version)));
            }
        }
        for (of, path) in halfway {
            if path.join("limen.toml").is_file() && !here.iter().any(|(name, _)| name == &of) {
                here.push((of, path));
            }
        }
        found.extend(here.into_iter().map(|(_, path)| path));
    }
    found.sort();
    found.dedup();
    Ok(found)
}
