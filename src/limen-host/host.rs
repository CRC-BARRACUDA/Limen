//! The [`Host`]: load modules, resolve their dependency graph, launch them, and
//! expose a simple `invoke(capability, method, params)` entry point.

use std::collections::{HashMap};
use std::path::{PathBuf};
use std::sync::Arc;

use anyhow::{anyhow, bail, Context, Result};
use limen_proto::rpc::METHOD_NOT_FOUND;
use limen_proto::{RpcError};
use serde_json::{json, Value};

use crate::broker::Broker;
use crate::connection::ModuleConnection;
use crate::module::{stderr_logger, IncomingHandler, Logger, Module};
use crate::native::NativeModule;

// The runtime is one module but not one file. Each of these is a piece of it;
// the re-exports keep every name reachable from where it was.
pub(crate) use crate::elevate::*;
pub(crate) use crate::files::*;
pub(crate) use crate::notify::*;
pub(crate) use crate::sdk::*;
pub(crate) use crate::spec::*;
pub(crate) use crate::supervisor::*;

pub struct Host {
    broker: Arc<Broker>,
    order: Vec<ModuleSpec>,
    /// What is running, by module name, in the order it was started.
    connections: Vec<(String, Arc<dyn Module>)>,
    logger: Logger,
    /// Runtimes that were needed but unavailable, so a module was skipped.
    missing_runtimes: Vec<crate::runtimes::Runtime>,
    /// Modules that failed to start (spawn / load / initialize): name -> error.
    /// A failure here is isolated — other modules still start.
    failed: HashMap<String, String>,
    /// The copies of a module that are not run, because another of the same
    /// name came before them in the directories given.
    in_place: Vec<InPlace>,
    /// Where several modules provide one capability, the one the user chose
    /// to run: capability → module.
    chosen: std::collections::BTreeMap<String, String>,
    /// Who holds each capability among the organizations' modules that
    /// provide it ([`crate::spec::Held`]).
    held: std::collections::BTreeMap<String, crate::spec::Held>,
    /// Where Python keeps compiled files while this host runs modules:
    /// made when the first is started, removed when they are shut down.
    bytecode: Option<Bytecode>,
}

/// Two copies of one module: the one that runs, and one that does not.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InPlace {
    pub name: String,
    /// Where the copy that runs is, and its version.
    pub runs: PathBuf,
    pub runs_version: String,
    /// Where the copy it runs in place of is, and its version.
    pub hidden: PathBuf,
    pub hidden_version: String,
}

impl Host {
    /// Load module manifests from the given directories and resolve their
    /// startup order. Does not spawn anything yet — call [`Host::start`].
    ///
    /// Of two copies of one module the one whose directory comes first in
    /// `dirs` runs: the order is the caller's, and is what decides.
    pub fn load(dirs: &[PathBuf]) -> Result<Self> {
        Self::load_of(&unowned(dirs))
    }

    /// [`Host::load`], each directory with the organization whose module it
    /// holds — `None` for the team's and the user's own. An organization's
    /// module goes by owner and name ([`ModuleSpec::name`]), so it stands
    /// beside the team's module of the same name and shares nothing with it.
    pub fn load_of(dirs: &[(PathBuf, Option<String>)]) -> Result<Self> {
        Self::load_chosen(dirs, Default::default())
    }

    /// [`Host::load_of`], with the user's choice among modules that provide
    /// one capability (`chosen`: capability → module). Only one of them can
    /// run: the one chosen, or — with no choice made — the first in `dirs`.
    /// The others are listed with why they do not run.
    pub fn load_chosen(
        dirs: &[(PathBuf, Option<String>)],
        chosen: std::collections::BTreeMap<String, String>,
    ) -> Result<Self> {
        Self::load_held(dirs, chosen, Default::default())
    }

