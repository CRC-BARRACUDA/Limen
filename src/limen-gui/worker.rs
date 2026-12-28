//! The engine worker thread.
//!
//! `limen-core`'s `Engine` runs modules and makes *blocking* calls, and registry
//! operations hit the disk/network. To keep the UI responsive, all of it lives
//! on a dedicated thread: the UI sends [`Command`]s and drains [`Event`]s each
//! frame.

use std::path::PathBuf;
use std::sync::Arc;
use std::sync::mpsc::{Receiver, Sender, channel};
use std::thread;

use std::collections::HashMap;

use limen_core::{
    Engine, ModuleSpec, UpdateInfo, apply_update, can_install, check_update, install_runtime, paths,
};
use limen_registry::{Lockfile, Registry, RemoteModule, TrustStore, digest_dir};
use serde_json::Value;

/// A snapshot of installed modules plus which ones came from a git install
/// (recorded in the lockfile) — the rest were placed manually.
pub struct ModuleSnapshot {
    pub specs: Vec<ModuleSpec>,
    pub git_installed: Vec<String>,
    /// name → (branch, short commit) for git-installed modules.
    /// And which of the team's keys signed it (empty: none did).
    pub git_meta: std::collections::HashMap<String, (String, String, String)>,
    /// The modules that are installed and not loaded, by what each goes
    /// by: the version that would run here was revoked. They are among
    /// `specs`, and in `failed` with why.
    pub stopped: std::collections::HashMap<String, limen_registry::Revoked>,
    /// The modules from the website that are installed and not loaded
    /// because they are not what was installed, by what each goes by:
    /// each can be fetched again. They are among `specs`, and in
    /// `failed` with why.
    pub altered: std::collections::HashSet<String>,
    /// The modules that run and are not updated, by what each goes by:
    /// the user's access to them ended — signed out, removed from the
    /// workspace, taken back. Nothing is wrong with them.
    pub not_updated: HashMap<String, limen_registry::NotUpdated>,
    /// The organizations' modules whose version here is one anybody is
    /// shown, by what each goes by → its page on the website, where it
    /// is reported.
    pub report: HashMap<String, String>,
    /// name → what Limen says of it (official, modified, third-party,
    /// local) and where it was installed from. Worked out here: it reads
    /// each module's files.
    pub standing: HashMap<String, (limen_registry::Standing, String)>,
    /// name → error, for modules that failed to start (shown in their tab).
    pub failed: HashMap<String, String>,
    /// Sensitive modules whose current on-disk digest matches the trust store.
    /// Computed here (worker thread) because digesting a module dir hashes all
    /// its files — some large — and must never run on the UI thread.
    pub trusted: Vec<String>,
    /// Every capability a *running* module provides. Not the same as what is
    /// installed: a module that failed to start, or is waiting on an
    /// interpreter, provides nothing yet.
    pub loaded: Vec<String>,
    /// What to ask about updates of: each installed module's name, the
    /// repository an older Limen installed it from (empty for the website's
    /// own, which is its name) and its version.
    pub update_refs: Vec<(String, String, String)>,
    /// The capabilities several modules provide, each with those modules:
    /// the one that runs first, then the ones put aside for it.
    pub contested: Vec<(String, Vec<String>)>,
}

/// Why the website gave nothing: what the Modules page says in the user's
/// language, with a way to ask again.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NoAnswer {
    /// It could not be asked. The reason, as it came: for the small print.
    Unavailable(String),
    /// It says "too many requests".
    Busy,
    /// It answered, and the answer was a refusal: in its own words.
    Refused(String),
}

impl NoAnswer {
    pub fn of(error: &limen_registry::WebError) -> Self {
        use limen_registry::WebError;
        match error {
            WebError::Unavailable(why) => NoAnswer::Unavailable(why.clone()),
            WebError::Busy => NoAnswer::Busy,
            WebError::Missing { .. } | WebError::NotSaved(_) | WebError::TooLarge(_) => {
                NoAnswer::Refused(error.to_string())
            }
        }
    }

    /// The website being away or busy, when that is why `error` happened.
    /// A refusal is about the one thing asked for, and stays the error it is.
    pub fn behind(error: &anyhow::Error) -> Option<Self> {
        limen_registry::website_error(error)
            .map(Self::of)
            .filter(|no| !matches!(no, NoAnswer::Refused(_)))
    }
}

/// An install or update that did not go through: which it was.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HeldInstall {
    /// A module of the website's, by its name.
    Add {
        name: String,
    },
    Update(String),
    /// The modules an optional function asked for. What they were is kept by
    /// the window that offered them, which is still open.
    Optional,
}

/// A request from the UI to the worker.
pub enum Command {
    /// Re-list installed modules from the already-loaded engine (no disk scan).
    Refresh,
    /// Re-scan the module directories and rebuild the engine — picks up added
    /// modules and drops ones whose folder is gone. Heavier than `Refresh`.
    Reload,
    /// List the modules of the website's catalogue.
    ListRemote,
    /// Invoke `capability.method(params)`. `tag` routes the result back.
    Run {
        tag: RunTag,
        capability: String,
        method: String,
        params: Value,
    },
    /// Ask the website which workspaces the signed-in user belongs to:
    /// answered with [`Event::Workspaces`].
    ListWorkspaces,
    /// The workspace Limen works in is now this one; `None`: no workspace.
    Workspace(Option<limen_core::workspace::CurrentWorkspace>),
    /// Somebody signed in, or out: what the worker holds of the sign-in
    /// was the last user's, and is let go of.
    SignInChanged,
    /// Install the website's module `name` (and its dependencies), as its
    /// card has it.
    AddModule { name: String },
    /// [`Command::AddModule`] again, after [`Event::OrganizationQuestion`]
    /// and the user's yes: the organization and the keys they agreed to.
    AddAgreed {
        name: String,
        agreed: limen_registry::Agreement,
    },
    /// Re-install an installed module from its locked source (update in place).
    UpdateModule { name: String },
    /// Install the modules an optional function needs, each from the entry in
    /// the asking module's `[optional.dependencies]` (`owner_dir` is where a
    /// relative `path` in one is resolved from) — and start them **without
    /// restarting anything else**, so the module that asked still has
    /// whatever the user was doing in it.
    AddOptional {
        owner_dir: PathBuf,
        deps: Vec<(String, limen_proto::DepSpec)>,
    },
    /// Internal: a threaded module download finished — report it, then reload
    /// (engine work must happen back on the worker thread).
    FinishAdd { status: String, ok: bool },
    /// Internal: the modules of an [`Command::AddOptional`] are on disk (or
    /// are not: `error`). `changed` are the ones whose files are new.
    FinishOptional { changed: Vec<String>, error: Option<String> },
    /// Internal: threaded interpreter downloads finished — report, then reload.
    /// `soft`: start what is waiting on them and leave the rest running.
    FinishRuntimes { status: String, soft: bool },
    /// Internal: versions installed here are on record as revoked — the
    /// check found them, or an answer changed what runs. A module that
    /// runs one of them is stopped now, and the window is told what is
    /// revoked and what there is to do about it.
    Revoked,
    /// The user's answer about a revoked version: one answer, for every
    /// workspace that runs it.
    AnswerRevoked {
        module: String,
        version: String,
        answer: limen_registry::Answer,
    },
    /// Uninstall a registry-installed module.
    RemoveModule(String),
    /// Download and apply an available app update, then restart.
    ApplyUpdate { info: UpdateInfo },
    /// Re-run the app-update check (e.g. after dev mode changed the source).
    CheckUpdate,
    /// Internal: the hourly check of the website — ask it which installed
    /// modules have a newer version.
    CheckModules,
    /// Try again to move the modules an older Limen installed to this one's
    /// layout: the modules are stopped first, so that nothing holds their
    /// files, and started again after.
    RetryMigration,
    /// Shut modules down and exit the worker.
    Quit,
}

