//! The Limen engine.
//!
//! [`Engine`] sits on top of [`limen_host::Host`] and gives the frontends (CLI,
//! GUI) a small, stable surface: discover installed modules, start them, list
//! their capabilities, describe them, and run a capability method. It also owns
//! Limen's on-disk conventions — the `~/.limen` home ([`paths`]) and settings
//! ([`Config`]).
//!
//! Like v1, there is **no required config file**: defaults work out of the box,
//! and `~/.limen/settings.json` only holds what the user changes.

pub mod account;
pub mod avatar;
pub mod config;
pub mod engine;
pub mod environment;
pub mod gpg;
pub mod holders;
pub mod net;
pub mod paths;
pub mod security_key;
pub mod setup;
pub mod update;
pub mod vault;
pub mod workspace;

pub use config::Config;
pub use engine::Engine;
// `Launch` travels as a public field of `ModuleSpec`, so it was already part of
// this crate's surface — just unnameable, which left a `ModuleSpec` impossible
// to construct from outside. Exported so it can be.
pub use limen_host::{optional_met, runtimes::Runtime, Launch, Logger, ModuleSpec};
// Re-exported because *every* Limen binary must be able to be the elevated
// supervisor: it is elevated by path, and the only path safe to hand to `pkexec`
// is the running executable's own (see `limen_host::supervisor_bin`).
pub use limen_host::supervise;
pub use setup::{can_install, install_runtime, runtime_report, RuntimeInfo, RuntimeState};
pub use update::{
    UpdateError, UpdateInfo, apply_update, check_update, is_newer, notify, register_notifier,
    release_statement, release_statement_of, restart_app, set_update_dir,
};