    /// [`Host::load_chosen`], with who holds each capability among the
    /// organizations' modules that provide it (`held`: capability → who).
    /// With no choice made, and neither the team's module nor the user's
    /// own providing it, the holder runs — never the first in `dirs`.
    pub fn load_held(
        dirs: &[(PathBuf, Option<String>)],
        chosen: std::collections::BTreeMap<String, String>,
        held: std::collections::BTreeMap<String, crate::spec::Held>,
    ) -> Result<Self> {
        let (mut specs, unreadable, in_place) = discover(dirs);
        put_chosen_first(&mut specs, &chosen, |_| false);
        let aside = crate::spec::put_holders_first(&mut specs, &held, &chosen, |_| false);
        let (order, mut failed) = crate::spec::resolve_order(&specs, aside);
        failed.extend(unreadable);
        Ok(Self {
            broker: Broker::new(),
            order,
            connections: Vec::new(),
            logger: stderr_logger(),
            missing_runtimes: Vec::new(),
            failed,
            in_place,
            chosen,
            held,
            bytecode: None,
        })
    }

    /// Who holds each capability among the organizations' modules, for the
    /// next [`Host::refresh`]: see [`Host::load_held`].
    pub fn set_held(&mut self, held: std::collections::BTreeMap<String, crate::spec::Held>) {
        self.held = held;
    }

    /// Why nothing provides `capability`: a module that would is here and
    /// is not loaded, and this is what is said of it — the holder, the
    /// reason, and how to choose another.
    fn no_provider(&self, capability: &str) -> anyhow::Error {
        let why: Vec<String> = self
            .order
            .iter()
            .filter(|spec| spec.capabilities.iter().any(|c| c == capability))
            .filter_map(|spec| {
                let reason = self.failed.get(&spec.name)?;
                Some(format!("{} is not loaded: {reason}", spec.name))
            })
            .collect();
        match why.is_empty() {
            true => anyhow!("no provider for capability {capability}"),
            false => anyhow!(
                "no provider for capability {capability}: {}",
                why.join("; ").replace("**", "")
            ),
        }
    }

    /// The user's choice among modules that provide one capability, for the
    /// next [`Host::refresh`]: see [`Host::load_chosen`]. A module that is
    /// running is not stopped for it unless the refresh restarts it.
    pub fn set_chosen(&mut self, chosen: std::collections::BTreeMap<String, String>) {
        self.chosen = chosen;
    }

    /// The copies that are not run because another of the name is: which
    /// runs in place of which.
    pub fn in_place(&self) -> &[InPlace] {
        &self.in_place
    }

    /// Install a log sink for host + module log lines (defaults to stderr).
    /// Call before [`Host::start`] to capture startup logs.
    pub fn set_logger(&mut self, logger: Logger) {
        self.logger = logger;
    }

    /// Runtimes that were needed by a module but unavailable at start (so the
    /// module was skipped). Drives the GUI's Quick Setup prompt.
    pub fn missing_runtimes(&self) -> &[crate::runtimes::Runtime] {
        &self.missing_runtimes
    }

    /// Modules that failed to start (name -> error). Their failure is isolated;
    /// the rest of the engine runs. The GUI shows the error in the module's tab.
    pub fn failed_modules(&self) -> &HashMap<String, String> {
        &self.failed
    }

    /// Every capability a running module provides, sorted. A module that is
    /// installed but did not start provides nothing, and is not here.
    pub fn capabilities(&self) -> Vec<String> {
        self.broker.capabilities()
    }

    /// Runtimes used by loaded scripted modules that are **not yet bundled** under
    /// `<base>/runtimes/`. Installing these makes the app self-contained (portable)
    /// so it no longer depends on a system interpreter — even when one is present.
    pub fn unbundled_runtimes(&self) -> Vec<crate::runtimes::Runtime> {
        let base = limen_home();
        let mut out: Vec<crate::runtimes::Runtime> = Vec::new();
        for spec in &self.order {
            if let Launch::Script { runtime, .. } = &spec.launch
                && crate::runtimes::bundled(&base, *runtime).is_none()
                && !out.contains(runtime)
            {
                out.push(*runtime);
            }
        }
        out
    }