/// What a run was for, so its result routes back correctly.
#[derive(Clone, PartialEq, Eq)]
pub enum RunTag {
    Ui {
        module: String,
    },
    /// A button, a menu entry, or a step of an `auto` chain — carrying the
    /// module tab it was issued from, when it was issued from one.
    ///
    /// Without that, an answer had nowhere of its own to land and was given to
    /// whatever tab happened to be on screen when it arrived: a search still
    /// polling in one tab painted its own screen over the module the user had
    /// switched to, and went on painting it, because the view it delivered
    /// carried the next step of the same loop.
    Action {
        module: Option<String>,
    },
    /// A row action whose result view opens in a detail tab (`id`).
    Detail {
        id: u64,
    },
}

/// A message from the worker back to the UI.
pub enum Event {
    /// Engine (re)started; here's the installed set.
    Ready(ModuleSnapshot),
    /// Updated installed set (after `Refresh` / install / remove).
    Modules(ModuleSnapshot),
    /// An install or update was refused: these modules are not signed by the
    /// team. Nothing of them was installed, and the user is told — not
    /// asked: there is no installing them all the same.
    ModulesUnsigned {
        modules: Vec<limen_registry::UnsignedModule>,
    },
    /// The signed-in user's workspaces that use Limen, as the website has
    /// them — or why it did not say.
    Workspaces(Result<Vec<limen_registry::website::Workspace>, limen_registry::MemberError>),
    /// The current workspace's modules were not listed — nobody is signed
    /// in, or access to it ended: the list that follows is the one anybody
    /// is shown. `workspace` is its name.
    NoWorkspaceList {
        workspace: String,
        why: limen_registry::MemberError,
    },
    /// An install stopped at a question: the module is an organization's,
    /// signed by a key of its own, and the user has not agreed to that
    /// organization or not confirmed that key. Nothing was installed.
    /// `asked`: what was asked for, to ask for it again on a yes.
    OrganizationQuestion {
        asked: String,
        question: limen_registry::OrganizationQuestion,
    },
    /// An install was refused: the module is not signed by the organization
    /// it is said to be of. Told, not asked.
    NotTheOwners(limen_registry::NotTheOwners),
    /// An install was refused: a module of that name is already installed
    /// from another repository. To be shown, with removing it as the way on.
    NameTaken { name: String, installed: String, wanted: String },
    /// An [`Command::AddOptional`] is over, and whatever it installed has been
    /// started. `restarted` are modules that were running and were started
    /// again, on new files; `error` is why it did not go through.
    OptionalDone { restarted: Vec<String>, error: Option<String> },
    /// One available module resolved (streamed as it's fetched, in parallel).
    RemoteFound(RemoteModule),
    /// The website gave no list. This is the one it gave last, read from
    /// the disk: to be shown as old, with nothing to install from it.
    RemoteRemembered(Vec<RemoteModule>),
    /// The available-module listing finished (`Ok`), or the website gave
    /// none.
    RemoteDone(Result<(), NoAnswer>),
    /// An install or update did not happen because the website is away or
    /// busy. `update`: it was an update. Said in the user's language, in
    /// place of the failure's own words.
    WebsiteDown {
        name: String,
        update: bool,
        why: NoAnswer,
    },
    /// A run finished.
    RunDone {
        tag: RunTag,
        result: Result<Value, String>,
    },
    /// A registry operation finished (human-readable outcome).
    Status(String),
    /// A host/module log line (for the debug console).
    Log(String),
    /// A newer app version is available.
    UpdateAvailable(UpdateInfo),
    /// The update was not applied: it is not signed by the team (or by a key
    /// that is not the team's — which). Refused: the user is told, not asked.
    UpdateUnsigned { unknown_key: Option<String> },
    /// The revoked versions that are installed, as the user is told of
    /// them — all of them, each time: the ones still to be answered
    /// about, the ones kept, and the ones waiting to be rolled back where
    /// Limen works now. Empty: nothing installed is revoked.
    Revoked(Vec<limen_registry::RevokedShown>),
    /// The worker goes by this workspace's versions now — `None`: by no
    /// workspace's — and the modules that follow are the ones it runs.
    InWorkspace(Option<limen_core::workspace::CurrentWorkspace>),
    /// Installed git modules that have a newer release: name → latest version.
    ModuleUpdates(HashMap<String, String>),
    /// The modules that run and are not updated, as they are now
    /// ([`ModuleSnapshot::not_updated`]): the website or the sign-in said
    /// something new of the user's access. No module was touched.
    NotUpdated(HashMap<String, limen_registry::NotUpdated>),
    /// The move of an older Limen's modules has something to say: a module
    /// that could not be moved, one left in place, that it was not tried
    /// because another user than its owner runs Limen — or why it could not start.
    Migration(Result<limen_registry::Migration, String>),
    /// The website answered, and these modules — installed by an older
    /// Limen from the team's repositories — are on record as the website's
    /// now. What is shown of them is out of date.
    Converted(Vec<String>),
    /// A portable interpreter is being installed (`Some(name)`), or done (`None`).
    RuntimeInstalling(Option<String>),
    /// The engine could not start.
    Fatal(String),
}

pub struct Worker {
    pub tx: Sender<Command>,
    pub rx: Receiver<Event>,
}

impl Worker {
    pub fn spawn(dirs: Vec<PathBuf>) -> Self {
        let (cmd_tx, cmd_rx) = channel::<Command>();
        let (evt_tx, evt_rx) = channel::<Event>();
        // The check of the website: at startup, then once an hour while
        // Limen is open — for a newer Limen here, and for newer modules by
        // the worker, told from here (own thread so it never blocks module
        // loading). A newly-seen version fires a native OS notification
        // once and surfaces the in-app pill.
        {
            let evt_tx = evt_tx.clone();
            let cmd_tx = cmd_tx.clone();
            thread::spawn(move || {
                // Give the OS the app's identity first, so its notifications are
                // labelled with Limen's own icon rather than a bare name. Does a
                // little process work, hence off the UI thread with the check.
                limen_core::register_notifier();
                let current = env!("CARGO_PKG_VERSION");
                let mut last_notified: Option<String> = None;
                loop {
                    if let Some(info) = check_update(current)
                        && last_notified.as_deref() != Some(info.latest.as_str())
                    {
                        last_notified = Some(info.latest.clone());
                        limen_core::notify(
                            "Limen update available",
                            &format!(
                                "Version {} is available (you have {}).",
                                info.latest, info.current
                            ),
                        );
                        let _ = evt_tx.send(Event::UpdateAvailable(info));
                    }
                    // An hour, give or take: Limens started together do
                    // not ask together.
                    use limen_registry::website::{next_check, random};
                    thread::sleep(next_check(random()));
                    // The modules, in the same round. The worker gone:
                    // Limen is closing.
                    if cmd_tx.send(Command::CheckModules).is_err() {
                        return;
                    }
                }
            });
        }
        // The worker keeps a sender so background install threads can hand engine
        // work (reloads) back to it.
        let self_tx = cmd_tx.clone();
        thread::spawn(move || run(dirs, cmd_rx, evt_tx, self_tx, true));
        Worker {
            tx: cmd_tx,
            rx: evt_rx,
        }
    }

