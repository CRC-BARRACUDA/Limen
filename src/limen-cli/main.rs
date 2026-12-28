//! Limen CLI.
//!
//! Discovers modules (from `~/.limen/settings.json`, `--modules-dir`, or a local
//! `./modules` for development), then lists / describes / runs their
//! capabilities. Frontends stay thin: all the work lives in [`limen_core`].
//!
//!   limen modules
//!   limen describe demo.native
//!   limen run demo.native shout --params '{"name":"world"}'
//!   limen demo


use std::path::PathBuf;

use anyhow::{anyhow, bail, Context, Result};
use clap::{Parser, Subcommand};
use limen_core::{paths, Config, Engine};
use limen_registry::{digest_dir, Registry, TrustStore, VerifyStatus};
use serde_json::{json, Value};

// Everything this program says goes through `limen_proto::printable`: a
// module's name, a permission it asks for, an error the website sent are
// somebody else's words, and an escape sequence in them is shown, never
// sent to the terminal — in the list of what is asked to be approved first
// of all. These two stand in for the standard macros in all that follows,
// so that a line added later cannot go round it.
macro_rules! println {
    () => {
        ::std::println!()
    };
    ($($arg:tt)*) => {
        ::std::println!("{}", limen_proto::printable(&::std::format!($($arg)*)))
    };
}
macro_rules! eprintln {
    ($($arg:tt)*) => {
        ::std::eprintln!("{}", limen_proto::printable(&::std::format!($($arg)*)))
    };
}

#[derive(Parser)]
#[command(name = "limen", version, about = "Limen — modular ops console")]
struct Cli {
    /// Directory to search for modules (repeatable). If given, replaces the
    /// configured search paths.
    #[arg(long = "modules-dir", global = true, value_name = "DIR")]
    modules_dir: Vec<PathBuf>,

    /// Run even if untrusted modules request sensitive permissions.
    #[arg(long, global = true)]
    allow_untrusted: bool,