    /// The log sink, and the handler modules reach the host through.
    fn wiring(&mut self) -> Result<(SdkPaths, Arc<IncomingHandler>, Logger)> {
        // Python's compiled files, for this run alone.
        let bytecode = match &self.bytecode {
            Some(there) => there.dir().to_path_buf(),
            None => {
                let made = Bytecode::new()?;
                let dir = made.dir().to_path_buf();
                self.bytecode = Some(made);
                dir
            }
        };
        // Make the embedded language SDKs available on disk so scripted modules
        // can `import limen_sdk` (etc.) without vendoring anything.
        let sdk = install_sdks(&bytecode)?;

        let logger = self.logger.clone();
        let handler: Arc<IncomingHandler> = {
            let broker = self.broker.clone();
            let logger = logger.clone();
            Arc::new(move |method: &str, params: Value| {
                host_handler(&broker, &logger, method, params)
            })
        };
        Ok((sdk, handler, logger))
    }

    /// Spawn every module in dependency order, register its capabilities, and
    /// `initialize` it.
    pub fn start(&mut self) -> Result<()> {
        let (sdk, handler, logger) = self.wiring()?;

        self.missing_runtimes.clear();
        // Note: `self.failed` is NOT cleared — `load` already recorded modules
        // whose dependencies can't be satisfied; we keep those and add any that
        // fail to spawn/init below.
        // Clone the order so we can mutate self (broker, connections, …) per module.
        let order = self.order.clone();
        for spec in &order {
            // Skip modules load already flagged (unsatisfiable deps): they aren't
            // started, but stay listed so the GUI shows the reason in their tab.
            if self.failed.contains_key(&spec.name) {
                continue;
            }
            if let Err(e) = self.start_one(spec, &sdk, &handler, &logger) {
                let msg = format!("{e:#}");
                logger(&format!("[host] {} failed to start: {msg}", spec.name));
                self.failed.insert(spec.name.clone(), msg);
            }
        }
        Ok(())
    }

    fn is_running(&self, name: &str) -> bool {
        self.connections.iter().any(|(n, _)| n == name)
    }

    /// Stop one running module and take it out of the broker.
    fn stop_one(&mut self, name: &str) {
        let Some(at) = self.connections.iter().position(|(n, _)| n == name) else {
            return;
        };
        let (_, conn) = self.connections.remove(at);
        conn.shutdown();
        self.broker.unregister(&conn);
        (self.logger)(&format!("[host] stopped {name}"));
    }

    /// Look at the module directories again and start what is not running —
    /// **without touching what is**.
    ///
    /// [`Host::load`] and [`Host::start`] on a fresh host restart every module,
    /// and a restarted module has forgotten everything: the scan it finished,
    /// the host it had open. That is the wrong price for adding one module to
    /// a session in progress, so here the running ones are left exactly as they
    /// are. Only the modules named in `restart` are stopped and started again
    /// from what is on disk now — an update has to be, to run the new code.
    ///
    /// A module that is running keeps its capabilities: one found now that
    /// claims the same capability is the one that is refused.
    pub fn refresh(&mut self, dirs: &[PathBuf], restart: &[String]) -> Result<()> {
        self.refresh_of(&unowned(dirs), restart)
    }

    /// [`Host::refresh`], each directory with whose module it holds: see
    /// [`Host::load_of`].
    pub fn refresh_of(
        &mut self,
        dirs: &[(PathBuf, Option<String>)],
        restart: &[String],
    ) -> Result<()> {
        let (found, unreadable, in_place) = discover(dirs);
        self.in_place = in_place;

        // What is running, first and in its order; then what is not.
        let mut specs: Vec<ModuleSpec> = Vec::new();
        for spec in &self.order {
            if !self.is_running(&spec.name) {
                continue;
            }
            if restart.contains(&spec.name) {
                // The copy on disk is what will run. Gone from disk: dropped.
                if let Some(fresh) = found.iter().find(|f| f.name == spec.name) {
                    specs.push(fresh.clone());
                }
            } else {
                specs.push(spec.clone());
            }
        }
        for spec in found {
            if !specs.iter().any(|s| s.name == spec.name) {
                specs.push(spec);
            }
        }

        // The user's choice between two that provide one capability — but a
        // module that goes on running is not put aside for it.
        let stays = |s: &ModuleSpec| self.is_running(&s.name) && !restart.contains(&s.name);
        put_chosen_first(&mut specs, &self.chosen, stays);
        let aside = crate::spec::put_holders_first(&mut specs, &self.held, &self.chosen, stays);
        let (order, mut failed) = crate::spec::resolve_order(&specs, aside);
        failed.extend(unreadable);

        // Stop what was asked to restart — and anything running that no longer
        // resolves, such as a module whose provider was updated out from under
        // the version it requires. Running on with a provider it was refused
        // would be the one state nothing describes.
        let stop: Vec<String> = self
            .connections
            .iter()
            .map(|(n, _)| n.clone())
            .filter(|n| restart.contains(n) || failed.contains_key(n))
            .collect();
        for name in stop.iter().rev() {
            self.stop_one(name);
        }

        self.order = order;
        self.failed = failed;
        self.missing_runtimes.clear();

        let (sdk, handler, logger) = self.wiring()?;
        let order = self.order.clone();
        for spec in &order {
            if self.failed.contains_key(&spec.name) || self.is_running(&spec.name) {
                continue;
            }
            if let Err(e) = self.start_one(spec, &sdk, &handler, &logger) {
                let msg = format!("{e:#}");
                logger(&format!("[host] {} failed to start: {msg}", spec.name));
                self.failed.insert(spec.name.clone(), msg);
            }
        }
        Ok(())
    }
}