    /// The worker and nothing it does unasked: no update check, no interpreter
    /// fetched at start or after an install. For a test, which must not reach the network because
    /// it started.
    #[doc(hidden)]
    pub fn spawn_bare(dirs: Vec<PathBuf>) -> Self {
        let (cmd_tx, cmd_rx) = channel::<Command>();
        let (evt_tx, evt_rx) = channel::<Event>();
        let self_tx = cmd_tx.clone();
        thread::spawn(move || run(dirs, cmd_rx, evt_tx, self_tx, false));
        Worker { tx: cmd_tx, rx: evt_rx }
    }

    pub fn send(&self, cmd: Command) {
        let _ = self.tx.send(cmd);
    }
}

impl Drop for Worker {
    fn drop(&mut self) {
        // Ask, and do not wait. Waiting here is felt as the app hanging on the
        // way out, and nothing needs it any more:
        //
        //   - an elevated command is held by a supervisor that ends it when this
        //     process's sockets close, which the operating system does however
        //     we exit;
        //   - a scripted module reads from stdin, so its interpreter exits when
        //     ours closes;
        //   - a native module is in this process and goes with it.
        //
        // So shutdown is tidy-up that the operating system would do anyway, and
        // the window has already gone.
        let _ = self.tx.send(Command::Quit);
    }
}

fn start_engine(
    dirs: &[PathBuf],
    here: &InWorkspace,
    evt_tx: &Sender<Event>,
) -> Result<Engine, String> {
    let mut engine = Engine::load_in(dirs, here.id()).map_err(|e| format!("{e:#}"))?;
    which_copies_run(&engine, evt_tx);
    // Route all host + module logs into the debug console.
    let log_tx = evt_tx.clone();
    engine.set_logger(Arc::new(move |line: &str| {
        let _ = log_tx.send(Event::Log(line.to_string()));
    }));
    engine.start().map_err(|e| format!("{e:#}"))?;
    Ok(engine)
}

/// The sign-in to ask the website with as a member: the one the keychain
/// holds, made in this window. One is kept for as long as the same user is
/// signed in, so that a token is not fetched for every question.
fn the_session(
    slot: &mut Option<std::sync::Arc<limen_core::account::Session>>,
) -> Option<std::sync::Arc<limen_core::account::Session>> {
    if slot.is_none() {
        let config = limen_core::Config::load().unwrap_or_default();
        *slot = limen_core::workspace::session(&config);
    }
    slot.clone()
}

/// The workspace Limen works in and the sign-in to ask in it with, if
/// there is a workspace and signing in is set up at all.
fn member_now(
    workspace: &Option<limen_core::workspace::CurrentWorkspace>,
    session: &mut Option<std::sync::Arc<limen_core::account::Session>>,
) -> Option<limen_core::workspace::Member> {
    let workspace = workspace.clone()?;
    let session = the_session(session)?;
    Some(limen_core::workspace::Member { workspace, session })
}

/// The workspace the worker works in, with the sign-in, and what its
/// members were last shown as newer than what is installed. That is kept
/// here, in memory, and not on the disk: it names private modules.
#[derive(Clone, Default)]
struct InWorkspace {
    /// The workspace: of each module it is its version that runs. Signed
    /// out it is still that.
    workspace: Option<limen_core::workspace::CurrentWorkspace>,
    member: Option<limen_core::workspace::Member>,
    /// The sign-in, with or without a workspace: what is installed
    /// through another workspace is asked about there as well.
    session: Option<std::sync::Arc<limen_core::account::Session>>,
    newer: std::sync::Arc<std::sync::Mutex<HashMap<String, String>>>,
}

impl InWorkspace {
    /// Another workspace, or another user: what the last one was shown is
    /// not this one's.
    fn now(
        &mut self,
        workspace: &Option<limen_core::workspace::CurrentWorkspace>,
        member: Option<limen_core::workspace::Member>,
        session: Option<std::sync::Arc<limen_core::account::Session>>,
    ) {
        self.workspace = workspace.clone();
        self.member = member;
        self.session = session;
        self.newer = Default::default();
    }

    /// The workspace's id.
    fn id(&self) -> Option<&str> {
        self.workspace.as_ref().map(|w| w.id.as_str())
    }

    /// What of Limen's own folder is loaded in the workspace.
    fn loadable(&self) -> limen_registry::Loadable {
        limen_registry::loadable(&paths::home(), self.id())
    }

    /// The registry of Limen's home, working in the workspace when there
    /// is one.
    fn registry(&self) -> Registry {
        let registry = Registry::new(paths::home());
        match (&self.member, self.id()) {
            (Some(member), _) => member.working(registry),
            // Nobody signed in: its versions all the same.
            (None, Some(id)) => registry.of_workspace(id),
            (None, None) => match &self.session {
                Some(session) => registry.signed_in(session.clone()),
                None => registry,
            },
        }
    }

    /// Which of the installed modules of organizations (`refs`) the
    /// workspace is shown a newer version of. `ask`: ask the website; else
    /// what it said last, less what was updated since.
    fn updates(&self, refs: &[(String, String, String)], ask: bool) -> HashMap<String, String> {
        let mut newer = self.newer.lock().unwrap_or_else(|e| e.into_inner());
        if ask && let Some(found) = self.registry().workspace_updates() {
            *newer = found;
        }
        // What the website said last of a module the user's access to
        // has ended since is not an update to offer.
        let ended = not_updated_now(self);
        // And what anybody is shown as newer, of the organizations'
        // modules that are the same for everybody: with no workspace,
        // and signed out, that is all there is to go by.
        let mut all = self.registry().public_updates(ask).unwrap_or_default();
        all.extend(newer.iter().map(|(id, to)| (id.clone(), to.clone())));
        all.iter()
            .filter(|(id, _)| !ended.contains_key(*id))
            .filter(|(id, to)| {
                refs.iter()
                    .any(|(name, _, has)| name == *id && limen_proto::is_newer(to, has))
            })
            .map(|(id, to)| (id.clone(), to.clone()))
            .collect()
    }
}

/// In the background, ask the website for the workspaces of the one
/// signed in, and tell the window. The website having answered, which of
/// the workspaces that modules are installed under are still theirs is
/// put on record ([`limen_core::workspace::mine`]); from anything else
/// nothing is concluded.
fn list_workspaces(
    who: Option<std::sync::Arc<limen_core::account::Session>>,
    here: &InWorkspace,
    evt: Sender<Event>,
) {
    let here = here.clone();
    thread::spawn(move || {
        let listed = match who {
            Some(who) => limen_core::workspace::mine(who.as_ref()),
            None => Err(limen_registry::MemberError::NotSignedIn(
                "signing in is not set up for this platform".into(),
            )),
        };
        let heard = listed.is_ok();
        let _ = evt.send(Event::Workspaces(listed));
        if heard {
            let _ = evt.send(Event::NotUpdated(not_updated_now(&here)));
        }
    });
}

/// The installed modules that run in the workspace and are not updated,
/// by what each goes by, with why: read from the record and the sign-in,
/// with nobody asked.
fn not_updated_now(here: &InWorkspace) -> HashMap<String, limen_registry::NotUpdated> {
    let registry = here.registry();
    let lock = Lockfile::load(&paths::home().join("limen.lock")).unwrap_or_default();
    lock.modules
        .iter()
        .filter_map(|entry| Some((entry.id(), registry.not_updated(entry)?)))
        .collect()
}

