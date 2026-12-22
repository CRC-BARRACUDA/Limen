//! The Limen module manager.
//!
//! Modules are distributed as **GitHub repositories** (feature #4). Given a ref
//! like `owner/repo@1.2.0`, the [`Registry`] fetches it, reads its `limen.toml`,
//! recursively resolves its `[dependencies]` (which may point at other repos or
//! local paths), installs everything into Limen's `modules/` — a directory a
//! version, `modules/<name>/<version>/`, or `modules/<name>/` itself for a
//! copy of a local path — records a content digest, and writes a
//! [`Lockfile`]. What Limen 0.36.0 left there, one directory a module, is
//! moved to that layout the first time this Limen starts (`migrate.rs`).
//!
//! Fetching is transport-pluggable ([`source`]): the default handles both
//! `git`-cloned repos and local paths, so the whole resolve/install/lock/remove
//! machinery is exercisable offline with path-based fixtures — no network, in
//! the same spirit as v1's hermetic test suite.
//!
//! A module fetched from a repository is checked against the team's signature
//! before it is installed (see `signing.rs`): a wrong signature refuses the
//! install, and one that is missing — or a stranger's — holds it back until
//! the user accepts it. Every installed module's SHA-256 digest is locked as
//! well, so a change made after the install is detectable.

#[doc(hidden)]
pub mod choice;
mod github;
mod http;
mod lockfile;
mod migrate;
mod registry;
mod release;
mod signing;
mod source;
mod trust;
mod util;
#[doc(hidden)]
pub mod website;

pub use github::{
    fetch_remote_module, list_org_module_repos, list_org_modules, list_website_modules,
    set_cache_dir as set_registry_cache_dir,
    test_token as test_github_token, RemoteModule, RepoCandidate,
};
#[doc(hidden)]
pub use http::{api as github_api_url, set_github_base};
pub use http::set_token as set_github_token;
pub use lockfile::{
    FORMAT as LOCKFILE_FORMAT, Installed, LockEntry, LockOwner, Lockfile, busy_path, hold,
    same_owner, set_lock_wait,
};
pub use migrate::{
    Migration, Moved, STAGING, migrate, migrate_as, pending as migration_pending, plain_name,
    prepare, run_by_another, version_dir,
};
pub use registry::Standing;
pub use release::{available_updates, is_team_repo, latest_release_version, TEAM_ORG};
pub use registry::{
    set_update_modules_dir, InstallReport, Registry, VerifyItem,
    VerifyStatus,
};
pub use signing::{statement, NameTaken, UnsignedModule, UnsignedModules, SIGNATURE_ASSETS};
pub use source::{same_repository, SourceSpec};
pub use trust::TrustStore;
pub use choice::{Source as RegistrySource, Tried};
pub use util::digest_dir;
pub use website::set_website;