/// Directories of the team's modules and the user's own: nobody's but theirs.
fn unowned(dirs: &[PathBuf]) -> Vec<(PathBuf, Option<String>)> {
    dirs.iter().map(|dir| (dir.clone(), None)).collect()
}

/// Read the manifests in `dirs` into specs: the ones that run on this machine,
/// each once. What could not be read is returned beside them, by folder name.
///
/// Of two with one name the first in `dirs` is the module; the other is
/// returned as the copy it runs in place of.
fn discover(
    dirs: &[(PathBuf, Option<String>)],
) -> (Vec<ModuleSpec>, HashMap<String, String>, Vec<InPlace>) {
    let mut in_place: Vec<InPlace> = Vec::new();
    let mut specs: Vec<ModuleSpec> = Vec::with_capacity(dirs.len());
    let mut seen_names = std::collections::HashSet::new();
    let mut unreadable: HashMap<String, String> = HashMap::new();
    for (dir, owner) in dirs {
        let spec = match ModuleSpec::from_manifest_dir_of(dir, owner.as_deref()) {
            Ok(spec) => spec,
            Err(e) => {
                // The manifest itself is unreadable, so there is no name to
                // file this under but the folder's. Recorded rather than
                // returned: one bad folder used to mean no app at all.
                let name = dir
                    .file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_else(|| dir.display().to_string());
                // An organization's, by the organization too: it is not the
                // team's module of that folder's name that could not be read.
                let name = match owner {
                    Some(owner) => format!("{owner}/{name}"),
                    None => name,
                };
                unreadable.insert(name, format!("{e:#}"));
                continue;
            }
        };
        // A module that named the platforms it runs on, on one it did not
        // name: dropped here, before it is anything. Not recorded as a
        // failure — it has not failed, it is simply not for this machine —
        // and a card in the module manager for something that can never run
        // is noise the user has no way to act on.
        if !spec.runs_here() {
            continue;
        }
        // The same module can appear in several search dirs (e.g. the portable
        // base and a local ./modules). Keep the first; skip re-discoveries so
        // it isn't mistaken for a duplicate-capability conflict.
        if seen_names.insert(spec.name.clone()) {
            specs.push(spec);
        } else if let Some(runs) = specs.iter().find(|s| s.name == spec.name)
            && runs.cwd != spec.cwd
        {
            in_place.push(InPlace {
                name: spec.name.clone(),
                runs: runs.cwd.clone(),
                runs_version: runs.version.clone(),
                hidden: spec.cwd.clone(),
                hidden_version: spec.version.clone(),
            });
        }
    }
    (specs, unreadable, in_place)
}