/// What to say of an install that did not go through. Refused as not signed
/// by the team: the GUI is told, to show which; anything else is a failure.
fn held_or_failed(e: anyhow::Error, what: HeldInstall, failed: &str, evt: &Sender<Event>) -> String {
    if let Some(question) = e.downcast_ref::<limen_registry::OrganizationQuestion>() {
        // Only an install that was asked for by name can be asked again.
        if let HeldInstall::Add { name } = &what {
            let _ = evt.send(Event::OrganizationQuestion {
                asked: name.clone(),
                question: question.clone(),
            });
        }
        return format!("not installed: {question}");
    }
    if let Some(refused) = e.downcast_ref::<limen_registry::NotTheOwners>() {
        let _ = evt.send(Event::NotTheOwners(refused.clone()));
        return format!("not installed: {refused}");
    }
    if let Some(taken) = e.downcast_ref::<limen_registry::NameTaken>() {
        let _ = evt.send(Event::NameTaken {
            name: taken.name.clone(),
            installed: taken.installed.clone(),
            wanted: taken.wanted.clone(),
        });
        return format!("not installed: {taken}");
    }
    match e.downcast_ref::<limen_registry::UnsignedModules>() {
        Some(held) => {
            let _ = evt.send(Event::ModulesUnsigned {
                modules: held.modules.clone(),
            });
            "not installed: not signed by the Barracuda team".to_string()
        }
        None => {
            let asked = match &what {
                HeldInstall::Add { name } => Some((name.clone(), false)),
                HeldInstall::Update(name) => Some((name.clone(), true)),
                HeldInstall::Optional => None,
            };
            if let (Some(why), Some((name, update))) = (NoAnswer::behind(&e), asked) {
                let _ = evt.send(Event::WebsiteDown { name, update, why });
            }
            format!("{failed}: {e:#}")
        }
    }
}

/// The lockfile's entries that are the modules that run, by full name: the
/// one a loaded module's files are those of — or, for a name that nothing
/// is loaded under, the one that would be.
fn running(lock: &Lockfile, registry: &Registry, engine: &Engine) -> Vec<String> {
    let same = |a: &std::path::Path, b: &std::path::Path| match (a.canonicalize(), b.canonicalize())
    {
        (Ok(a), Ok(b)) => a == b,
        _ => a == b,
    };
    lock.modules
        .iter()
        // One with no version for this workspace does not run here: it is
        // another workspace's, and here it is a module there is to install.
        .filter(|e| registry.runs(e).is_some())
        .filter(
            // By what each goes by: an organization's `org1/sysinfo` is not
            // the team's `sysinfo`, and neither stands in for the other.
            |e| match engine.modules().iter().find(|m| m.name == e.id()) {
                Some(loaded) => registry
                    .dir_of(e)
                    .is_some_and(|dir| same(&dir, &loaded.cwd)),
                None => lock
                    .by_id(&e.id())
                    .is_some_and(|first| first.full_name() == e.full_name()),
            },
        )
        .map(|e| e.full_name())
        .collect()
}

/// Snapshot the installed modules and read the lockfile to mark which came from
/// a git install (vs. manually placed).
fn snapshot(engine: &Engine, here: &InWorkspace) -> ModuleSnapshot {
    let mut git_installed = Vec::new();
    let mut git_meta = std::collections::HashMap::new();
    let mut standing = HashMap::new();
    let mut not_updated = HashMap::new();
    let mut report = HashMap::new();
    let mut update_refs = Vec::new();
    if let Ok(mut lock) = Lockfile::load(&paths::home().join("limen.lock")) {
        let registry = here.registry();
        // Of several modules with one name one runs, and what is said of a
        // module is said of that one: the user's own copy is not "official"
        // for standing where the team's module is installed too.
        let runs = running(&lock, &registry, engine);
        lock.modules.retain(|e| runs.contains(&e.full_name()));
        for e in &lock.modules {
            standing.insert(e.id(), (registry.standing(e), e.origin()));
            if let Some(why) = registry.not_updated(e) {
                not_updated.insert(e.id(), why);
            }
            if let Some(page) = registry.report_page(e) {
                report.insert(e.id(), page);
            }
        }
        // What Limen installed and can update or remove: everything but a
        // local copy.
        for e in lock.modules.into_iter().filter(|e| e.source != "path") {
            // The version that runs in this workspace.
            let (version, branch, commit, signed_by) = registry
                .runs(&e)
                .map(|i| (i.version, i.branch, i.commit, i.signed_by))
                .unwrap_or_default();
            // Under the name the loaded module has ([`ModuleSpec::name`]).
            let id = e.id();
            update_refs.push((id.clone(), e.repo.clone(), version));
            git_meta.insert(id.clone(), (branch, commit, signed_by));
            git_installed.push(id);
        }
    }
    // Installed, not loaded: a module whose version here was revoked. It
    // is shown as what it is — the module, from its own manifest, with why
    // it does not run — and not as one that is not installed.
    let mut specs = engine.modules().to_vec();
    let mut failed = engine.failed_modules().clone();
    let mut stopped = HashMap::new();
    let mut altered = std::collections::HashSet::new();
    if let Ok(lock) = Lockfile::load(&paths::home().join("limen.lock")) {
        let registry = here.registry();
        for e in &lock.modules {
            let Some(revoked) = registry.stopped(e) else {
                continue;
            };
            let id = e.id();
            if specs.iter().any(|m| m.name == id) {
                continue;
            }
            let Some(dir) = registry.dir_of(e) else {
                continue;
            };
            let owner = e.organization();
            if let Ok(spec) = limen_host::ModuleSpec::from_manifest_dir_of(&dir, owner.as_deref()) {
                failed.insert(
                    id.clone(),
                    format!("installed, not loaded: {}", revoked.why()),
                );
                stopped.insert(id, revoked);
                specs.push(spec);
            }
        }
        // And one from the website that is not what was installed — a
        // directory that was not installed with it, a file changed, added
        // or deleted: shown with why, the same way.
        for (id, why) in here.loadable().altered {
            if specs.iter().any(|m| m.name == id) {
                continue;
            }
            let Some(e) = lock.by_id(&id) else {
                continue;
            };
            let Some(dir) = registry.dir_of(e) else {
                continue;
            };
            let owner = e.organization();
            if let Ok(spec) = limen_host::ModuleSpec::from_manifest_dir_of(&dir, owner.as_deref()) {
                failed.insert(id.clone(), format!("installed, not loaded: {why}"));
                altered.insert(id);
                specs.push(spec);
            }
        }
    }
    // Trust check (digests each sensitive module's dir) — on the worker thread.
    let trust = TrustStore::load(&paths::home()).unwrap_or_default();
    let trusted: Vec<String> = specs
        .iter()
        .filter(|m| m.permissions.sensitive())
        .filter_map(|m| {
            let digest = digest_dir(&m.cwd).ok()?;
            trust.is_trusted(&m.name, &digest).then(|| m.name.clone())
        })
        .collect();

    ModuleSnapshot {
        specs,
        git_installed,
        git_meta,
        standing,
        failed,
        stopped,
        altered,
        not_updated,
        report,
        trusted,
        update_refs,
        loaded: engine.capabilities(),
        contested: engine.contested(),
    }
}

/// `(name, repo, installed_version)` for each module installed from a
/// repository — the set to check for available updates. The repository is
/// the one it was installed from, as the lockfile has it: what a manifest
/// says of its own repository is a link, and a module need not have one.
fn update_check_refs(snap: &ModuleSnapshot) -> Vec<(String, String, String)> {
    let loaded: std::collections::HashSet<&String> = snap.specs.iter().map(|m| &m.name).collect();
    snap.update_refs
        .iter()
        .filter(|(name, _, _)| loaded.contains(name))
        .cloned()
        .collect()
}

