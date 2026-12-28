//! The Limen module manager.
//!
//! Modules come from the **Limen website**, by name (`sysinfo`,
//! `sysinfo@1.2.0`), or from a local path. The [`Registry`] fetches one, reads
//! its `limen.toml`, recursively resolves its `[dependencies]`, installs
//! everything into Limen's `modules/` — by owner, name and version,
//! `modules/barracuda/<name>/<version>/`, or `modules/local/<name>/` for a
//! copy of a local path — records a content digest, and writes a
//! [`Lockfile`]. What
//! Limen 0.36.0 left there, one directory a module, is moved to that layout
//! the first time this Limen starts (`migrate.rs`).
//!
//! Nothing is asked of GitHub. A module an older Limen installed from a
//! repository runs as it is and is no longer updated, unless the website's
//! catalogue has it; a reference to a repository is refused, with the
//! catalogue's name for it when there is one. When the website cannot be
//! asked, that is the error: there is nowhere else to go, and what is
//! installed loads and runs without it.
//!
//! A module from the website is checked against the team's signature before
//! it is installed (see `signing.rs`), by this Limen and with the keys built
//! into it — not by what the website says of it: a wrong signature refuses
//! the install, and one that is missing — or a stranger's — holds it back
//! until the user accepts it. Every installed module's SHA-256 digest is
//! locked as well, so a change made after the install is detectable.

pub mod access;
mod cache;
mod http;
#[doc(hidden)]
pub use http::set_patience;
mod leftovers;
mod listing;
mod lockfile;
mod migrate;
mod native;
mod organizations;
mod registry;
mod release;
mod revocation;
mod revoked;
mod signing;
mod source;
mod trust;
mod util;
#[doc(hidden)]
pub mod website;

pub use access::{Access, NotUpdated, Remembered};
pub use cache::set_cache_dir as set_registry_cache_dir;
pub use leftovers::clear_leftovers;
pub use listing::{RemoteModule, RemoteOwner, list_modules, list_modules_in, remembered_modules};
pub use lockfile::{
    FORMAT as LOCKFILE_FORMAT, GITHUB_DIR, Installed, LOCAL_DIR, LockEntry, LockOwner, Lockfile,
    TEAM_DIR, busy_path, goes_by, hold, same_owner, set_lock_wait,
};
pub use migrate::{
    Loadable, Migration, Moved, STAGING, left_in_place, loadable, migrate, migrate_as, module_home,
    pending as migration_pending, plain_name, prepare, run_by_another, version_dir,
};
pub use organizations::{ConfirmedKey, Organization, Organizations};
pub use registry::Standing;
pub use registry::{AgreedOrganization, OrganizationsShown};
pub use registry::{
    InstallReport, Registry, VerifyItem, VerifyStatus, set_other_copies, set_update_modules_dir,
};
pub use release::{TEAM_ORG, available_updates, is_team_repo, known_updates};
pub use revocation::{Answer, Answered, Checked, Place, RevokedShown, RollBackTo};
pub use revoked::{Choice, KEY_COMPROMISED, REVOKED, Revocations, Revoked};
pub use signing::{
    Agreement, AskedKey, DependencyConflict, NameTaken, NotTheOwners, OWN_MODULE_HINT,
    OrganizationQuestion, SIGNATURE_ASSETS, UnsignedModule, UnsignedModules, statement,
    statement_of,
};
pub use source::{SourceSpec, Wanted, same_repository};
pub use trust::TrustStore;
pub use util::{
    NotAsInstalled, digest_dir, fetched_tools, not_as_installed, not_as_recorded, not_installed,
};
pub use website::{MemberError, SignedIn, Wait, WebError, module_page, set_website, website_error};