impl Host {
    /// Start a single module: spawn/load, `initialize`, then register it. A
    /// missing interpreter is a non-fatal skip (recorded in `missing_runtimes`);
    /// any other failure returns an error the caller records in `failed`, so one
    /// broken module never stops the rest of the engine.
    fn start_one(
        &mut self,
        spec: &ModuleSpec,
        sdk: &SdkPaths,
        handler: &Arc<IncomingHandler>,
        logger: &Logger,
    ) -> Result<()> {
        // Give this module a handler that knows where the module lives. The
        // shared dispatcher is one closure for every module and so has no idea
        // who is calling; a module that manages content of its own — a fetched
        // tool under `tools/` — has to be able to find its own directory.
        let handler: Arc<IncomingHandler> = {
            let shared = handler.clone();
            let dir = spec.cwd.clone();
            // Whether this module may ask for elevation is a property of *this*
            // module, so the check lives here rather than in the shared
            // dispatcher, which cannot tell who is calling.
            let may_elevate = spec.permissions.elevate;
            // So is whether it may keep secrets in the vault — and which
            // compartment is its own: `who`, never a name it gives.
            let may_secrets = spec.permissions.secrets;
            // And whether it may have files signed with the user's OpenPGP key.
            let may_gpg = spec.permissions.gpg;
            // Elevation is the one thing here the user cannot watch happen: a
            // prompt they answered, a command they never saw, run as root. It
            // goes to the console so there is a record of what was asked for.
            let log = logger.clone();
            let who = spec.name.clone();
            Arc::new(move |method: &str, params: Value| match method {
                "host.module_dir" => Ok(json!(dir.to_string_lossy())),
                "host.data_dir" => crate::data::host_data_dir(&limen_home(), &who),
                "host.elevate" => host_elevate(params, may_elevate, &log, &who),
                "host.can_elevate" => Ok(host_can_elevate()),
                "host.elevate_status" => host_elevate_status(params),
                "host.elevate_stop" => host_elevate_stop(params, &log, &who),
                "host.secret_get" | "host.secret_set" | "host.secret_delete" | "host.secret_names" => {
                    crate::secrets::host_secret(method, params, may_secrets, &log, &who)
                }
                "host.gpg_sign_file" | "host.gpg_identities" => crate::gpg::host_gpg(method, params, may_gpg, &log, &who),
                "host.verify_team_signature" => crate::signature::host_verify(params, &log, &who),
                // The save dialog is everyone's, but whose dialog chose a file
                // is remembered: it is what that module may have signed.
                "host.save_file" => {
                    let answer = shared(method, params)?;
                    if let Some(path) = answer.get("path").and_then(Value::as_str) {
                        crate::gpg::remember_chosen(&who, path);
                    }
                    Ok(answer)
                }
                _ => shared(method, params),
            })
        };
        let handler = &handler;

        let conn: Arc<dyn Module> = match &spec.launch {
            Launch::Script { runtime, script } => {
                // Resolve the interpreter now; if missing, skip the module
                // (non-fatal) and record the runtime for Quick Setup.
                match crate::runtimes::resolve(&limen_home(), *runtime) {
                    Some(interp) => {
                        let env = sdk.env_for(spec.language);
                        let argv = [interp, script.clone()];
                        ModuleConnection::spawn(
                            spec.name.clone(),
                            &argv,
                            Some(&spec.cwd),
                            &env,
                            handler.clone(),
                            logger.clone(),
                        )
                        .with_context(|| format!("spawning module {}", spec.name))?
                    }
                    None => {
                        logger(&format!(
                            "[host] skipping {}: no {} interpreter — run Quick Setup",
                            spec.name,
                            runtime.display()
                        ));
                        if !self.missing_runtimes.contains(runtime) {
                            self.missing_runtimes.push(*runtime);
                        }
                        return Ok(());
                    }
                }
            }
            Launch::Binary(path) => {
                let argv = [path.clone()];
                ModuleConnection::spawn(
                    spec.name.clone(),
                    &argv,
                    Some(&spec.cwd),
                    &[],
                    handler.clone(),
                    logger.clone(),
                )
                .with_context(|| format!("spawning module {}", spec.name))?
            }
            Launch::Native(path) => NativeModule::load(spec.name.clone(), path, handler.clone())
                .with_context(|| format!("loading native module {}", spec.name))?,
            // Recorded at load time; raised here so it lands in `failed` with
            // every other module that could not be started.
            Launch::Unavailable(why) => bail!("{why}"),
        };

        // Initialize BEFORE registering, so a module that fails to init is never
        // left in the broker as a dead provider.
        let info = conn
            .call(
                "initialize",
                json!({
                    "host": { "name": "limen", "version": env!("CARGO_PKG_VERSION") },
                    // Its own name, as its manifest has it.
                    "module": { "name": spec.manifest_name(), "version": spec.version },
                    "capabilities": spec.capabilities,
                }),
            )
            .map_err(|e| anyhow!("initialize {}: {e}", spec.name))?;

        for capability in &spec.capabilities {
            self.broker.register(capability, conn.clone());
        }
        self.broker.register_name(&spec.name, conn.clone());

        logger(&format!(
            "[host] started {} v{} caps={:?} -> {info}",
            spec.name, spec.version, spec.capabilities
        ));
        self.connections.push((spec.name.clone(), conn));
        Ok(())
    }