/// In the background, report which installed modules have a newer version
/// in the website's catalogue.
///
/// `ask`: ask the website for the catalogue — at start, once an hour, and
/// when the user asks. Otherwise the catalogue as it was last read is gone
/// by, with no request: what changed is what is installed here, which the
/// website has nothing new to say about.
///
/// In a workspace, an organization's module is compared with what that
/// workspace is shown of it (`here`).
fn spawn_update_check(
    refs: Vec<(String, String, String)>,
    ask: bool,
    here: &InWorkspace,
    evt_tx: Sender<Event>,
) {
    let here = here.clone();
    if refs.is_empty() {
        // Nothing left to check is an answer too: without it the last list
        // stays, and a module no longer installed from git keeps its update.
        let _ = evt_tx.send(Event::ModuleUpdates(HashMap::new()));
        return;
    }
    thread::spawn(move || {
        // The website's catalogue, in one answer. When it cannot be asked,
        // or says "too many requests", the round is skipped: what the last
        // one found stays on the screen.
        //
        // The same answer says which of an older Limen's installs are the
        // website's modules: their entries are put right from it.
        if !ask {
            if let Some(mut updates) = limen_registry::known_updates(&refs) {
                updates.extend(here.updates(&refs, false));
                let _ = evt_tx.send(Event::ModuleUpdates(updates));
            }
            return;
        }
        if let Some((mut updates, converted)) = Registry::new(paths::home()).check_updates(&refs) {
            if !converted.is_empty() {
                let _ = evt_tx.send(Event::Converted(converted));
            }
            updates.extend(here.updates(&refs, true));
            let _ = evt_tx.send(Event::ModuleUpdates(updates));
        }
        // The same round heard whether the workspace is still the
        // user's, and still shown each module.
        let _ = evt_tx.send(Event::NotUpdated(not_updated_now(&here)));
    });
}

/// In the background, ask the website which installed versions were
/// revoked — the one that runs, in any workspace — and put them on
/// record: from then on they are installed and not loaded. The website
/// off, signed out, a list that is not one: nothing is read, and nothing
/// changes.
fn spawn_revocation_check(here: &InWorkspace, evt_tx: Sender<Event>, cmd_tx: Sender<Command>) {
    let registry = here.registry();
    thread::spawn(move || {
        let checked = registry.check_revocations(limen_registry::Wait::No);
        match checked {
            Ok(checked) => {
                for revoked in &checked.new {
                    let _ = evt_tx.send(Event::Log(format!(
                        "[modules] {} {} is installed and not loaded: {}",
                        revoked.module,
                        revoked.version,
                        revoked.why()
                    )));
                }
                for revoked in &checked.undone {
                    let _ = evt_tx.send(Event::Log(format!(
                        "[modules] {} {} is no longer revoked{}",
                        revoked.module,
                        revoked.version,
                        match revoked.undone {
                            true => "; it was turned off, and stays off until it is turned on",
                            false => "",
                        }
                    )));
                }
                // One that was stopped and never answered about runs
                // again: the modules are started as they are now.
                if checked.undone.iter().any(|revoked| !revoked.undone) {
                    let _ = cmd_tx.send(Command::Reload);
                }
                // Stopped at once, a running one too — the engine is the
                // worker's — and then the user is asked.
                if !checked.new.is_empty() || !checked.undone.is_empty() {
                    let _ = cmd_tx.send(Command::Revoked);
                }
            }
            Err(e) => {
                let _ = evt_tx.send(Event::Log(format!(
                    "[modules] what was revoked was not checked: {e:#}"
                )));
            }
        }
    });
}

/// In the background, tell the window of the revoked versions that are
/// installed: what each is, where it runs, and what rolling back would
/// bring here — asked of the website when nothing earlier is on the disk.
fn tell_revoked(here: &InWorkspace, evt_tx: Sender<Event>) {
    let registry = here.registry();
    thread::spawn(move || match registry.revoked_shown(true) {
        Ok(shown) => {
            let _ = evt_tx.send(Event::Revoked(shown));
        }
        Err(e) => {
            let _ = evt_tx.send(Event::Log(format!(
                "[modules] what was revoked is not known: {e:#}"
            )));
        }
    });
}

/// Whether a module that runs now is one that is to be stopped: its
/// version here is on record as revoked, and was not kept.
fn runs_a_stopped_one(engine: &Engine, here: &InWorkspace) -> bool {
    let stopped = here.loadable().stopped;
    engine
        .modules()
        .iter()
        .any(|m| stopped.iter().any(|(id, _)| *id == m.name))
}

/// What to say of an answer about a revoked version that went through.
fn answered_status(
    module: &str,
    version: &str,
    answer: limen_registry::Answer,
    answered: &limen_registry::Answered,
) -> String {
    use limen_registry::{Answer, Choice};
    // A later answer replaced an earlier one: what changed, first.
    let now = match answer {
        Answer::Keep => "keep",
        Answer::Wait => "wait",
        Answer::Remove => "remove",
        Answer::RollBack => "rollback",
    };
    let changed = match answered.was {
        Some(Choice::Keep) if now != "keep" => format!("was: keep, now: {now}. "),
        Some(Choice::Wait) if now != "wait" => format!("was: wait, now: {now}. "),
        _ => String::new(),
    };
    let done = answered_done(module, version, answer, answered);
    format!("{changed}{done}")
}

fn answered_done(
    module: &str,
    version: &str,
    answer: limen_registry::Answer,
    answered: &limen_registry::Answered,
) -> String {
    use limen_registry::Answer;
    match answer {
        Answer::Keep if !answered.revoked => format!("{module} {version} is turned on again"),
        Answer::Keep => format!("{module} {version} is kept, though it was revoked"),
        Answer::Wait => format!("{module} {version} stays installed and is not loaded"),
        Answer::Remove if answered.removed => format!("removed {module}"),
        Answer::Remove => format!(
            "removed {module} {version}; another workspace runs another version of {module}"
        ),
        Answer::RollBack => match (answered.rolled_back.first(), answered.left.is_empty()) {
            // What the disk had; the website has a newer earlier one.
            (Some((_, to)), true) if answered.newer_with_update.is_some() => format!(
                "{module} was rolled back to {to}; {} is available with update",
                answered.newer_with_update.as_deref().unwrap_or_default()
            ),
            (Some((_, to)), true) => format!("{module} was rolled back to {to}"),
            (Some((_, to)), false) => format!(
                "{module} was rolled back to {to}; where there was nothing to roll back to it \
                 stays turned off"
            ),
            (None, _) => format!(
                "{module} {version} was not rolled back: there is no earlier version to go \
                 back to. It stays turned off"
            ),
        },
    }
}

