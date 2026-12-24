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
        if same(root, &installed) {
            let own = limen_registry::loadable(home);
            for note in &own.notes {
                limen_proto::say!("[engine] {note}");
            }
            found.extend(own.dirs);
            continue;
        }
        let entries =
            std::fs::read_dir(root).with_context(|| format!("reading {}", root.display()))?;
        for entry in entries {
            let path = entry?.path();
            if path.join("limen.toml").is_file() {
                found.push(path);
            }
        }
    }
    found.sort();
    found.dedup();
    Ok(found)
}