    /// Work in this workspace of yours for this run, by its short name, in
    /// place of the current one. The setting is not changed.
    #[arg(long, global = true, value_name = "WORKSPACE")]
    workspace: Option<String>,

    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum WorkspaceCommand {
    /// Make a workspace of yours the current one, for limen-cli and Limen's
    /// window both: its modules are offered, its private ones among them.
    Use {
        /// Its short name, as `limen-cli workspace` lists it.
        #[arg(conflicts_with = "none")]
        slug: Option<String>,
        /// No workspace: the team's modules only.
        #[arg(long)]
        none: bool,
    },
}

#[derive(Subcommand)]
enum OrganizationsCommand {
    /// Take back the agreement with an organization: it and the keys you
    /// confirmed for it are forgotten. Its installed modules stay, and get
    /// no update until you agree again.
    Forget {
        /// Its short name, `org1` — or its id, as `organizations` shows it.
        organization: String,
    },
}

#[derive(Subcommand)]
enum Command {
    /// Run a command elevated, and end it when Limen goes away.
    ///
    /// Not for hand use: Limen elevates *this* rather than the command itself,
    /// because a root process cannot be signalled by the unprivileged parent
    /// that started it — so the privileges go to something that stays and can
    /// end it, on request or when Limen exits.
    #[command(hide = true)]
    Supervise {
        /// Socket back to Limen. Its closing is what says Limen is gone.
        #[arg(long)]
        connect: String,
        /// Working directory for the command.
        #[arg(long)]
        cwd: Option<String>,
        /// The command, after `--`. Fixed here, never sent over the socket.
        #[arg(last = true, required = true)]
        argv: Vec<String>,
    },
    /// List installed modules and their capabilities.
    Modules,
    /// Show a capability provider's self-description.
    Describe {
        /// e.g. `demo.native`
        capability: String,
    },
    /// Invoke a capability method.
    Run {
        capability: String,
        method: String,
        /// JSON object of parameters.
        #[arg(long, default_value = "{}", value_name = "JSON")]
        params: String,
        /// Target host/id (repeatable); passed to the module as `params.targets`.
        #[arg(long = "target", value_name = "ID")]
        targets: Vec<String>,
    },
    /// Install a module (and its dependencies): one of the website's
    /// catalogue by its name, or a local path — copied into `modules/local/`.
    Add {
        /// e.g. `sysinfo`, `sysinfo@0.2.0`, `./path/to/module`, `file:/abs`.
        reference: String,
        /// Gone: a module that the Barracuda team did not sign is not installed
        /// from the website. Kept so that a script that passes it is told.
        #[arg(long, hide = true)]
        allow_unsigned: bool,
        /// For an organization's module, where there is no terminal to be
        /// asked in: the fingerprint of the organization's signing key, as
        /// its administrator gave it to you. The module is installed only
        /// if it is signed with that key. May be given more than once.
        #[arg(long = "trust-key", value_name = "FINGERPRINT")]
        trust_key: Vec<String>,
    },
    /// List installed modules from the lockfile.
    List,
    /// Show where modules and updates come from: the Limen website's
    /// address, and whether it answers now.
    Source,
    /// List the workspaces you belong to that use Limen, as the website
    /// has them, and which is the current one. `workspace use <WORKSPACE>`
    /// changes it. It is asked with the sign-in made in Limen's window,
    /// taken from the system keychain: limen-cli has no sign-in of its own.
    /// On a machine with no window and no keychain, set LIMEN_TOKEN to a
    /// personal API key of the platform (apt_...): it is asked with that
    /// instead, and the keychain is not opened.
    Workspace {
        #[command(subcommand)]
        what: Option<WorkspaceCommand>,
    },
    /// List the organizations whose modules you agreed to receive, with
    /// the signing keys you confirmed. `organizations forget <name>` takes
    /// an agreement back.
    Organizations {
        #[command(subcommand)]
        what: Option<OrganizationsCommand>,
    },
    /// Bring installed modules to their newest release (all, or one by
    /// name). What is not newer, and your own copies, stay as they are.
    Update {
        /// `sysinfo` or `barracuda/sysinfo`; a name alone is the team's.
        name: Option<String>,
        /// What to do with an installed version that was revoked. It is
        /// turned off as soon as Limen learns of it; this is the answer.
        /// `keep`: it runs, marked as revoked. `remove`: the module goes
        /// from the workspaces that run that version. `rollback`: back to
        /// the newest earlier version that is not revoked. `wait`: it
        /// stays installed and turned off until a newer version.
        #[arg(long, value_name = "CHOICE", value_parser = ["keep", "remove", "rollback", "wait"])]
        revoked: Option<String>,
        /// Gone: see `add`.
        #[arg(long, hide = true)]
        allow_unsigned: bool,
    },
    /// Uninstall a module, by its full name: `barracuda/sysinfo`,
    /// `local/sysinfo`, `org1/sysinfo`. A name alone is the team's module
    /// (or your own copy, when that is the only one of the name), and never
    /// an organization's.
    Remove { name: String },
    /// Where several installed modules provide one capability — the team's
    /// module and an organization's fork of it — only one of them runs.
    /// With no name: which those are, and which runs. With a module's name:
    /// that one runs from now on. The choice is kept in the settings, and
    /// is changed by naming the other.
    Prefer {
        /// e.g. `org1/sysinfo`; a name alone is the team's module.
        name: Option<String>,
    },
    /// Show each module's declared permissions and trust status.
    Permissions,
    /// Approve a module to run (pins to its current content digest). By its
    /// full name, `org1/sysinfo`; a name alone is the team's module.
    Trust { name: String },
    /// Revoke a module's approval. Named as for `trust`.
    Untrust { name: String },
    /// Verify installed modules against the lockfile digests (tamper check).
    Verify,
    /// Print the line the team signs for the module in DIR: its name, version
    /// and the digest of its files. For releasing a module (see
    /// scripts/sign-module.sh): DIR has to hold the files exactly as the
    /// repository has them — an export of the commit, not a working copy.
    ModuleStatement {
        dir: PathBuf,
        /// The publisher's short name on the website, for a module that is
        /// not the team's: the line then names the module in full,
        /// `<owner>/<name>`. Without it the line is the team's.
        #[arg(long)]
        owner: Option<String>,
    },
    /// Print the line the team signs for FILE as a build of Limen VERSION:
    /// the version, the file's name and its SHA-256. For releasing Limen
    /// (see scripts/package-linux.sh): the signature of this line is
    /// published beside the build as `<file>.release.sig`, and an update is
    /// installed only with it.
    ReleaseStatement { version: String, file: PathBuf },
    /// Check FILE against a detached signature with the team's keys built into
    /// this Limen, and say whose it is. Fails unless it is the team's.
    VerifySignature { file: PathBuf, signature: PathBuf },
    /// Run the cross-language, cross-transport demo. It needs the demo
    /// modules, which are in the source tree and not in an installed Limen.
    Demo,
}

/// The registry of Limen's home, going by the workspace of this run: the
/// one named with `--workspace`, else the current one, else none. Of each
/// module it is that workspace's version that is listed, checked and
/// updated. In a workspace an organization's module is installed and
/// updated from what its members are shown; the team's are asked for as
/// anybody asks.
///
/// Nobody is asked here: the sign-in is used when an organization's
/// module is asked for.
fn registry() -> Registry {
    limen_core::workspace::registry(paths::home())
}

/// What a line of `list` says of a module whose version here was
/// revoked: that it was, why, and whether it runs.
fn revoked_mark(reg: &Registry, entry: &limen_registry::LockEntry) -> String {
    match reg.revoked(entry) {
        Some(revoked) if revoked.undone => format!(
            "  [turned off: {}. Turn it on with: limen-cli update {} --revoked keep]",
            revoked.why(),
            entry.id()
        ),
        Some(revoked) if revoked.stops() => {
            format!("  [revoked: {}; installed, not loaded]", revoked.why())
        }
        Some(revoked) => format!("  [revoked, and kept: {}]", revoked.why()),
        None => String::new(),
    }
}

/// What a line of `list` says of a workspace's module that runs and is
/// not updated: the user's access to it ended, and how.
fn not_updated_mark(reg: &Registry, entry: &limen_registry::LockEntry) -> String {
    match reg.not_updated(entry) {
        Some(why) => format!("  [{}]", why.why()),
        None => String::new(),
    }
}

/// A place a version runs in, as a line says it.
fn place_said(place: &limen_registry::Place) -> String {
    let current = limen_core::workspace::here();
    match place {
        Some(id) => match current.filter(|w| w.id == *id) {
            Some(here) => format!("{} ({})", here.name, here.slug),
            None => format!("the workspace {id}"),
        },
        None => "no workspace, and every workspace with no version of its own".to_string(),
    }
}

/// What an answer about a revoked version did, a line for each thing.
fn answered_said(answer: limen_registry::Answer, answered: &limen_registry::Answered) {
    use limen_registry::Answer;
    match answer {
        Answer::Keep if !answered.revoked => println!("  turned on again"),
        Answer::Keep => println!("  kept: it runs, though it was revoked"),
        Answer::Wait => println!("  it stays installed, and is not loaded"),
        Answer::Remove if answered.removed => println!("  removed"),
        Answer::Remove => {
            println!("  removed where that version ran; another workspace runs another version")
        }
        Answer::RollBack => {
            for (place, to) in &answered.rolled_back {
                println!("  rolled back to {to} in: {}", place_said(place));
            }
            for place in &answered.left {
                println!(
                    "  nothing to roll back to in: {}; it stays turned off there",
                    place_said(place)
                );
            }
            // What the disk had, and the website has a newer earlier
            // one: named, not fetched.
            if let (Some(newer), Some((_, to))) =
                (&answered.newer_with_update, answered.rolled_back.first())
            {
                println!("  rolled back to {to}; {newer} is available with update");
            }
        }
    }
}

/// Before an update: ask the website what was revoked, say what is — the
/// module is turned off already — and, with `choice` (`update --revoked`),
/// do with each what the user said. `name`: of that module only. Nothing
/// here stops the update: a website that does not answer says nothing.
///
/// A later answer replaces an earlier one: after "keep" or "wait" all four
/// are open still, and what changed is said. Returned: how many versions
/// the answer was given for and could not be applied to — each said, and
/// the command fails for them at its end. Never silence.
fn revoked_report(reg: &Registry, name: Option<&str>, choice: Option<&str>) -> usize {
    let mut not_applied = 0;
    let mut matched = false;
    use limen_registry::{Answer, Choice, Wait};
    match reg.check_revocations(Wait::Yes) {
        Ok(checked) => {
            if !checked.not_read.is_empty() {
                println!(
                    "revoked versions: {} of {} list(s) could not be read; nothing is concluded \
                     from them",
                    checked.not_read.len(),
                    checked.asked.len()
                );
            }
            for undone in checked.undone.iter().filter(|undone| !undone.undone) {
                println!("{} {} is no longer revoked", undone.module, undone.version);
            }
        }
        Err(e) => println!("revoked versions were not checked: {e:#}"),
    }
    let shown = match reg.revoked_shown(true) {
        Ok(shown) => shown,
        Err(e) => {
            println!("what was revoked is not known: {e:#}");
            return usize::from(choice.is_some());
        }
    };
    let said = |choice: Choice| match choice {
        Choice::Keep => "keep",
        Choice::Wait => "wait",
        Choice::RollBack => "rollback",
    };
    // A name alone is the team's module; `barracuda/sysinfo` is too.
    let named = name.map(|name| name.strip_prefix("barracuda/").unwrap_or(name));
    let answer = choice.map(|choice| match choice {
        "keep" => Answer::Keep,
        "remove" => Answer::Remove,
        "rollback" => Answer::RollBack,
        _ => Answer::Wait,
    });
    for one in shown {
        let revoked = &one.revoked;
        if named.is_some_and(|name| name != revoked.module) || one.runs_in.is_empty() {
            continue;
        }
        matched = true;
        let places: Vec<String> = one.runs_in.iter().map(place_said).collect();
        println!("{} {}: {}", revoked.module, revoked.version, revoked.why());
        println!("  it runs in: {}", places.join("; "));
        // What there is to say to it now: any of the four, answered
        // before or not — a later answer replaces an earlier one; the
        // rest of a roll back, here; turning it on again.
        const ALL: &str = "keep|remove|rollback|wait";
        let answered_before = matches!(revoked.choice, Some(Choice::Keep | Choice::Wait));
        let open = match (revoked.undone, revoked.choice) {
            (true, _) => one.here.then_some("keep"),
            (false, None) => Some(ALL),
            (false, Some(Choice::RollBack)) => {
                (one.here && one.roll_back.is_some()).then_some("rollback")
            }
            (false, Some(Choice::Keep)) => {
                println!("  kept: it runs");
                Some(ALL)
            }
            (false, Some(Choice::Wait)) => {
                println!("  installed, not loaded, until a newer version is installed");
                Some(ALL)
            }
        };
        let applies = match (choice, answer, open) {
            (Some(choice), Some(answer), Some(open)) if open.split('|').any(|o| o == choice) => {
                Some(answer)
            }
            _ => None,
        };
        let Some(answer) = applies else {
            match open {
                Some(open) if answered_before && !revoked.undone => {
                    println!("  to change that: limen-cli update --revoked {open}")
                }
                Some(open) => println!(
                    "  it is turned off. Say what to do with it: limen-cli update --revoked {open}"
                ),
                None => {}
            }
            match &one.roll_back {
                Some(to) if revoked.choice != Some(Choice::RollBack) && !revoked.undone => {
                    println!("  rollback would bring {}", to.version)
                }
                None if revoked.choice.is_none() => {
                    println!("  there is no earlier version to roll back to")
                }
                _ => {}
            }
            // An answer was given, and is not one of those: said, and
            // the command fails.
            if let Some(choice) = choice {
                not_applied += 1;
                eprintln!(
                    "  --revoked {choice} was not applied to {} {}: {}",
                    revoked.module,
                    revoked.version,
                    match open {
                        Some(open) => format!("what can be said of it now is {open}"),
                        None => "there is nothing to say of it here now".to_string(),
                    }
                );
            }
            continue;
        };
        // The answer it has already.
        if revoked.choice.map(said) == choice && answered_before {
            println!("  that is the answer it has: nothing changed");
            continue;
        }
        match reg.answer_revoked(&revoked.module, &revoked.version, answer) {
            Ok(answered) => {
                if let Some(was) = answered.was.filter(|_| answered_before) {
                    println!("  was: {}, now: {}", said(was), choice.unwrap_or_default());
                }
                answered_said(answer, &answered);
            }
            Err(e) => {
                not_applied += 1;
                eprintln!("  not done: {e:#}");
            }
        }
    }
    // An answer for a module by its name, and nothing of it is revoked.
    if let (Some(choice), Some(name), false) = (choice, named, matched) {
        not_applied += 1;
        eprintln!("--revoked {choice} was not applied: no installed version of {name} is revoked");
    }
    not_applied
}

/// Where the versions of `entry` run, for one that has none here: how
/// many workspaces have one of their own, and whether one is the same
/// everywhere else.
fn elsewhere(entry: &limen_registry::LockEntry) -> String {
    match (entry.active_in.len(), entry.active.is_some()) {
        (0, _) => "no workspace".to_string(),
        (1, false) => "another workspace".to_string(),
        (n, _) => format!("{n} other workspaces"),
    }
}

/// What a line says of the version of `entry` that runs here: the
/// version, and the digest of its files, short.
fn runs_here(reg: &Registry, entry: &limen_registry::LockEntry) -> (String, String) {
    match reg.runs(entry) {
        Some(runs) => (runs.version, short_digest(&runs.digest)),
        None => (String::new(), short_digest("")),
    }
}

/// Tell the registry where the website is: the one place modules come
/// from. Settings that cannot be read are the defaults.
fn set_the_website() {
    // And where what it answered is kept: what a module is marked as goes
    // by the catalogue as it was last had, here as in the window.
    limen_registry::set_registry_cache_dir(paths::home());
    limen_registry::set_website(Config::load().unwrap_or_default().website_api());
}

fn main() -> std::process::ExitCode {
    match run() {
        Ok(()) => std::process::ExitCode::SUCCESS,
        // As a returned error is printed, and through the same door.
        Err(e) => {
            eprintln!("Error: {e:?}");
            std::process::ExitCode::FAILURE
        }
    }
}

fn run() -> Result<()> {
    // First of all, with no thread started yet: an API key given in the
    // environment is taken out of it. This run asks with it; nothing this
    // run starts — a module, curl, gpg — is handed it.
    // SAFETY: nothing else runs yet.
    let key = unsafe { limen_core::account::take_api_key() };
    let cli = Cli::parse();
    if let Err(why) = key {
        bail!("{why}");
    }
    // Before anything looks at the modules: what an older Limen installed
    // is moved to where this one keeps it. Not from `supervise`, which runs
    // one command for another Limen, as an administrator: it touches
    // nothing of Limen's own.
    if !matches!(cli.command, Command::Supervise { .. }) {
        match limen_registry::prepare(&paths::home()) {
            Ok(outcome) => outcome
                .lines()
                .iter()
                .for_each(|line| eprintln!("limen: {line}")),
            // Said, and no more: a command that needs the lockfile says it
            // again, and one that does not is not stopped by it.
            Err(e) => eprintln!("limen: {e:#}"),
        }
    }
    let dirs = resolve_search_dirs(&cli)?;
    // The workspace this run works in, when it is named: every command
    // goes by its versions. The setting's own is taken as it is; another
    // is looked up among the user's.
    if let Some(slug) = &cli.workspace
        && !matches!(
            cli.command,
            Command::Workspace { .. } | Command::Supervise { .. }
        )
    {
        set_the_website();
        let config = Config::load().unwrap_or_default();
        let named = limen_core::workspace::named(&config, slug)?;
        limen_core::workspace::for_this_run(named);
    }

    match &cli.command {
        Command::Supervise { connect, cwd, argv } => {
            let code = limen_core::supervise(connect, cwd.as_deref(), argv)?;
            std::process::exit(code);
        }
        Command::Modules => {
            let engine = load(&dirs)?;
            print_modules(&engine);
            print_not_loaded(&engine);
        }
        Command::Describe { capability } => {
            let mut engine = load(&dirs)?;
            // Describing starts every module, as running does: none that
            // was not approved.
            consent_gate(&engine, cli.allow_untrusted)?;
            engine.start()?;
            let out = engine
                .describe(capability)
                .map_err(|e| with_not_loaded(e, &engine))?;
            println!("{}", serde_json::to_string_pretty(&out)?);
            engine.shutdown();
        }
        Command::Run {
            capability,
            method,
            params,
            targets,
        } => {
            let mut params: Value =
                serde_json::from_str(params).context("--params must be a valid JSON object")?;
            // An object, as the help says: a `--target` goes into it, and
            // is not dropped because there was nowhere to put it.
            let Value::Object(map) = &mut params else {
                bail!(
                    "--params must be a JSON object, e.g. '{{\"name\": \"world\"}}'; nothing was run"
                );
            };
            if !targets.is_empty() {
                map.insert("targets".into(), json!(targets));
            }
            let mut engine = load(&dirs)?;
            consent_gate(&engine, cli.allow_untrusted)?;
            engine.start()?;
            let out = engine
                .run(capability, method, params)
                .map_err(|e| with_not_loaded(e, &engine))?;
            println!("{}", serde_json::to_string_pretty(&out)?);
            engine.shutdown();
        }
        Command::Add {
            reference,
            allow_unsigned,
            trust_key,
        } => {
            no_allow_unsigned(*allow_unsigned)?;
            set_the_website();
            let reg = registry();
            // An organization's module, and the user has not said yes to
            // that organization or to that key: asked here, and installed
            // again with the answer. A module may need another
            // organization's: each is asked about, once.
            let mut agreed: Vec<limen_registry::Agreement> = Vec::new();
            let mut tried = reg.add(reference);
            let report = loop {
                let e = match tried {
                    Ok(done) => break Ok(done),
                    Err(e) => e,
                };
                let question = e
                    .downcast_ref::<limen_registry::OrganizationQuestion>()
                    .filter(|q| agreed.iter().all(|yes| yes.workspace_id != q.workspace_id));
                let Some(question) = question else {
                    break Err(e);
                };
                agreed.push(agree_to(question, reference, trust_key)?);
                let again = agreed
                    .iter()
                    .cloned()
                    .fold(registry(), |registry, yes| registry.agreeing(yes));
                tried = again.add(reference);
            }
            .map_err(explain_unsigned)
            .context("installing module")?;
            println!(
                "installed {} module(s) into {}",
                report.installed.len(),
                reg.modules_dir().display()
            );
            for e in &report.installed {
                let (version, digest) = runs_here(&reg, e);
                println!("  {} v{version} [{}] {digest}", e.full_name(), e.source);
            }
            for note in &report.notes {
                println!("  {note}");
            }
            say_who_provides(&dirs);
        }
        Command::Source => {
            use limen_registry::{Wait, WebError};
            let config = Config::load().unwrap_or_default();
            set_the_website();
            let set_by = if std::env::var("LIMEN_WEBSITE_URL").is_ok_and(|v| !v.trim().is_empty()) {
                "LIMEN_WEBSITE_URL"
            } else if config
                .website_url
                .as_deref()
                .is_some_and(|v| !v.trim().is_empty())
            {
                "the settings"
            } else {
                "this build"
            };
            println!(
                "website  {}  (from {set_by})",
                config.website_api().unwrap_or_default()
            );
            // Asked now, without waiting: what is said is what is so.
            match limen_registry::list_modules(Wait::No) {
                Ok(modules) => println!(
                    "answers  yes: it lists {} module(s) for this machine",
                    modules.len()
                ),
                Err(WebError::Busy) => {
                    println!("answers  yes: it says \"too many requests\" — try again later")
                }
                Err(no) => {
                    println!("answers  no: {no}");
                    println!(
                        "         installed modules run as they are; installing and updating wait for it"
                    );
                }
            }
        }
        Command::List => {
            let reg = registry();
            let locked = reg.list()?;
            // The user's own, put into `local/` by hand: on no record, and
            // they run.
            let by_hand = reg.by_hand()?;
            if locked.is_empty() && by_hand.is_empty() {
                println!("no modules installed");
            } else {
                // What runs, to mark what does not: read, not started.
                let engine = Engine::load(&dirs).ok();
                // MARK: whose it is — "official" is the team's signature on
                // the team's module, with its files unchanged since.
                set_the_website();
                // By its full name: owner and name.
                println!(
                    "{:<26} {:<9} {:<7} {:<11} FROM",
                    "MODULE", "VERSION", "SOURCE", "MARK"
                );
                for e in &locked {
                    println!(
                        "{:<26} {:<9} {:<7} {:<11} {}",
                        e.full_name(),
                        match reg.runs(e) {
                            Some(runs) => runs.version,
                            None => "-".to_string(),
                        },
                        e.source,
                        // No version of it for this workspace is not
                        // "missing"; gone from the disk is not "modified".
                        if reg.runs(e).is_none() {
                            "-"
                        } else if reg.missing(e) {
                            "missing"
                        } else {
                            reg.standing(e).word()
                        },
                        // Installed, and another copy is what runs.
                        match reg
                            .dir_of(e)
                            .and_then(|dir| { engine.as_ref()?.runs_in_place_of(&e.id(), &dir) })
                        {
                            Some(by) =>
                                format!("{}  [not run: {by} runs in place of it]", e.origin()),
                            // Another workspace's: installed, and not loaded
                            // in this one.
                            None if reg.runs(e).is_none() => format!(
                                "{}  [not in this workspace: installed for {}; here it is \
                                 added with: limen-cli add {}]",
                                e.origin(),
                                elsewhere(e),
                                e.id()
                            ),
                            // An organization's, and the user took the
                            // agreement back: it stays, and is not updated.
                            None if reg.taken_back(e) => format!(
                                "{}  [the agreement was taken back: not updated]",
                                e.origin()
                            ),
                            None => e.origin(),
                        } + &revoked_mark(&reg, e)
                            + &not_updated_mark(&reg, e)
                    );
                }
                for (dir, name, version) in &by_hand {
                    println!(
                        "{:<26} {:<9} {:<7} {:<11} put into modules/local/{dir} by hand{}",
                        format!("local/{dir}"),
                        version,
                        "path",
                        "local",
                        if name == dir {
                            String::new()
                        } else {
                            format!(" (its name is {name})")
                        }
                    );
                }
                // Of a module that has a version here. One that has none —
                // installed for another workspace — is whole, and is said
                // as that in its row.
                let here = reg.workspace();
                for e in locked
                    .iter()
                    .filter(|e| e.active_version(here).is_some() && reg.missing(e))
                {
                    println!(
                        "{}: its files are gone. {}",
                        e.full_name(),
                        if e.source == "website" {
                            format!("Fetch them again: limen-cli update {}", e.id())
                        } else {
                            format!(
                                "Add it again, or remove it: limen-cli remove {}",
                                e.full_name()
                            )
                        }
                    );
                }
                // Of two with one name, which runs.
                match &engine {
                    Some(engine) => engine.in_place().iter().for_each(|note| println!("{note}")),
                    None => limen_registry::loadable(&paths::home(), reg.workspace())
                        .notes
                        .iter()
                        .for_each(|note| println!("{note}")),
                }
            }
        }
        Command::Update {
            name,
            allow_unsigned,
            revoked,
        } => {
            no_allow_unsigned(*allow_unsigned)?;
            set_the_website();
            let reg = registry();
            // First what was revoked, and the answer if one was given: a
            // version that is turned off is not what an update starts
            // from unasked.
            let not_applied = revoked_report(&reg, name.as_deref(), revoked.as_deref());
            let report = reg.update(name.as_deref())?;
            println!("updated {} module(s)", report.installed.len());
            for e in &report.installed {
                let (version, digest) = runs_here(&reg, e);
                println!("  {} v{version} {digest}", e.full_name());
            }
            for note in &report.notes {
                println!("  {note}");
            }
            say_who_provides(&dirs);
            // What could not be updated, after what was: each with why,
            // and the command fails so that a script sees it.
            if !report.refused.is_empty() {
                let count = report.refused.len();
                eprintln!("not updated: {count} module(s); each is left as it was");
                for (name, why) in report.refused {
                    let why = format!("{:#}", explain_unsigned(why));
                    eprintln!("  {name}: {}", why.replace('\n', "\n    "));
                }
                if not_applied > 0 {
                    bail!(
                        "{count} module(s) could not be updated, and the answer about a \
                         revoked version was not applied to {not_applied}"
                    );
                }
                bail!("{count} module(s) could not be updated");
            }
            if not_applied > 0 {
                bail!("the answer about a revoked version was not applied to {not_applied}");
            }
        }
        Command::Remove { name } => {
            let reg = registry();
            if reg.remove(name)? {
                println!("removed {name}");
                say_who_provides(&dirs);
            } else {
                println!("{name} was not installed");
            }
        }
        Command::Organizations { what: None } => {
            let shown = registry().organizations()?;
            if shown.agreed.is_empty() {
                println!("you have agreed to receive the modules of no organization");
            }
            for org in &shown.agreed {
                let o = &org.organization;
                println!(
                    "{} — {}, agreed {} (id {})",
                    o.slug, o.name, o.agreed, org.id
                );
                for (fingerprint, key) in &o.keys {
                    println!(
                        "  key     {}  {}{}confirmed {}",
                        grouped(fingerprint),
                        key.user_id,
                        if key.user_id.is_empty() { "" } else { ", " },
                        key.confirmed
                    );
                }
                for module in &org.modules {
                    println!("  module  {module}");
                }
            }
            if !shown.taken_back.is_empty() {
                println!(
                    "installed, of organizations you do not agree to — they stay, and are not updated:"
                );
                for module in &shown.taken_back {
                    println!("  {module}");
                }
            }
        }
        Command::Organizations {
            what: Some(OrganizationsCommand::Forget { organization }),
        } => {
            let gone = registry().withdraw(organization)?;
            let o = &gone.organization;
            println!(
                "the agreement with {} ({}) is taken back: {} confirmed key(s) forgotten",
                o.name,
                o.slug,
                o.keys.len()
            );
            if !gone.modules.is_empty() {
                println!(
                    "still installed, and not updated until you agree again: {}",
                    gone.modules.join(", ")
                );
                println!("(to remove one: limen-cli remove {})", gone.modules[0]);
            }
        }
        Command::Workspace { what: None } => {
            set_the_website();
            let config = Config::load().unwrap_or_default();
            let Some(session) = limen_core::workspace::session(&config) else {
                bail!(
                    "signing in is not set up for this platform: Limen has no client id for it \
                     (platform_client_id in the settings). Nothing was asked"
                );
            };
            // Said before anything is asked: which of the two is used.
            match session.by_key() {
                true => println!(
                    "asking with the API key in LIMEN_TOKEN; the sign-in in the keychain is not \
                     used, and the keychain is not opened"
                ),
                false => println!("asking with the sign-in made in Limen's window"),
            }
            let list = limen_core::workspace::mine(session.as_ref())
                .map_err(limen_core::workspace::not_listed)?;
            // Those that modules are installed under and that are not
            // the user's any more: they stay, with what is installed.
            let ended = limen_core::workspace::unreachable(&list);
            // The one this run works in: named for it, or the setting's.
            let current = match &cli.workspace {
                Some(slug) => list
                    .iter()
                    .map(|w| (&w.slug, &w.id))
                    .chain(ended.iter().map(|w| (&w.slug, &w.id)))
                    .find(|(s, _)| *s == slug)
                    .map(|(_, id)| id.clone()),
                None => config.workspace.as_ref().map(|w| w.id.clone()),
            };
            if list.is_empty() {
                println!("you belong to no workspace that uses Limen");
            }
            if !list.is_empty() || !ended.is_empty() {
                println!("  {:<24} {:<8} NAME", "WORKSPACE", "ROLE");
            }
            for workspace in &list {
                println!(
                    "{} {:<24} {:<8} {}",
                    if current.as_deref() == Some(workspace.id.as_str()) {
                        "*"
                    } else {
                        " "
                    },
                    workspace.slug,
                    workspace.role,
                    workspace.name
                );
            }
            for workspace in &ended {
                println!(
                    "{} {:<24} {:<8} {}  [no access: its installed modules run, and are not \
                     updated]",
                    if current.as_deref() == Some(workspace.id.as_str()) {
                        "*"
                    } else {
                        " "
                    },
                    workspace.slug,
                    "-",
                    workspace.name
                );
            }
            let among = |id: &str| list.iter().find(|w| w.id == id);
            let no_access = |id: &str| ended.iter().any(|w| w.id == id);
            match (&cli.workspace, &config.workspace) {
                (Some(slug), _) if current.is_none() => {
                    bail!("--workspace {slug}: not a workspace of yours that uses Limen")
                }
                (Some(slug), _) => println!("this run works in {slug} (--workspace)"),
                (None, None) => println!(
                    "no workspace is current: the team's modules only. To choose one: \
                     limen-cli workspace use <WORKSPACE>"
                ),
                (None, Some(kept)) if no_access(&kept.id) => println!(
                    "the current workspace is {} ({}): you no longer have access to it. Its \
                     installed modules run, and are not updated; nothing new is installed \
                     there",
                    kept.name, kept.slug
                ),
                (None, Some(kept)) => match among(&kept.id) {
                    Some(now) => println!("the current workspace is {} ({})", now.name, now.slug),
                    None => println!(
                        "the current workspace, {} ({}), is not among them: you are no longer \
                         a member of it, or it no longer uses Limen. To choose another: \
                         limen-cli workspace use <WORKSPACE>",
                        kept.name, kept.slug
                    ),
                },
            }
        }
        Command::Workspace {
            what: Some(WorkspaceCommand::Use { slug, none }),
        } => {
            if cli.workspace.is_some() {
                bail!(
                    "--workspace is for one run; `workspace use` changes the setting. \
                     Give one of the two"
                );
            }
            match (slug, none) {
                // Nobody is asked: there is nothing to look up.
                (None, true) => {
                    limen_core::workspace::set_current(None)?;
                    println!("no workspace is current now: the team's modules only");
                }
                (Some(slug), false) => {
                    set_the_website();
                    let config = Config::load().unwrap_or_default();
                    let Some(session) = limen_core::workspace::session(&config) else {
                        bail!(
                            "signing in is not set up for this platform: Limen has no client \
                             id for it (platform_client_id in the settings). Nothing was asked"
                        );
                    };
                    let found = limen_core::workspace::by_slug(session.as_ref(), slug)?;
                    limen_core::workspace::set_current(Some(&found))?;
                    println!(
                        "the current workspace is now {} ({}), for Limen's window too",
                        found.name, found.slug
                    );
                }
                _ => bail!(
                    "say which: limen-cli workspace use <WORKSPACE>, or \
                     limen-cli workspace use --none for no workspace"
                ),
            }
        }
        Command::Prefer { name: None } => {
            let engine = load(&dirs)?;
            let contested = engine.contested();
            if contested.is_empty() {
                println!("no capability is provided by two modules: there is nothing to choose");
            }
            for (capability, modules) in contested {
                let (runs, aside) = (&modules[0], &modules[1..]);
                if runs.is_empty() {
                    // Several organizations' modules, and none holds it.
                    println!(
                        "{capability}: none runs: {} provide it, and none was chosen",
                        aside.join(", ")
                    );
                } else {
                    println!(
                        "{capability}: {runs} runs, in place of {}",
                        aside.join(", ")
                    );
                }
                for module in aside {
                    println!("  to run {module} in its place: limen-cli prefer {module}");
                }
            }
        }
        Command::Prefer { name: Some(name) } => {
            let engine = load(&dirs)?;
            // What it goes by: a name alone is the team's module, an
            // organization's is named in full.
            let name = limen_registry::goes_by(name);
            let spec = engine
                .modules()
                .iter()
                .find(|m| m.name == name)
                .ok_or_else(|| anyhow!("module {name} not found in the search paths"))?;
            let mine: Vec<(String, Vec<String>)> = engine
                .contested()
                .into_iter()
                .filter(|(capability, _)| spec.capabilities.contains(capability))
                .collect();
            if mine.is_empty() {
                println!(
                    "{name}: no other module provides what it does; there is nothing to choose"
                );
                return Ok(());
            }
            let mut config = Config::load()?;
            for (capability, modules) in &mine {
                config.providers.insert(capability.clone(), name.clone());
                let others: Vec<&str> = modules
                    .iter()
                    .map(String::as_str)
                    .filter(|m| *m != name && !m.is_empty())
                    .collect();
                println!(
                    "{capability}: {name} runs from now on, in place of {}",
                    others.join(", ")
                );
            }
            config.save()?;
        }
        Command::ModuleStatement { dir, owner } => {
            let manifest = limen_proto::Manifest::from_dir(dir).with_context(|| format!("reading the manifest in {}", dir.display()))?;
            let digest = digest_dir(dir)?;
            let module = &manifest.module;
            let line = match owner {
                None => limen_registry::statement(&module.name, &module.version, &digest),
                Some(owner) => {
                    limen_registry::statement_of(owner, &module.name, &module.version, &digest)
                        .map_err(|why| anyhow::anyhow!("--owner {owner}: {why}"))?
                }
            };
            // Exactly the bytes that are signed: the line, and its newline.
            print!("{line}");
        }
        Command::ReleaseStatement { version, file } => {
            let line = limen_core::release_statement_of(version, file)
                .map_err(|why| anyhow::anyhow!(why))?;
            // Exactly the bytes that are signed: the line, and its newline.
            print!("{line}");
        }
        Command::VerifySignature { file, signature } => {
            use limen_sign::Verdict;
            let content = std::fs::read(file).with_context(|| format!("reading {}", file.display()))?;
            let sig = std::fs::read(signature).with_context(|| format!("reading {}", signature.display()))?;
            match limen_sign::verify(&content, Some(&sig)) {
                Verdict::Valid(signer) => {
                    let retired = if signer.retired { " (a retired key)" } else { "" };
                    println!("valid: signed by {}{retired}, {}", signer.name, signer.fingerprint);
                }
                Verdict::UnknownSigner { key } => bail!("not the team's: signed by an unknown key, {key}"),
                Verdict::Unsigned => bail!("not signed"),
                Verdict::Bad(why) => bail!("refused: {why}"),
            }
        }
        Command::Permissions => {
            let engine = load(&dirs)?;
            let trust = TrustStore::load(&paths::home())?;
            println!("{:<14} {:<10} PERMISSIONS", "MODULE", "STATUS");
            for spec in engine.modules() {
                let status = if !spec.permissions.sensitive() {
                    "safe"
                } else {
                    let digest = digest_dir(&spec.cwd).unwrap_or_default();
                    if trust.is_trusted(&spec.name, &digest) {
                        "trusted"
                    } else {
                        "UNTRUSTED"
                    }
                };
                let perms = spec.permissions.summary();
                let perms = if perms.is_empty() {
                    "—".to_string()
                } else {
                    perms.join("; ")
                };
                println!("{:<14} {:<10} {perms}", spec.name, status);
            }
            print_not_loaded(&engine);
        }
        Command::Trust { name } => {
            let engine = load(&dirs)?;
            // By its name, or by its full name as `list` prints it. An
            // organization's module goes by its full name and by nothing
            // less: `sysinfo` is never `org1/sysinfo`.
            let owner = name.split_once('/').map(|(owner, _)| owner);
            let name = limen_registry::goes_by(name);
            let name = name.as_str();
            // Not what was installed: it is not loaded, and an approval
            // would be of files that nobody signed.
            let reg = registry();
            let altered = reg
                .list()
                .unwrap_or_default()
                .iter()
                .find(|e| e.id() == name)
                .and_then(|e| reg.not_as_installed(e));
            if let Some(why) = altered {
                bail!(
                    "{name} was not approved: {}. It is not loaded, and is not approved as it \
                     is. Fetch it again, and then approve it: limen-cli update {name}",
                    why.said()
                );
            }
            let spec = engine
                .modules()
                .iter()
                .find(|m| {
                    m.name == name
                        && owner.is_none_or(|owner| {
                            m.cwd
                                .strip_prefix(paths::modules_dir())
                                .is_ok_and(|rest| rest.starts_with(owner))
                        })
                })
                .ok_or_else(|| match engine.failed_modules().get(name) {
                    Some(why) => anyhow!(
                        "module {name} is here and cannot be loaded: {}",
                        one_line(why)
                    ),
                    None => anyhow!("module {name} not found in the search paths"),
                })?;
            let digest = digest_dir(&spec.cwd)?;
            let mut trust = TrustStore::load(&paths::home())?;
            trust.approve_version(name, &spec.version, &digest);
            trust.save(&paths::home())?;
            println!("trusted {name} [{}]", short_digest(&digest));
        }
        Command::Untrust { name } => {
            let mut trust = TrustStore::load(&paths::home())?;
            // By its name, or by its full name as `list` prints it: what
            // it goes by. `org1/sysinfo` is not the team's `sysinfo`.
            let name = limen_registry::goes_by(name);
            let name = name.as_str();
            if trust.revoke(name) {
                trust.save(&paths::home())?;
                println!("untrusted {name}");
            } else {
                println!("{name} was not trusted");
            }
        }
        Command::Verify => {
            let reg = registry();
            let items = reg.verify()?;
            if items.is_empty() {
                println!("no installed modules to verify");
            }
            // By its full name: of two modules of one name, which it is.
            for item in &items {
                match &item.status {
                    VerifyStatus::Ok => println!("ok       {}", item.full_name),
                    VerifyStatus::Missing if item.from_website => println!(
                        "MISSING  {}  (its files are gone; fetch them again: limen-cli update {})",
                        item.full_name,
                        // The team's by its name alone, as it always was.
                        limen_registry::goes_by(&item.full_name)
                    ),
                    VerifyStatus::Missing => println!(
                        "MISSING  {}  (its files are gone; add it again, or remove it: limen-cli remove {})",
                        item.full_name, item.full_name
                    ),
                    VerifyStatus::Modified { .. } if item.not_loaded => println!(
                        "MODIFIED {}  (its files are not the ones that were installed; it is not \
                         loaded. Fetch them again: limen-cli update {})",
                        item.full_name,
                        limen_registry::goes_by(&item.full_name)
                    ),
                    VerifyStatus::Modified { .. } => println!(
                        "MODIFIED {}  (its files are not the ones that were installed)",
                        item.full_name
                    ),
                    VerifyStatus::Added { what } => println!(
                        "MODIFIED {}  (its folder holds {what}, which was not installed with it; \
                         it is not loaded until that directory is deleted, or the module is \
                         fetched again: limen-cli update {})",
                        item.full_name,
                        limen_registry::goes_by(&item.full_name)
                    ),
                }
                if item.fetched_tools {
                    println!(
                        "         tools/ holds files the module fetched itself; Limen does not \
                         check them"
                    );
                }
            }
            // A check that a script runs: it fails when something is not
            // as it was installed.
            let wrong = items
                .iter()
                .filter(|item| item.status != VerifyStatus::Ok)
                .count();
            if wrong > 0 {
                bail!(
                    "{wrong} of {} installed module(s) are not as they were installed",
                    items.len()
                );
            }
        }
        Command::Demo => {
            let engine = load(&dirs)?;
            consent_gate(&engine, cli.allow_untrusted)?;
            drop(engine);
            run_demo(&dirs)?;
        }
    }
    Ok(())
}

/// Refuse to run when an untrusted module requests sensitive permissions, unless
/// `--allow-untrusted` was passed. Trust is pinned to the module's content
/// digest via [`TrustStore`].
fn consent_gate(engine: &Engine, allow_untrusted: bool) -> Result<()> {
    let trust = TrustStore::load(&paths::home())?;
    let mut blocked: Vec<(String, Vec<String>)> = Vec::new();
    for spec in engine.modules() {
        if !spec.permissions.sensitive() {
            continue;
        }
        let digest = digest_dir(&spec.cwd).unwrap_or_default();
        if !trust.is_trusted(&spec.name, &digest) {
            blocked.push((spec.name.clone(), spec.permissions.summary()));
        }
    }

    if blocked.is_empty() {
        return Ok(());
    }
    if allow_untrusted {
        eprintln!(
            "[warning] running {} untrusted module(s) with sensitive permissions (--allow-untrusted)",
            blocked.len()
        );
        return Ok(());
    }

    eprintln!("Refusing to run — untrusted module(s) request sensitive permissions:");
    for (name, perms) in &blocked {
        eprintln!("  {name}: {}", perms.join("; "));
    }
    eprintln!("\nApprove with `limen trust <name>`, or re-run with --allow-untrusted.");
    bail!("blocked {} untrusted module(s)", blocked.len());
}

/// Shorten a `sha256:<hex>` digest for display.
fn short_digest(digest: &str) -> String {
    match digest.split_once(':') {
        Some((algo, hex)) => format!("{algo}:{}", &hex[..hex.len().min(12)]),
        None => digest.to_string(),
    }
}

/// Search paths: `--modules-dir` if given, else the configured paths; plus a
/// local `./modules` for in-repo development.
///
/// The order is which of two copies of one module runs: the directories of
/// `--modules-dir` as given; or the user's own in `modules/local/`, the
/// settings' `module_dirs`, what Limen installed. `./modules` is last in
/// both: nobody named it, and it replaces nothing.
fn resolve_search_dirs(cli: &Cli) -> Result<Vec<PathBuf>> {
    paths::ensure_dirs();
    let mut dirs = if cli.modules_dir.is_empty() {
        let config = Config::load()?;
        limen_registry::set_other_copies(Vec::new(), config.module_dirs.clone());
        config.search_dirs()
    } else {
        // A directory that was named and is not there is a mistake to be
        // told of, not a place with no modules in it.
        if let Some(missing) = cli.modules_dir.iter().find(|dir| !dir.is_dir()) {
            bail!(
                "--modules-dir {}: there is no such directory; nothing was done",
                missing.display()
            );
        }
        limen_registry::set_other_copies(cli.modules_dir.clone(), Vec::new());
        cli.modules_dir.clone()
    };
    let local = PathBuf::from("modules");
    if local.is_dir() && !dirs.contains(&local) {
        dirs.push(local);
    }
    Ok(dirs)
}

/// The modules in `dirs`, with a line for each copy that is not run because
/// another of its name is: which runs in place of which.
/// After an install, an update or a removal: where several modules
/// provide one capability, which runs, which do not and how to choose —
/// and what changed hands because its holder is gone. Nothing is started.
fn say_who_provides(dirs: &[PathBuf]) {
    let Ok(engine) = Engine::load(dirs) else {
        return;
    };
    for line in engine.holder_notes() {
        println!("{line}");
    }
    for line in engine.contest_lines() {
        println!("{line}");
    }
}

fn load(dirs: &[PathBuf]) -> Result<Engine> {
    let engine = Engine::load(dirs)?;
    for line in engine.in_place() {
        eprintln!("limen: {line}");
    }
    Ok(engine)
}

fn print_modules(engine: &Engine) {
    println!("{:<14} {:<9} PROVIDES", "MODULE", "VERSION");
    for spec in engine.modules() {
        let caps = if spec.capabilities.is_empty() {
            "-".to_string()
        } else {
            spec.capabilities.join(", ")
        };
        println!("{:<14} {:<9} {caps}", spec.name, spec.version);
        for (cap, req) in &spec.requires {
            println!("{:<14} {:<9}   requires {cap} {req}", "", "");
        }
    }
}

/// The modules that are here and are not loaded — a manifest that cannot be
/// read, a capability nobody provides, a circle of them, one that did not
/// start — each with why, by name.
fn not_loaded(engine: &Engine) -> Vec<(String, String)> {
    let mut failed: Vec<_> = engine
        .failed_modules()
        .iter()
        .map(|(name, why)| (name.clone(), one_line(why)))
        .collect();
    failed.sort();
    failed
}

/// A reason on one line.
fn one_line(why: &str) -> String {
    why.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Under a listing of the modules: the ones that are not loaded, and why.
/// Nothing when all of them are.
fn print_not_loaded(engine: &Engine) {
    let failed = not_loaded(engine);
    if failed.is_empty() {
        return;
    }
    println!();
    println!("not loaded ({}):", failed.len());
    for (name, why) in failed {
        println!("  {name}: {why}");
    }
}

/// An error of a run, with the modules that are not loaded said after it:
/// "no provider for capability x" is otherwise all that is said of a module
/// `x` that is here and broken.
fn with_not_loaded(e: anyhow::Error, engine: &Engine) -> anyhow::Error {
    let failed = not_loaded(engine);
    if failed.is_empty() {
        return e;
    }
    let mut said = format!("{e:#}\nnot loaded ({}):", failed.len());
    for (name, why) in failed {
        said.push_str(&format!("\n  {name}: {why}"));
    }
    anyhow!(said)
}

fn run_demo(dirs: &[PathBuf]) -> Result<()> {
    let mut engine = Engine::load(dirs)?;
    engine.start()?;

    let native = engine
        .run("demo.native", "shout", json!({ "name": "Fleet" }))
        .context("invoking demo.native.shout")?;
    println!("\n=== demo.native.shout (in-process native module) ===");
    println!("{}", serde_json::to_string_pretty(&native)?);

    let out = engine
        .run("demo.consumer", "run", json!({ "name": "Limen" }))
        .context("invoking demo.consumer.run")?;
    println!("\n=== demo.consumer.run (python -> broker -> subprocess + in-process) ===");
    println!("{}", serde_json::to_string_pretty(&out)?);

    engine.shutdown();
    Ok(())
}

/// `--allow-unsigned` is no longer a way to install: said before anything
/// is asked or changed, so that a script that passes it stops here.
fn no_allow_unsigned(given: bool) -> Result<()> {
    if given {
        bail!(
            "--allow-unsigned is no longer supported, and nothing was done. {}",
            limen_registry::OWN_MODULE_HINT
        );
    }
    Ok(())
}

/// A fingerprint in groups of four: made to be compared by eye.
fn grouped(fingerprint: &str) -> String {
    let digits: Vec<char> = fingerprint.chars().filter(|c| !c.is_whitespace()).collect();
    let fours: Vec<String> = digits.chunks(4).map(|four| four.iter().collect()).collect();
    fours.join(" ")
}

/// A fingerprint as it is compared: hex digits only, upper case — however
/// it was typed or pasted.
fn bare(fingerprint: &str) -> String {
    let digits = fingerprint.chars().filter(char::is_ascii_hexdigit);
    digits.collect::<String>().to_uppercase()
}

/// The user's answer to the question about an organization, or the
/// refusal that says how to give one.
///
/// With `--trust-key`: the fingerprints named are the answer, and it is a
/// yes only if the key the module is signed with is among them. Without:
/// asked in the terminal, where "yes" has to be typed and anything else is
/// no. With neither a flag nor a terminal there is nobody to ask, and
/// nothing is installed. There is no saying yes to whatever the key is.
fn agree_to(
    question: &limen_registry::OrganizationQuestion,
    reference: &str,
    trust_key: &[String],
) -> Result<limen_registry::Agreement> {
    use std::io::{BufRead, IsTerminal, Write};
    let agreed = |fingerprints: Vec<String>| limen_registry::Agreement {
        workspace_id: question.workspace_id.clone(),
        fingerprints,
    };
    // What is asked about: on the error stream, so that it is seen where
    // the output is piped away.
    let (name, module) = (&question.name, &question.module);
    if question.first {
        eprintln!(
            "{module} is published by {name} ({}), not by the Barracuda team.",
            question.slug
        );
        eprintln!("{name}'s signing keys:");
    } else {
        eprintln!(
            "{module} {} is signed with a key of {name} ({}) that you have not confirmed.",
            question.version, question.slug
        );
        eprintln!("The new keys of {name}:");
    }
    for key in &question.keys {
        let mut about = vec![key.user_id.clone()];
        if key.state == "retired" {
            about.push("retired".into());
        }
        if key.fingerprint == question.signed_by {
            about.push("this module is signed with it".into());
        }
        about.retain(|word| !word.is_empty());
        eprintln!("  {}  {}", grouped(&key.fingerprint), about.join(", "));
    }
    eprintln!(
        "Compare the fingerprints with the ones {name}'s administrator gave you. \
         If one differs, the answer is no."
    );

    if !trust_key.is_empty() {
        let named: Vec<String> = trust_key.iter().map(|key| bare(key)).collect();
        if let Some(odd) = trust_key
            .iter()
            .zip(&named)
            .find(|(_, key)| key.len() != 40)
        {
            bail!(
                "--trust-key {} is not a fingerprint: forty hex digits, the whole of it. \
                 Nothing was installed",
                odd.0
            );
        }
        if !named.contains(&question.signed_by) {
            bail!(
                "{module} was not installed: it is signed with the key {}, and --trust-key \
                 names another",
                grouped(&question.signed_by)
            );
        }
        return Ok(agreed(named));
    }
    let ask = if question.first {
        format!("Do you agree to receive {name}'s modules and their updates?")
    } else {
        format!("Do you confirm these keys as {name}'s?")
    };
    if !std::io::stdin().is_terminal() || !std::io::stderr().is_terminal() {
        bail!(
            "{module} was not installed: there is no terminal to ask you in. Run this in a \
             terminal, or name the key you checked: limen-cli add {reference} --trust-key {}",
            question.signed_by
        );
    }
    // The name is the website's word: printed as text, as all else is.
    let ask = limen_proto::printable(&ask);
    eprint!("{ask} Type yes to agree; anything else is no: ");
    let _ = std::io::stderr().flush();
    let mut answer = String::new();
    std::io::stdin()
        .lock()
        .read_line(&mut answer)
        .context("reading the answer")?;
    if !answer.trim().eq_ignore_ascii_case("yes") {
        bail!("{module} was not installed: you did not agree. Nothing was kept");
    }
    Ok(agreed(
        question
            .keys
            .iter()
            .map(|key| key.fingerprint.clone())
            .collect(),
    ))
}

/// An install refused as not signed by the team: say which modules, and
/// what to do with a module of one's own.
fn explain_unsigned(e: anyhow::Error) -> anyhow::Error {
    let Some(held) = e.downcast_ref::<limen_registry::UnsignedModules>() else {
        return e;
    };
    let mut lines = vec!["refused: not signed by the Barracuda team —".to_string()];
    for m in &held.modules {
        lines.push(match &m.unknown_key {
            Some(key) => format!("  {} {} from {} (signed by an unknown key, {key})", m.name, m.version, m.repo),
            None => format!("  {} {} from {} (no signature)", m.name, m.version, m.repo),
        });
    }
    lines.push(format!("{}.", limen_registry::OWN_MODULE_HINT));
    anyhow::anyhow!(lines.join("\n"))
}