/// In the background, install a portable interpreter for every runtime a loaded
/// scripted module needs but that isn't bundled yet, then reload (via
/// `FinishRuntimes`) so those modules run on the bundled interpreter. This makes
/// the app self-contained — it stops depending on a system Python/Node/Lua.
///
/// `soft`: afterwards start only what was waiting on an interpreter, rather
/// than everything. Returns whether there was anything to install.
fn bundle_runtimes(
    engine: &Engine,
    evt_tx: &Sender<Event>,
    cmd_tx: &Sender<Command>,
    soft: bool,
) -> bool {
    let todo: Vec<_> = engine
        .unbundled_runtimes()
        .into_iter()
        .filter(|rt| can_install(*rt))
        .collect();
    if todo.is_empty() {
        return false;
    }
    let evt_tx = evt_tx.clone();
    let cmd_tx = cmd_tx.clone();
    thread::spawn(move || {
        let mut done: Vec<String> = Vec::new();
        for rt in todo {
            let _ = evt_tx.send(Event::RuntimeInstalling(Some(rt.display().to_string())));
            let _ = evt_tx.send(Event::Status(format!(
                "installing {} runtime…",
                rt.display()
            )));
            match install_runtime(rt) {
                Ok(()) => done.push(format!("bundled {} runtime", rt.display())),
                Err(e) => {
                    let _ =
                        evt_tx.send(Event::Status(format!("{} setup failed: {e}", rt.display())));
                }
            }
        }
        let _ = evt_tx.send(Event::RuntimeInstalling(None));
        let _ = cmd_tx.send(Command::FinishRuntimes {
            status: done.join("; "),
            soft,
        });
    });
    true
}

/// Install each of `deps` and say which modules have new files because of it.
///
/// Installing a module installs what it requires too, and that re-fetches
/// modules that were here already. Most of those come back byte for byte the
/// same, and a module whose files did not change has no reason to be
/// restarted — so the digests in the lockfile are compared before and after,
/// and only what differs is named.
fn install_optional(
    owner_dir: &std::path::Path,
    deps: &[(String, limen_proto::DepSpec)],
) -> (Vec<String>, anyhow::Result<()>) {
    let home = paths::home();
    let before: HashMap<String, String> = Lockfile::load(&home.join("limen.lock"))
        .map(|l| {
            l.modules
                .into_iter()
                .map(|e| (e.name.clone(), e.digest().to_string()))
                .collect()
        })
        .unwrap_or_default();
    let mut changed: Vec<String> = Vec::new();
    for (name, dep) in deps {
        let report = Registry::new(home.clone())
            .add_dependency(name, dep, owner_dir)
            .map_err(|e| e.context(format!("installing {name}")));
        match report {
            Ok(report) => {
                for entry in report.installed {
                    if before.get(&entry.name).map(String::as_str) != Some(entry.digest())
                        && !changed.contains(&entry.name)
                    {
                        changed.push(entry.name);
                    }
                }
            }
            Err(e) => return (changed, Err(e)),
        }
    }
    (changed, Ok(()))
}

/// Move what an older Limen installed to this Limen's layout, and clear what
/// an update left behind. Said to the user only when there is something to
/// say: a module that could not be moved or was left where it is, that Limen
/// is run by another user than its owner, or that the move could not start.
fn prepare_modules(here: &InWorkspace, evt_tx: &Sender<Event>) {
    use limen_registry::Migration;
    match limen_registry::prepare(&paths::home()) {
        Ok(Migration::NotNeeded) => which_runs(here, evt_tx),
        Ok(outcome) => {
            which_runs(here, evt_tx);
            for line in outcome.lines() {
                let _ = evt_tx.send(Event::Log(format!("[modules] {line}")));
            }
            // A window for what the user has to know once. One of their own
            // that stays where it is, said again at every start, is a line
            // in the log.
            let quiet = |moved: &limen_registry::Moved| {
                moved.left.is_empty() || (moved.moved.is_empty() && moved.adopted.is_empty())
            };
            if !matches!(&outcome, Migration::Done(moved) if quiet(moved)) {
                let _ = evt_tx.send(Event::Migration(Ok(outcome)));
            }
        }
        Err(e) => {
            let _ = evt_tx.send(Event::Log(format!("[modules] {e:#}")));
            // Only a move that is waiting is worth a window: any other
            // trouble with the lockfile is said where it is used.
            if limen_registry::migration_pending(&paths::home()) {
                let _ = evt_tx.send(Event::Migration(Err(format!("{e:#}"))));
            }
        }
    }
}

/// Say which module runs where there are two of one name: the user's own
/// copy, in place of the installed one.
fn which_runs(here: &InWorkspace, evt_tx: &Sender<Event>) {
    for note in here.loadable().notes {
        let _ = evt_tx.send(Event::Log(format!("[modules] {note}")));
    }
}

/// And the copies outside Limen's own folder — a directory of the
/// settings, `./modules` — once the modules are read: which runs in place
/// of which.
fn which_copies_run(engine: &Engine, evt_tx: &Sender<Event>) {
    let own = limen_registry::loadable(&paths::home(), engine.workspace()).notes;
    for note in engine.in_place() {
        if !own.contains(&note) {
            let _ = evt_tx.send(Event::Log(format!("[modules] {note}")));
        }
    }
    // Where several provide one capability: what changed hands, which
    // runs and which do not.
    for note in engine.holder_notes().iter().chain(&engine.contest_lines()) {
        let _ = evt_tx.send(Event::Log(format!("[modules] {note}")));
    }
}

/// Restart the engine after the installed set changed.
fn reload(
    engine: &mut Engine,
    dirs: &[PathBuf],
    here: &InWorkspace,
    evt_tx: &Sender<Event>,
) -> bool {
    engine.shutdown();
    // Discovery (reads manifests off disk) is cheap; (re)starting modules —
    // spawning interpreters, dlopen-ing native libs, running each `initialize` —
    // is the slow part. So refresh the manager list from discovery *first*, then
    // start the modules: clicking Reload updates the cards immediately instead of
    // freezing on the restart.
    let mut e = match Engine::load_in(dirs, here.id()).map_err(|err| format!("{err:#}")) {
        Ok(e) => e,
        Err(err) => {
            let _ = evt_tx.send(Event::Fatal(err));
            return false;
        }
    };
    which_copies_run(&e, evt_tx);
    let log_tx = evt_tx.clone();
    e.set_logger(Arc::new(move |line: &str| {
        let _ = log_tx.send(Event::Log(line.to_string()));
    }));
    let _ = evt_tx.send(Event::Modules(snapshot(&e, here)));

    if let Err(err) = e.start().map_err(|err| format!("{err:#}")) {
        let _ = evt_tx.send(Event::Fatal(err));
        return false;
    }
    *engine = e;
    let snap = snapshot(engine, here);
    spawn_update_check(update_check_refs(&snap), false, here, evt_tx.clone());
    let _ = evt_tx.send(Event::Modules(snap));
    true
}