    /// Invoke `method` on whichever module provides `capability`.
    pub fn invoke(&self, capability: &str, method: &str, params: Value) -> Result<Value> {
        let conn = self
            .broker
            .get(capability)
            .ok_or_else(|| self.no_provider(capability))?;
        conn.call(
            "invoke",
            json!({ "capability": capability, "method": method, "params": params }),
        )
        .map_err(|e| anyhow!("invoke {capability}.{method}: {e}"))
    }

    /// The resolved module specs, in startup order (for listing / inspection).
    pub fn module_specs(&self) -> &[ModuleSpec] {
        &self.order
    }

    /// Ask the module providing `capability` to describe itself.
    pub fn describe(&self, capability: &str) -> Result<Value> {
        let conn = self
            .broker
            .get(capability)
            .ok_or_else(|| self.no_provider(capability))?;
        conn.call("describe", Value::Null)
            .map_err(|e| anyhow!("describe {capability}: {e}"))
    }

    /// Shut modules down in reverse dependency order.
    pub fn shutdown(&mut self) {
        // Anything elevated on a module's behalf is still running, and closing
        // the window is not a reason to leave a root process chewing through a
        // disk with nothing left to report to.
        stop_all_elevations(&self.logger);
        for (_, conn) in self.connections.iter().rev() {
            conn.shutdown();
        }
        self.connections.clear();
        // Nothing runs that reads them: Python's compiled files go.
        self.bytecode = None;
    }
}

/// Dispatch a module→host request. Phase 1 supports `host.call` (broker routing)
/// and `host.log`.
pub(crate) fn host_handler(
    broker: &Broker,
    logger: &Logger,
    method: &str,
    params: Value,
) -> std::result::Result<Value, RpcError> {
    match method {
        "host.call" => broker.route(params),
        "host.subscribe" => broker.subscribe(params),
        "host.emit" => broker.emit(params),
        "host.about" => Ok(host_about()),
        "host.capabilities" => Ok(json!(broker.capabilities())),
        "host.locale" => Ok(json!(limen_proto::locale::current())),
        "host.open" => host_open(params),
        "host.notify" => host_notify(params),
        "host.pick_file" => Ok(host_pick_file()),
        "host.pick_dir" => Ok(host_pick_dir()),
        "host.save_file" => Ok(host_save_file(params)),
        "host.log" => {
            let msg = params.as_str().map(str::to_string).unwrap_or_else(|| params.to_string());
            logger(&format!("[module] {msg}"));
            Ok(Value::Null)
        }
        other => Err(RpcError::new(
            METHOD_NOT_FOUND,
            format!("unknown host method {other}"),
        )),
    }
}

/// Host environment info returned by `host.about`: the OS/arch Limen is running
/// on, its version, the hostname, and the portable base directory it runs from.
pub(crate) fn host_about() -> Value {
    let hostname = std::env::var("HOSTNAME")
        .or_else(|_| std::env::var("COMPUTERNAME"))
        .unwrap_or_default();
    json!({
        "os": std::env::consts::OS,          // "linux" | "windows" | "macos" | …
        "arch": std::env::consts::ARCH,      // "x86_64" | "aarch64" | …
        "family": std::env::consts::FAMILY,  // "unix" | "windows"
        "hostname": hostname,
        "limen_version": env!("CARGO_PKG_VERSION"),
        "base_dir": limen_home().to_string_lossy(),
    })
}

pub(crate) const PY_SDK: &str = include_str!("../../sdk/python/limen_sdk.py");
pub(crate) const JS_SDK: &str = include_str!("../../sdk/js/limen.js");