fn run(
    dirs: Vec<PathBuf>,
    cmd_rx: Receiver<Command>,
    evt_tx: Sender<Event>,
    cmd_tx: Sender<Command>,
    bundle_at_start: bool,
) {
    // The sign-in to ask the website with as a member, once it is needed,
    // and the workspace to ask in: the setting's, until the window says
    // another.
    let mut session: Option<std::sync::Arc<limen_core::account::Session>> = None;
    let mut workspace = limen_core::workspace::current();
    // What the user said yes to in an install that is still asking: by
    // the name that was asked for.
    let mut said_yes: HashMap<String, Vec<limen_registry::Agreement>> = HashMap::new();
    let mut here = InWorkspace::default();
    here.now(
        &workspace,
        member_now(&workspace, &mut session),
        the_session(&mut session),
    );
    // Before any module is loaded: what an older Limen installed is moved
    // to where this one keeps it.
    prepare_modules(&here, &evt_tx);
    let mut engine = match start_engine(&dirs, &here, &evt_tx) {
        Ok(e) => e,
        Err(err) => {
            let _ = evt_tx.send(Event::Fatal(err));
            return;
        }
    };
    let snap = snapshot(&engine, &here);
    spawn_update_check(update_check_refs(&snap), true, &here, evt_tx.clone());
    // And whether a version installed here was revoked while Limen was
    // closed. Not before the modules start: none waits for the website.
    if bundle_at_start {
        spawn_revocation_check(&here, evt_tx.clone(), cmd_tx.clone());
    }
    // What is on record already — left unanswered, or still to be rolled
    // back here — is said again at each start.
    if limen_registry::Revocations::load(&paths::home()).is_ok_and(|r| !r.revoked.is_empty()) {
        tell_revoked(&here, evt_tx.clone());
    }
    let _ = evt_tx.send(Event::Ready(snap));
    // Bundle a portable interpreter for any already-installed scripted module
    // that's running on a system one, so the app becomes self-contained.
    if bundle_at_start {
        bundle_runtimes(&engine, &evt_tx, &cmd_tx, false);
    }

    // Modules an optional install restarted, kept while it waits on an
    // interpreter, to be reported with its end.
    let mut optional_restarted: Vec<String> = Vec::new();

    while let Ok(cmd) = cmd_rx.recv() {
        match cmd {
            Command::Refresh => {
                let snap = snapshot(&engine, &here);
                spawn_update_check(update_check_refs(&snap), false, &here, evt_tx.clone());
                let _ = evt_tx.send(Event::Modules(snap));
            }
            Command::Reload => {
                // Rebuild the engine from disk (Event::Modules is sent inside).
                reload(&mut engine, &dirs, &here, &evt_tx);
            }
            Command::RetryMigration => {
                // Stopped, so that no running module holds a file that is to
                // be renamed; started again from wherever they are now.
                engine.shutdown();
                prepare_modules(&here, &evt_tx);
                if !reload(&mut engine, &dirs, &here, &evt_tx) {
                    return;
                }
            }
            Command::SignInChanged => {
                session = None;
                here.now(
                    &workspace,
                    member_now(&workspace, &mut session),
                    the_session(&mut session),
                );
                said_yes.clear();
                // Signed out, a workspace's modules run on and are not
                // updated; signed in, they are again.
                let _ = evt_tx.send(Event::NotUpdated(not_updated_now(&here)));
            }
            Command::Workspace(to) => {
                // What is loaded, before and after: each module's version
                // is the workspace's.
                let was = here.loadable().dirs;
                workspace = to;
                here.now(
                    &workspace,
                    member_now(&workspace, &mut session),
                    the_session(&mut session),
                );
                said_yes.clear();
                engine.set_workspace(here.id());
                let _ = evt_tx.send(Event::InWorkspace(workspace.clone()));
                // Another version of a module, one more or one fewer:
                // the modules are started again, as that workspace has
                // them. Nothing to change: nothing is touched.
                if here.loadable().dirs != was {
                    for note in here.loadable().notes {
                        let _ = evt_tx.send(Event::Log(format!("[modules] {note}")));
                    }
                    if !reload(&mut engine, &dirs, &here, &evt_tx) {
                        return;
                    }
                }
                // What this workspace is shown as newer, and not the last
                // one's.
                let snap = snapshot(&engine, &here);
                spawn_update_check(update_check_refs(&snap), true, &here, evt_tx.clone());
                // And what is revoked as this workspace has it: a version
                // that is still to be rolled back here is offered here.
                if limen_registry::Revocations::load(&paths::home())
                    .is_ok_and(|r| !r.revoked.is_empty())
                {
                    tell_revoked(&here, evt_tx.clone());
                }
            }
            Command::ListWorkspaces => {
                list_workspaces(the_session(&mut session), &here, evt_tx.clone());
            }
            Command::ListRemote => {
                // Off-thread so the worker stays responsive: the website's
                // catalogue is the whole list in one answer.
                let evt = evt_tx.clone();
                let member = here.member.clone();
                let here = here.clone();
                thread::spawn(move || {
                    // In a workspace: what its members are shown — its
                    // private modules among them. Asked as a member, or the
                    // list is the one anybody is shown, and that is said.
                    if let Some(member) = member {
                        use limen_registry::{MemberError, WebError};
                        let listed = limen_registry::list_modules_in(&member.asking());
                        // Access to the workspace ended, or it is there.
                        here.registry().heard(&listed);
                        let _ = evt.send(Event::NotUpdated(not_updated_now(&here)));
                        match listed {
                            Ok(modules) => {
                                for mut m in modules {
                                    m.through = Some(member.workspace.name.clone());
                                    let _ = evt.send(Event::RemoteFound(m));
                                }
                                let _ = evt.send(Event::RemoteDone(Ok(())));
                                return;
                            }
                            // The website away is the website away: said
                            // by the public list's own failure, below.
                            Err(MemberError::Web(WebError::Unavailable(_) | WebError::Busy)) => {}
                            Err(why) => {
                                let _ = evt.send(Event::NoWorkspaceList {
                                    workspace: member.workspace.name.clone(),
                                    why,
                                });
                            }
                        }
                    }
                    match limen_registry::list_modules(limen_registry::Wait::Yes) {
                        Ok(modules) => {
                            for m in modules {
                                let _ = evt.send(Event::RemoteFound(m));
                            }
                            let _ = evt.send(Event::RemoteDone(Ok(())));
                        }
                        // There is nowhere else to ask. What it said last
                        // is still on the disk.
                        Err(no) => {
                            let _ = evt.send(Event::RemoteRemembered(
                                limen_registry::remembered_modules(),
                            ));
                            let _ = evt.send(Event::RemoteDone(Err(NoAnswer::of(&no))));
                        }
                    }
                });
            }
            Command::Run {
                tag,
                capability,
                method,
                params,
            } => {
                let result = engine
                    .run(&capability, &method, params)
                    .map_err(|e| format!("{e:#}"));
                let _ = evt_tx.send(Event::RunDone { tag, result });
            }
            cmd @ (Command::AddModule { .. } | Command::AddAgreed { .. }) => {
                // A module may need another organization's: the user is
                // then asked about each in turn, and each yes of the one
                // install is kept until it is asked for anew.
                let (name, agreed) = match cmd {
                    Command::AddAgreed { name, agreed } => {
                        let said = said_yes.entry(name.clone()).or_default();
                        said.push(agreed);
                        (name, said.clone())
                    }
                    Command::AddModule { name } => {
                        said_yes.remove(&name);
                        (name, Vec::new())
                    }
                    _ => unreachable!("matched above"),
                };
                // Download on its own thread so the worker keeps serving other
                // commands (e.g. running another module's UI). The reload — which
                // needs the live engine — is marshaled back via `FinishAdd`.
                let cmd_tx = cmd_tx.clone();
                let evt = evt_tx.clone();
                // In the workspace, when there is one: an organization's
                // module is what its members are shown.
                let registry = here.registry();
                thread::spawn(move || {
                    // What the user said yes to, when they were asked.
                    let registry = agreed
                        .into_iter()
                        .fold(registry, |registry, yes| registry.agreeing(yes));
                    // By its name on the website, and nothing else: a
                    // directory that happens to be called the same is not
                    // what the card stood for.
                    let installed = registry.add_named(&name);
                    let (status, ok) = match installed {
                        Ok(report) => (
                            format!("installed {} module(s)", report.installed.len()),
                            true,
                        ),
                        Err(e) => (
                            held_or_failed(e, HeldInstall::Add { name }, "install failed", &evt),
                            false,
                        ),
                    };
                    let _ = cmd_tx.send(Command::FinishAdd { status, ok });
                });
            }
            Command::UpdateModule { name } => {
                // Same off-thread pattern as install: re-fetch from the locked
                // source, then reload on the worker via FinishAdd.
                let cmd_tx = cmd_tx.clone();
                let evt = evt_tx.clone();
                let registry = here.registry();
                thread::spawn(move || {
                    let (status, ok) = match registry
                        .update(Some(&name))
                        .and_then(limen_registry::InstallReport::or_refusal)
                    {
                        // Fetched again in place of files that were not
                        // the ones installed: said as that.
                        Ok(report) => match report
                            .notes
                            .iter()
                            .find(|note| note.contains("was fetched again and put in place"))
                        {
                            Some(note) => (note.clone(), true),
                            None => (
                                format!("updated {} module(s)", report.installed.len()),
                                true,
                            ),
                        },
                        Err(e) => (held_or_failed(e, HeldInstall::Update(name), "module update failed", &evt), false),
                    };
                    let _ = cmd_tx.send(Command::FinishAdd { status, ok });
                });
            }
            Command::AddOptional { owner_dir, deps } => {
                let cmd_tx = cmd_tx.clone();
                let evt = evt_tx.clone();
                thread::spawn(move || {
                    let (changed, result) = install_optional(&owner_dir, &deps);
                    let error = match result {
                        Ok(()) => None,
                        Err(e) => {
                            // Refused as not the team's: the user is shown
                            // which. What did get installed before it is
                            // started all the same.
                            if let Some(held) = e.downcast_ref::<limen_registry::UnsignedModules>()
                            {
                                let _ = evt.send(Event::ModulesUnsigned {
                                    modules: held.modules.clone(),
                                });
                            }
                            Some(format!("{e:#}"))
                        }
                    };
                    let _ = cmd_tx.send(Command::FinishOptional { changed, error });
                });
            }
            Command::FinishOptional { changed, error } => {
                // Which of them were running: those are restarted, the rest
                // are simply started.
                let running: std::collections::HashSet<String> = {
                    let failed = engine.failed_modules();
                    let loaded: std::collections::HashSet<String> =
                        engine.capabilities().into_iter().collect();
                    engine
                        .modules()
                        .iter()
                        .filter(|m| !failed.contains_key(&m.name))
                        .filter(|m| m.capabilities.iter().any(|c| loaded.contains(c)))
                        .map(|m| m.name.clone())
                        .collect()
                };
                let restarted: Vec<String> =
                    changed.iter().filter(|n| running.contains(*n)).cloned().collect();
                let mut error = error;
                if !changed.is_empty()
                    && let Err(e) = engine.refresh(&dirs, &changed)
                {
                    error.get_or_insert(format!("{e:#}"));
                }
                let snap = snapshot(&engine, &here);
                spawn_update_check(update_check_refs(&snap), false, &here, evt_tx.clone());
                let _ = evt_tx.send(Event::Modules(snap));
                // A module that could not start for want of an interpreter is
                // not there yet. Get the interpreter, start it, and only then
                // say the install is over — the function it was installed for
                // is run on that word.
                if error.is_none()
                    && !engine.missing_runtimes().is_empty()
                    && bundle_runtimes(&engine, &evt_tx, &cmd_tx, true)
                {
                    optional_restarted = restarted;
                    continue;
                }
                let _ = evt_tx.send(Event::OptionalDone { restarted, error });
            }
            Command::FinishAdd { status, ok } => {
                let _ = evt_tx.send(Event::Status(status));
                if !ok {
                    // No reload on failure — re-send the snapshot so the UI clears
                    // its "installing" spinner.
                    let _ = evt_tx.send(Event::Modules(snapshot(&engine, &here)));
                    continue;
                }
                // Start the newly-installed module(s).
                if !reload(&mut engine, &dirs, &here, &evt_tx) {
                    return;
                }
                // Ensure a portable interpreter is bundled for any scripted module
                // (even if the system has one) so the install stays self-contained.
                // (Not by a bare worker: a test's install fetches no interpreter.)
                if bundle_at_start {
                    bundle_runtimes(&engine, &evt_tx, &cmd_tx, false);
                }
            }
            Command::FinishRuntimes { status, soft } => {
                if !status.is_empty() {
                    let _ = evt_tx.send(Event::Status(status));
                }
                if soft {
                    let error = engine.refresh(&dirs, &[]).err().map(|e| format!("{e:#}"));
                    let _ = evt_tx.send(Event::Modules(snapshot(&engine, &here)));
                    let _ = evt_tx.send(Event::OptionalDone {
                        restarted: std::mem::take(&mut optional_restarted),
                        error,
                    });
                    continue;
                }
                if !reload(&mut engine, &dirs, &here, &evt_tx) {
                    return;
                }
            }
            Command::RemoveModule(name) => {
                let msg = match Registry::new(paths::home()).remove(&name) {
                    Ok(true) => format!("removed {name}"),
                    Ok(false) => {
                        format!("{name} is a manual module (not in the registry) — deleted files")
                    }
                    Err(e) => format!("remove failed: {e:#}"),
                };
                let _ = evt_tx.send(Event::Status(msg));
                if !reload(&mut engine, &dirs, &here, &evt_tx) {
                    return;
                }
            }
            Command::ApplyUpdate { info } => {
                let _ = evt_tx.send(Event::Status("downloading update…".into()));
                // On success this restarts the process and never returns.
                match apply_update(&info) {
                    Ok(()) => {}
                    Err(limen_core::UpdateError::Unsigned { unknown_key }) => {
                        let _ = evt_tx.send(Event::UpdateUnsigned { unknown_key });
                    }
                    Err(e) => {
                        let _ = evt_tx.send(Event::Status(format!("update failed: {e}")));
                    }
                }
            }
            Command::CheckModules => {
                let snap = snapshot(&engine, &here);
                spawn_update_check(update_check_refs(&snap), true, &here, evt_tx.clone());
                // And, in the same round, whether a version installed
                // here was revoked.
                spawn_revocation_check(&here, evt_tx.clone(), cmd_tx.clone());
                // And whose the workspaces are now: one the user was
                // removed from is heard of here, whichever is current.
                if here.session.is_some() {
                    list_workspaces(here.session.clone(), &here, evt_tx.clone());
                }
            }
            Command::Revoked => {
                // A module that runs a revoked version is stopped now:
                // between two calls is the safe point the worker has.
                if runs_a_stopped_one(&engine, &here) && !reload(&mut engine, &dirs, &here, &evt_tx)
                {
                    return;
                }
                tell_revoked(&here, evt_tx.clone());
            }
            Command::AnswerRevoked {
                module,
                version,
                answer,
            } => {
                // Off the worker's thread, as an install is: rolling back
                // may download. What runs is started again by `FinishAdd`.
                let cmd_tx = cmd_tx.clone();
                let registry = here.registry();
                thread::spawn(move || {
                    let (status, ok) = match registry.answer_revoked(&module, &version, answer) {
                        Ok(answered) => {
                            (answered_status(&module, &version, answer, &answered), true)
                        }
                        Err(e) => (format!("{module} {version}: {e:#}"), false),
                    };
                    let _ = cmd_tx.send(Command::FinishAdd { status, ok });
                    let _ = cmd_tx.send(Command::Revoked);
                });
            }
            Command::CheckUpdate => {
                let evt_tx = evt_tx.clone();
                thread::spawn(move || {
                    if let Some(info) = check_update(env!("CARGO_PKG_VERSION")) {
                        let _ = evt_tx.send(Event::UpdateAvailable(info));
                    }
                });
            }
            Command::Quit => {
                engine.shutdown();
                break;
            }
        }
    }
}
