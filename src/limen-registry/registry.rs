//! The [`Registry`]: resolve a dependency graph, install it, and maintain the
//! lockfile.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Mutex;

use anyhow::{bail, Context, Result};
use limen_proto::{Abi, Language, Manifest};

use crate::lockfile::{GIT, Installed, LockEntry, LockOwner, Lockfile, PATH, WEBSITE, hold};
use crate::migrate::{plain_name, version_dir};
use crate::source::SourceSpec;
use crate::util::{copy_tree, digest_dir};


pub(crate) use crate::release::*;

static TEMP_COUNTER: AtomicU64 = AtomicU64::new(0);

/// Dev-mode override: a local directory of module builds to update from instead
/// of GitHub. Layout: `<dir>/<name>/` holding the module's `limen.toml` and built
/// library — the same shape as the dev `modules/` tree. Session-only.
static UPDATE_MODULES_DIR: Mutex<Option<PathBuf>> = Mutex::new(None);

/// Point module updates at a local directory (or `None` to clear). Set from the
/// in-app **dev mode** (available to everyone); not persisted, so it resets when
/// the app restarts. A relative path resolves against the working directory.
pub fn set_update_modules_dir(dir: Option<PathBuf>) {
    if let Ok(mut slot) = UPDATE_MODULES_DIR.lock() {
        *slot = dir;
    }
}

/// The active dev-mode module-update dir this session, if one was set.
pub(crate) fn update_modules_dir() -> Option<PathBuf> {
    UPDATE_MODULES_DIR.lock().ok().and_then(|slot| slot.clone())
}

/// A module's name as used for the local update dir: the repo slug's last segment
/// without the `limen-` prefix (`owner/limen-devices` → `devices`).
fn module_name_from_repo(repo: &str) -> &str {
    let last = repo.rsplit('/').next().unwrap_or(repo);
    last.strip_prefix("limen-").unwrap_or(last)
}

/// The version declared in `<dir>/<name>/limen.toml`, for the local update check.
pub(crate) fn local_module_version(dir: &Path, repo: &str) -> Option<String> {
    let name = module_name_from_repo(repo);
    let text = std::fs::read_to_string(dir.join(name).join("limen.toml")).ok()?;
    let manifest: Manifest = toml::from_str(&text).ok()?;
    Some(manifest.module.version)
}

/// What an `add`/`update` installed.
#[derive(Debug, Default)]
pub struct InstallReport {
    pub installed: Vec<LockEntry>,
    /// What there is to say of it, a line a module: which release was taken,
    /// that a repository has none and its branch was, that nothing newer is
    /// released.
    pub notes: Vec<String>,
}

/// Which revision of a repository an install takes.
#[derive(Debug, Clone)]
enum Pin {
    /// Its latest release, by the tag: what an install that names no version
    /// takes. Source, signature and library then come from that one release.
    Release(String),
    /// A module of the website's catalogue, at the version the catalogue
    /// lists: taken from the website — or, if the website cannot be asked
    /// after all, from GitHub, as [`Pin::Release`].
    Website { name: String, version: String },
    /// Its default branch: a repository outside the team's with no release.
    Branch,
    /// What was asked for by name — a tag, a branch — or a source with no
    /// releases to ask about: a local path, a git remote that is not GitHub.
    AsGiven,
}

/// The result of verifying one installed module against the lockfile.
#[derive(Debug)]
pub struct VerifyItem {
    pub name: String,
    pub status: VerifyStatus,
}

#[derive(Debug, PartialEq, Eq)]
pub enum VerifyStatus {
    /// On-disk digest matches the lockfile.
    Ok,
    /// The files changed since install (tamper / local edit).
    Modified { expected: String, actual: String },
    /// Locked but the files are gone.
    Missing,
}

/// What Limen says of an installed module: whose it is, and whether it is
/// still what was installed.
///
/// Never taken from what a module says of itself, and never from where it is
/// listed alone: "official" is the team's signature, checked on this machine,
/// on files the website gave as the team's and that have not changed since.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Standing {
    /// Published by the Limen team, and these are exactly the files they
    /// signed.
    Official,
    /// It was official when it was installed; its files have changed since.
    Modified,
    /// Not the team's — or not signed by the team.
    ThirdParty,
    /// From a local directory: the developer's own, whoever wrote it.
    Local,
    /// Installed from one of the team's repositories by an older Limen, and
    /// the website has not been asked yet whether it is the module it lists
    /// under this name. It becomes that module's entry when it has.
    Unchecked,
    /// Installed from a repository on GitHub by an older Limen, and not a
    /// module of the website's: it runs, and is no longer updated.
    FromGitHub,
}

impl Standing {
    /// The word for it in a listing.
    pub fn word(self) -> &'static str {
        match self {
            Standing::Official => "official",
            Standing::Modified => "modified",
            Standing::ThirdParty => "third-party",
            Standing::Local => "local",
            Standing::Unchecked => "not checked",
            Standing::FromGitHub => "from GitHub",
        }
    }
}

/// What one install — a module and its dependencies, or an update of several
/// — knows of the website's catalogue, asked once.
#[derive(Default)]
struct Catalogue {
    /// `None`: not asked yet. An empty list when the website cannot be asked:
    /// nothing is a catalogue module then, and everything goes to GitHub.
    listed: std::cell::RefCell<Option<Vec<crate::website::CatalogueEntry>>>,
    /// Why the website could not be asked, when it could not.
    unasked: std::cell::RefCell<Option<String>>,
}

impl Catalogue {
    /// The catalogue's module that lives in `repo`, if it has one. The team's
    /// repository and the website are the same module, so it is the
    /// repository that says whether the website is where to ask. Only "too
    /// many requests" is an error: that is the website's answer, and GitHub
    /// is not asked in its place.
    fn entry(&self, repo: &str) -> Result<Option<crate::website::CatalogueEntry>> {
        self.ask()?;
        Ok(self
            .listed
            .borrow()
            .iter()
            .flatten()
            .find(|m| !m.repo.is_empty() && crate::source::same_repository(&m.repo, repo))
            .cloned())
    }

    /// The catalogue's module called `name`. For a module that is the
    /// website's there is nowhere else to ask: that the website cannot be
    /// asked is an error.
    fn named(&self, name: &str) -> Result<Option<crate::website::CatalogueEntry>> {
        match self.answered()? {
            Some(listed) => Ok(listed.into_iter().find(|m| m.name == name)),
            None => bail!(
                "the Limen website cannot be asked ({}): {name} was not looked up; try again later",
                self.unasked
                    .borrow()
                    .as_deref()
                    .unwrap_or("it is turned off")
            ),
        }
    }

    /// What the website lists — `None` when it could not be asked.
    fn answered(&self) -> Result<Option<Vec<crate::website::CatalogueEntry>>> {
        self.ask()?;
        if self.unasked.borrow().is_some() {
            return Ok(None);
        }
        Ok(self.listed.borrow().clone())
    }

    /// Ask the website for its catalogue, the once.
    fn ask(&self) -> Result<()> {
        use crate::choice::Tried;
        if self.listed.borrow().is_none() {
            let listed = match crate::choice::ask(|| {
                crate::website::team_modules(crate::website::Wait::Yes)
            }) {
                Tried::Website(listed) => listed,
                Tried::Refused(no) => return Err(no.into()),
                Tried::GitHub { why } => {
                    if crate::website::api().is_some() {
                        eprintln!("[registry] from GitHub: {why}");
                    }
                    *self.unasked.borrow_mut() = Some(why);
                    Vec::new()
                }
            };
            *self.listed.borrow_mut() = Some(listed);
        }
        Ok(())
    }
}

/// One fetched-but-not-yet-installed module, held in a temp dir during resolve.
struct Resolved {
    version: String,
    source: SourceSpec,
    tempdir: PathBuf,
    branch: String,
    commit: String,
    /// Which release, or that it was the branch: for the report.
    note: Option<String>,
    /// What its signature says. None: from a local path, not checked.
    signature: Option<limen_sign::Verdict>,
    /// The website gave it, as this owner's: recorded as the website's
    /// module. `None`: from a repository or a path.
    owner: Option<LockOwner>,
}

impl Resolved {
    /// What the lockfile's `source` will say of it.
    fn kind(&self) -> &'static str {
        match (&self.owner, &self.source) {
            (Some(_), _) => WEBSITE,
            (None, SourceSpec::Path { .. }) => PATH,
            (None, _) => GIT,
        }
    }

    /// Where it comes from, to be shown.
    fn origin(&self) -> String {
        match self.kind() {
            WEBSITE => "the Limen website".to_string(),
            _ => self.source.reference(),
        }
    }
}

/// A module as the website gave it: unpacked, with what the website says of
/// the version — its signatures and its libraries.
struct FromWebsite {
    version: crate::website::Version,
    meta: crate::source::GitMeta,
}

pub struct Registry {
    home: PathBuf,
    /// Install modules the team did not sign: the user said so.
    accept_unsigned: bool,
    /// The keys to check against, when not the team's (tests).
    keys: Option<std::sync::Arc<limen_sign::Keyring>>,
}

impl Registry {
    pub fn new(home: impl Into<PathBuf>) -> Self {
        Self { home: home.into(), accept_unsigned: false, keys: None }
    }

    /// Install modules that are not signed by the team as well — what the user
    /// answers when an install is held back with
    /// [`UnsignedModules`](crate::UnsignedModules). A signature that is wrong
    /// still refuses.
    pub fn accept_unsigned(mut self, yes: bool) -> Self {
        self.accept_unsigned = yes;
        self
    }

    /// Check against these keys instead of the team's.
    #[doc(hidden)]
    pub fn with_keys(mut self, keys: std::sync::Arc<limen_sign::Keyring>) -> Self {
        self.keys = Some(keys);
        self
    }

    fn keys(&self) -> &limen_sign::Keyring {
        self.keys.as_deref().unwrap_or_else(|| limen_sign::Keyring::team())
    }

    /// What the team's signature says of a module fetched from `repo` into
    /// `dir`: its statement's signature is looked for in the release of its
    /// version. No release, or none reachable: unsigned.
    fn check_fetched(&self, repo: &str, pinned: Option<&str>, name: &str, version: &str, dir: &Path) -> Result<limen_sign::Verdict> {
        let digest = digest_dir(dir)?;
        let slug = github_slug(repo);
        let on_github = !slug.contains("://") && !slug.starts_with("git@") && slug.matches('/').count() == 1;
        let mut signature = None;
        if on_github {
            // The release of this version: tagged as asked for, or `v1.2.3`, or `1.2.3`.
            let tags: Vec<String> = match pinned {
                Some(tag) => vec![tag.to_string()],
                None => vec![format!("v{version}"), version.to_string()],
            };
            for tag in tags {
                let Ok(assets) = release_assets(slug, Some(&tag)) else { continue };
                if let Some(url) = crate::signing::statement_signature(&assets) {
                    signature = Some(
                        crate::signing::fetch(url)
                            .ok_or_else(|| anyhow::anyhow!("downloading the signature of {name} {version} failed"))?,
                    );
                }
                break;
            }
        }
        Ok(crate::signing::check_statement(self.keys(), name, version, &digest, signature.as_deref()))
    }

    pub fn modules_dir(&self) -> PathBuf {
        self.home.join("modules")
    }

    pub fn lock_path(&self) -> PathBuf {
        self.home.join("limen.lock")
    }

    fn temp_root(&self) -> PathBuf {
        self.home.join(".tmp")
    }

    /// Install a module (and its dependency graph) from a ref like
    /// `owner/repo@1.2.0`, a `file:`/local path, updating the lockfile.
    ///
    /// A bare name — `sysinfo`, `sysinfo@0.2.0` — is a module of the website's
    /// catalogue, unless a directory of that name is here: that comes first,
    /// and the report says it did.
    pub fn add(&self, reference: &str) -> Result<InstallReport> {
        if let Some((name, version)) = crate::source::catalogue_name(reference) {
            return self.add_by_name(name, version);
        }
        let root = SourceSpec::parse_ref(reference);
        let shadows = matches!(&root, SourceSpec::Path { .. })
            && !reference.contains(['/', '\\', ':'])
            && !reference.starts_with('.');
        let mut report = self.install_from(root, None, &Catalogue::default())?;
        if shadows {
            report.notes.push(format!(
                "installed the directory {reference} that is here, not a module of that name from the catalogue"
            ));
        }
        Ok(report)
    }

    /// Install a module of the website's catalogue by its name, at `version`
    /// or at its newest. What [`Registry::add`] does with a bare name, for a
    /// caller that has the name from the catalogue itself: nothing on the
    /// disk is looked at first.
    ///
    /// The website is the only place it comes from: with the website out of
    /// reach the error says so. A name the catalogue does not have is not
    /// tried as anything else.
    pub fn add_by_name(&self, name: &str, version: Option<&str>) -> Result<InstallReport> {
        use crate::choice::Tried;
        use crate::website::{self, Wait, WebError};
        let asked = version.unwrap_or("latest");
        let found = match crate::choice::ask(|| website::version(name, asked, Wait::Yes)) {
            Tried::Website(found) => found,
            Tried::Refused(WebError::Missing { code, .. }) if code == "version_not_found" && version.is_some() => {
                bail!("the catalogue has no version {asked} of {name}")
            }
            Tried::Refused(WebError::Missing { .. }) => bail!("no such module in the catalogue: {name}"),
            Tried::Refused(no) => return Err(no.into()),
            Tried::GitHub { why } => {
                bail!(
                    "the Limen website cannot be asked ({why}): {name} was not installed; try again later"
                )
            }
        };
        if let Some(why) = website::needs_newer_limen(name, &found.owner) {
            bail!("{why}");
        }
        // The module is its name: whether it has a repository, and which,
        // is for a link to its sources and nothing else.
        let spec = SourceSpec::Website {
            name: found.name.clone(),
        };
        let pin = Pin::Website {
            name: found.name,
            version: found.version,
        };
        self.install_from(spec, Some(pin), &Catalogue::default())
    }

    /// Install a module (and its dependency graph) from a source already
    /// worked out — a manifest's own entry, which is not a ref to be parsed.
    pub fn add_source(&self, source: SourceSpec) -> Result<InstallReport> {
        self.install_from(source, None, &Catalogue::default())
    }

    /// List the currently locked (installed) modules.
    pub fn list(&self) -> Result<Vec<LockEntry>> {
        Ok(Lockfile::load(&self.lock_path())?.modules)
    }

    /// Where the version of `entry` that runs is on the disk; `None` when
    /// none of it runs.
    pub fn dir_of(&self, entry: &LockEntry) -> Option<PathBuf> {
        Some(version_dir(
            &self.modules_dir(),
            entry,
            entry.active.as_deref()?,
        ))
    }

    /// The lockfile, to be changed: with the lock taken, and read after it
    /// was. Refused while the modules are still laid out as Limen 0.36.0
    /// left them — the move comes first.
    fn lock_to_change(&self) -> Result<(crate::lockfile::Held, Lockfile)> {
        // Looked at before the lock is taken, too: what is refused leaves
        // nothing behind — not even the lock's file, which a Limen run by
        // another user would leave as that user's.
        Self::moved(&Lockfile::load(&self.lock_path())?)?;
        let held = hold(&self.home)?;
        let lock = Lockfile::load(&self.lock_path())?;
        Self::moved(&lock)?;
        Ok((held, lock))
    }

    /// An error while the modules are still laid out as Limen 0.36.0 left
    /// them: nothing is installed, updated or removed on top of that.
    fn moved(lock: &Lockfile) -> Result<()> {
        if lock.unmigrated {
            bail!(
                "the installed modules are still laid out as an older Limen kept them, and have to be \
                 moved first: start Limen as the user its folder belongs to. Nothing was changed"
            );
        }
        Ok(())
    }

    /// Make the modules an older Limen installed from the team's
    /// repositories the website's: each one that `listed` — what the website
    /// lists, just asked — has under the same name as the team's. Returns
    /// their names.
    ///
    /// Both must hold. By the name alone, somebody's fork that kept the name
    /// would be replaced by the team's files at the next update; by the
    /// repository alone, a module the team no longer publishes would look
    /// as if it still were.
    ///
    /// Only the entry changes: nothing is fetched and no file is compared.
    /// The version, its digest and who signed it stay, so one that was not
    /// signed is no more official after this than before.
    pub fn convert(&self, listed: &[crate::website::CatalogueEntry]) -> Result<Vec<String>> {
        let teams = |m: &LockEntry| {
            m.source == GIT
                && crate::release::is_team_repo(&m.repo)
                && listed.iter().any(|c| c.name == m.name && c.owner.is_team())
        };
        // A look first, without the lock: there is seldom anything to do.
        let now = Lockfile::load(&self.lock_path())?;
        if now.unmigrated
            || !now.modules.iter().any(teams)
            || crate::migrate::run_by_another(&self.home)
        {
            return Ok(Vec::new());
        }
        let (_held, mut lock) = self.lock_to_change()?;
        let mut converted = Vec::new();
        for entry in lock.modules.iter_mut().filter(|m| teams(m)) {
            entry.source = WEBSITE.to_string();
            entry.owner = Some(LockOwner::Team);
            entry.repo.clear();
            converted.push(entry.name.clone());
        }
        if !converted.is_empty() {
            lock.save(&self.lock_path())?;
        }
        Ok(converted)
    }

    /// The background check: which installed modules have a newer version
    /// (see [`available_updates`]) — and, the website having answered, the
    /// older Limen's installs of the team's modules made the website's
    /// ([`Registry::convert`]), from the same one answer. The names of those
    /// come second.
    pub fn check_updates(
        &self,
        installed: &[(String, String, String)],
    ) -> Option<(std::collections::HashMap<String, String>, Vec<String>)> {
        let mut converted = Vec::new();
        let updates =
            crate::release::updates_and(installed, |listed| match self.convert(listed) {
                Ok(names) => converted = names,
                Err(e) => eprintln!(
                    "[registry] the entries of the team's modules were not updated: {e:#}"
                ),
            })?;
        Some((updates, converted))
    }

    /// Delete what an update left behind: the directories of versions the
    /// lockfile no longer has. An update deletes the old version itself,
    /// last; this is for the one it could not — held open by a running
    /// module — at the next start. Never by another user than the home's
    /// owner.
    pub fn tidy(&self) -> Result<()> {
        if crate::migrate::run_by_another(&self.home) {
            return Ok(());
        }
        let stale = |lock: &Lockfile| -> Vec<PathBuf> {
            lock.modules
                .iter()
                .flat_map(|entry| self.other_versions(entry))
                .collect()
        };
        let now = Lockfile::load(&self.lock_path())?;
        if now.unmigrated || stale(&now).is_empty() {
            return Ok(());
        }
        let (_held, lock) = self.lock_to_change()?;
        for dir in stale(&lock) {
            let _ = std::fs::remove_dir_all(dir);
        }
        Ok(())
    }

    /// The directories under `modules/<name>/` that hold a version of
    /// `entry` the lockfile does not have. Nothing else in there is named:
    /// only what is a module's directory by its `limen.toml`.
    ///
    /// None at all unless the version that runs is there, whole. A lockfile
    /// that names a version the disk does not have — an old one put back by
    /// hand, without its directories — is no ground to delete by: what is
    /// there may be the only copy of the module.
    fn other_versions(&self, entry: &LockEntry) -> Vec<PathBuf> {
        if !plain_name(&entry.name) {
            return Vec::new();
        }
        let home = self.modules_dir().join(&entry.name);
        if entry.source == PATH || home.join("limen.toml").is_file() {
            return Vec::new();
        }
        let runs = entry.active.as_deref().filter(|v| plain_name(v));
        if !runs.is_some_and(|v| home.join(v).join("limen.toml").is_file()) {
            return Vec::new();
        }
        let Ok(found) = std::fs::read_dir(&home) else {
            return Vec::new();
        };
        found
            .flatten()
            .map(|e| e.path())
            .filter(|dir| dir.join("limen.toml").is_file())
            .filter(|dir| {
                let version = dir.file_name().and_then(|n| n.to_str()).unwrap_or_default();
                !entry.installed.iter().any(|i| i.version == version)
            })
            .collect()
    }

    /// What to say of an installed module — see [`Standing`]. Reads the
    /// module's files (to see that they are the ones that were signed) and
    /// nothing over the network: where the catalogue is needed it is the one
    /// last read.
    pub fn standing(&self, entry: &LockEntry) -> Standing {
        match entry.source.as_str() {
            PATH => return Standing::Local,
            GIT => {
                // An older Limen's install. One of the team's repositories
                // may be the module the website lists under this name: until
                // the website has said, that is not known. It has said once
                // its catalogue is here and does not have the name — had it
                // the name, the entry would be the website's by now, or is
                // about to be.
                let remembered = crate::website::remembered_team_modules();
                let open = crate::release::is_team_repo(&entry.repo)
                    && (remembered.is_empty() || remembered.iter().any(|m| m.name == entry.name));
                return if open {
                    Standing::Unchecked
                } else {
                    Standing::FromGitHub
                };
            }
            _ => {}
        }
        // The website gave it as the team's, with the team's signature,
        // verified when it was installed. What the website says alone makes
        // nothing official: a version that was not signed is not.
        if entry.owner != Some(LockOwner::Team) || entry.signed_by().is_empty() {
            return Standing::ThirdParty;
        }
        // …and the files are still those.
        match self.dir_of(entry).map(|dir| digest_dir(&dir)) {
            Some(Ok(now)) if now == entry.digest() => Standing::Official,
            _ => Standing::Modified,
        }
    }

    /// Recompute each installed module's digest and compare to the lockfile,
    /// detecting tampering or drift.
    pub fn verify(&self) -> Result<Vec<VerifyItem>> {
        let lock = Lockfile::load(&self.lock_path())?;
        let mut items = Vec::with_capacity(lock.modules.len());
        for entry in &lock.modules {
            let status = match self.dir_of(entry).filter(|dir| dir.exists()) {
                None => VerifyStatus::Missing,
                Some(dir) => {
                    let actual = digest_dir(&dir)?;
                    if actual == entry.digest() {
                        VerifyStatus::Ok
                    } else {
                        VerifyStatus::Modified {
                            expected: entry.digest().to_string(),
                            actual,
                        }
                    }
                }
            };
            items.push(VerifyItem {
                name: entry.name.clone(),
                status,
            });
        }
        Ok(items)
    }

    /// Remove an installed module: delete its files — every version — and
    /// drop it from the lock.
    pub fn remove(&self, name: &str) -> Result<bool> {
        // The name becomes a directory to delete, whole. Only a module's
        // name does: `..` here was Limen's whole folder, an empty name all
        // the modules, a path any directory at all.
        if !plain_name(name) {
            bail!(
                "{name:?} is not a module's name: nothing was removed{}",
                if crate::lockfile::one_component(name) {
                    " (a module of that name, if there is one, is removed by deleting its directory by hand)"
                } else {
                    ""
                }
            );
        }
        let (_held, mut lock) = self.lock_to_change()?;
        let existed = lock.remove(name);
        // One put into the folder by hand has no entry, and goes too.
        let dir = self.modules_dir().join(name);
        let there = dir.symlink_metadata().is_ok();
        if there {
            std::fs::remove_dir_all(&dir)
                .with_context(|| format!("removing {}", dir.display()))?;
        }
        if existed {
            lock.save(&self.lock_path())?;
        }
        Ok(existed || there)
    }

    /// Which revision an install of `spec` takes when it names none. A module
    /// of the website's catalogue: the version the catalogue lists, from the
    /// website. Anything else — or everything, when the website cannot be
    /// asked — by [`Registry::github_pin`].
    fn pin(&self, spec: &SourceSpec, catalogue: &Catalogue) -> Result<Pin> {
        if let SourceSpec::Git { repo, version: None } = spec
            && crate::source::github_slug(repo).is_some()
            && let Some(listed) = catalogue.entry(repo)?
        {
            return Ok(Pin::Website { name: listed.name, version: listed.version });
        }
        self.github_pin(spec)
    }

    /// Which revision an install of `spec` takes from GitHub when it names
    /// none: the latest release. A repository with no release is an error for the team's
    /// — "not released yet" is the honest answer — and its default branch for
    /// anyone else's. That GitHub could not be asked is an error too, never a
    /// reason to take the branch: one command must not install different
    /// things by GitHub's mood.
    fn github_pin(&self, spec: &SourceSpec) -> Result<Pin> {
        let SourceSpec::Git { repo, version: None } = spec else {
            return Ok(Pin::AsGiven);
        };
        let Some(slug) = crate::source::github_slug(repo) else {
            return Ok(Pin::AsGiven);
        };
        match latest_release_tag(&slug).with_context(|| format!("asking for the latest release of {slug}"))? {
            Some(tag) => Ok(Pin::Release(tag)),
            None if is_team(&slug) => bail!("{slug} is not released on GitHub yet"),
            None => Ok(Pin::Branch),
        }
    }

    /// What an update of `entry` installs: `None` when there is nothing to.
    ///
    /// A module from a repository moves to its latest release, and only
    /// upwards: a release that is not newer than what is installed is left
    /// alone, which is also what keeps an update from ever being a downgrade.
    /// The one exception is the same version installed from somewhere other
    /// than its release — a branch that has since been released — which is
    /// put on the release.
    ///
    /// A module of the website's catalogue is asked about there: what the
    /// catalogue lists is its newest version. GitHub, which may lag behind
    /// the website, is asked only when the website cannot be.
    ///
    /// The website's own module is asked about there and nowhere else: one
    /// the catalogue no longer lists has nothing newer.
    fn newer(&self, entry: &LockEntry, catalogue: &Catalogue) -> Result<Option<(SourceSpec, Pin)>> {
        let spec = SourceSpec::from_lock_latest(entry);
        if let SourceSpec::Website { name } = &spec {
            let Some(listed) = catalogue.named(name)? else {
                return Ok(None);
            };
            if let Some(why) = crate::website::needs_newer_limen(name, &listed.owner) {
                bail!("{why}");
            }
            let moves = is_newer(&listed.version, entry.version());
            return Ok(moves.then_some((
                spec,
                Pin::Website {
                    name: listed.name,
                    version: listed.version,
                },
            )));
        }
        let SourceSpec::Git { repo, .. } = &spec else {
            return Ok(Some((spec, Pin::AsGiven)));
        };
        let Some(slug) = crate::source::github_slug(repo) else {
            return Ok(Some((spec, Pin::AsGiven)));
        };
        if let Some(listed) = catalogue.entry(repo)? {
            let moves = is_newer(&listed.version, entry.version());
            return Ok(moves.then_some((spec, Pin::Website { name: listed.name, version: listed.version })));
        }
        let branch = entry
            .current()
            .map(|i| i.branch.as_str())
            .unwrap_or_default();
        match latest_release_tag(&slug)
            .with_context(|| format!("asking for the latest release of {slug}"))?
        {
            Some(tag) => {
                let released = tag_version(&tag);
                // (`v1.2.0` and `1.2.0` are one release: the website's copy
                // of a version is recorded with the `v`.)
                let moves = is_newer(released, entry.version())
                    || (released == entry.version() && tag_version(branch) != released);
                Ok(moves.then_some((spec, Pin::Release(tag))))
            }
            // The team's, with no release: nothing to move to.
            None if is_team(&slug) => Ok(None),
            None => Ok(Some((spec, Pin::Branch))),
        }
    }

    /// Bring locked modules (all, or just `name`) to their latest release, or
    /// re-read an edited local path. A module with nothing newer released is
    /// left as it is, and said so in the report's notes.
    pub fn update(&self, name: Option<&str>) -> Result<InstallReport> {
        let mut lock = Lockfile::load(&self.lock_path())?;
        // Before anything is asked of anybody.
        Self::moved(&lock)?;
        let catalogue = Catalogue::default();
        // An older Limen's installs of the team's modules become the
        // website's first, if the website is there to say which they are:
        // they are then updated as what they are.
        let from_team = |m: &LockEntry| m.source == GIT && crate::release::is_team_repo(&m.repo);
        if update_modules_dir().is_none()
            && lock.modules.iter().any(from_team)
            && let Some(listed) = catalogue.answered()?
            && !self.convert(&listed)?.is_empty()
        {
            lock = Lockfile::load(&self.lock_path())?;
        }
        let targets: Vec<&LockEntry> = lock
            .modules
            .iter()
            .filter(|m| name.is_none_or(|n| n == m.name))
            .collect();
        if targets.is_empty() {
            bail!("nothing to update{}", name.map(|n| format!(" (no module {n})")).unwrap_or_default());
        }

        let mut report = InstallReport::default();
        for entry in targets {
            // In dev mode a `--update-modules-dir` override installs from a
            // local copy instead.
            let (spec, pin) = match update_modules_dir() {
                Some(dir) => (SourceSpec::Path { path: dir.join(&entry.name) }, Pin::AsGiven),
                None => match self.newer(entry, &catalogue)? {
                    Some(found) => found,
                    None => {
                        report.notes.push(format!("{}: nothing newer released", entry.name));
                        continue;
                    }
                },
            };
            let sub = self.install_from(spec, Some(pin), &catalogue)?;
            report.installed.extend(sub.installed);
            report.notes.extend(sub.notes);
        }
        Ok(report)
    }

    /// Core flow: resolve the graph rooted at `root`, install every module,
    /// digest it, and upsert the lockfile.
    ///
    /// `pin` is the revision of `root` when the caller has already worked it
    /// out (an update has: it asked what is newest to know whether to move).
    fn install_from(&self, root: SourceSpec, pin: Option<Pin>, catalogue: &Catalogue) -> Result<InstallReport> {
        let mut resolved: BTreeMap<String, Resolved> = BTreeMap::new();
        let result = self.resolve(root, pin, catalogue, &mut resolved);

        // Whatever happens, don't leave temp dirs behind.
        let cleanup = |resolved: &BTreeMap<String, Resolved>| {
            for r in resolved.values() {
                let _ = std::fs::remove_dir_all(&r.tempdir);
            }
            let _ = std::fs::remove_dir_all(self.temp_root());
        };
        if let Err(e) = result {
            cleanup(&resolved);
            return Err(e);
        }
        // Everything is fetched: from here on the disk and the lockfile
        // change, one Limen at a time. The lockfile is read now, with the
        // lock held, and not before the downloads.
        let (_held, lock) = match self.lock_to_change() {
            Ok(taken) => taken,
            Err(e) => {
                cleanup(&resolved);
                return Err(e);
            }
        };
        // Before anything is put in place: is each name free, or held by this
        // same module? One that another's module holds stops it all — the
        // root and its dependencies are in this one set. A local path is the
        // developer's own copy and may take the place of any; it is only
        // said what it took the place of.
        let mut replaced = Vec::new();
        for (name, r) in &resolved {
            // The name is a directory's name, made and deleted by it — the
            // manifest's own word, so checked: `..` would be Limen's folder.
            if !plain_name(name) {
                cleanup(&resolved);
                bail!(
                    "a module that calls itself {name:?} cannot be installed: that is not a name a \
                     directory can have here (letters, digits, '.', '-', '_', '+')"
                );
            }
            // The version is a directory's name from here on.
            if r.kind() != PATH && !plain_name(&r.version) {
                cleanup(&resolved);
                bail!(
                    "{name} says its version is {:?}, which cannot be a directory's name: not installed",
                    r.version
                );
            }
            let Some(held) = lock.entry(name) else {
                continue;
            };
            let same = match (held.source.as_str(), r.kind()) {
                (PATH, PATH) => true,
                (PATH, _) => {
                    replaced.push(format!(
                        "{name}: replaced the local copy from {}",
                        held.path
                    ));
                    true
                }
                (_, PATH) => {
                    replaced.push(format!(
                        "{name}: this local copy replaced the one from {}",
                        held.origin()
                    ));
                    true
                }
                (WEBSITE, WEBSITE) => held.owner == r.owner,
                // An older Limen's install of the team's module, and the
                // website's module of that name: one module. Anybody else's
                // repository under that name is another.
                (GIT, WEBSITE) => {
                    r.owner == Some(LockOwner::Team) && crate::release::is_team_repo(&held.repo)
                }
                (WEBSITE, _) => {
                    held.owner == Some(LockOwner::Team)
                        && crate::release::is_team_repo(&r.source.reference())
                }
                _ => crate::source::same_repository(&held.repo, &r.source.reference()),
            };
            if !same {
                let taken = crate::signing::NameTaken {
                    name: name.clone(),
                    installed: held.origin(),
                    wanted: r.origin(),
                };
                cleanup(&resolved);
                return Err(taken.into());
            }
        }

        // Is all of it the team's — and if not, did the user say to install
        // it all the same?
        let verdicts: Vec<_> =
            resolved.iter().map(|(name, r)| (name.clone(), r.version.clone(), r.signature.clone())).collect();
        if let Err(mut e) = crate::signing::admit(&verdicts, self.accept_unsigned) {
            // Held back to be asked about: say where each comes from.
            if let Some(held) = e.downcast_mut::<crate::signing::UnsignedModules>() {
                for (name, r) in &resolved {
                    if let Some(m) = held.modules.iter_mut().find(|m| &m.name == name) {
                        m.repo = r.origin();
                    }
                }
            }
            cleanup(&resolved);
            return Err(e);
        }

        let mut lock = lock;
        let mut report = InstallReport { notes: replaced, ..InstallReport::default() };
        std::fs::create_dir_all(self.modules_dir())
            .with_context(|| format!("creating {}", self.modules_dir().display()))?;

        for (name, r) in &resolved {
            // A local copy is the one directory `modules/<name>/`; anything
            // else a directory of its version in there. What is fetched is
            // whole and checked by now, and is renamed into place: a
            // download that broke left nothing where a module is looked for.
            let home = self.modules_dir().join(name);
            let local = r.kind() == PATH;
            let dest = if local {
                home.clone()
            } else {
                home.join(&r.version)
            };
            if local || home.join("limen.toml").is_file() {
                // The one-level form goes, or comes: it cannot hold versions.
                let _ = std::fs::remove_dir_all(&home);
            } else {
                // The same version again: over itself.
                let _ = std::fs::remove_dir_all(&dest);
            }
            place(&r.tempdir, &dest)
                .with_context(|| format!("installing {name} into {}", dest.display()))?;
            let (signed_by, fingerprint) = match &r.signature {
                Some(limen_sign::Verdict::Valid(signer)) => {
                    (signer.name.clone(), signer.fingerprint.clone())
                }
                _ => (String::new(), String::new()),
            };
            let entry = LockEntry {
                name: name.clone(),
                source: r.kind().to_string(),
                repo: if r.kind() == GIT {
                    r.source.reference()
                } else {
                    String::new()
                },
                path: if local {
                    r.source.reference()
                } else {
                    String::new()
                },
                active: Some(r.version.clone()),
                owner: r.owner.clone(),
                active_in: BTreeMap::new(),
                // The one version: the one it replaces is deleted below.
                installed: vec![Installed {
                    version: r.version.clone(),
                    digest: digest_dir(&dest)?,
                    signed_by,
                    fingerprint,
                    commit: r.commit.clone(),
                    branch: r.branch.clone(),
                }],
            };
            lock.upsert(entry.clone());
            report.installed.push(entry);
            if let Some(note) = &r.note {
                report.notes.push(format!("{name}: {note}"));
            }
        }

        lock.save(&self.lock_path())?;
        // Last, with the new version in place and on record: the version it
        // took the place of. Nothing is carried over from it. One that is
        // held open — a library a running module has loaded — stays until
        // the next start ([`Registry::tidy`]).
        for entry in &report.installed {
            for old in self.other_versions(entry) {
                let _ = std::fs::remove_dir_all(old);
            }
        }
        cleanup(&resolved);
        Ok(report)
    }

    /// Recursively fetch `spec` and its dependencies into temp dirs.
    fn resolve(
        &self,
        spec: SourceSpec,
        pin: Option<Pin>,
        catalogue: &Catalogue,
        acc: &mut BTreeMap<String, Resolved>,
    ) -> Result<()> {
        let mut pin = match pin {
            Some(pin) => pin,
            None => self.pin(&spec, catalogue)?,
        };
        let tempdir = self.new_temp()?;

        // The website first, for a module of its catalogue. It gives the
        // files, and what the team's signature says of them; if it turns out
        // not to be there to ask, GitHub is, by its own rule.
        let mut from_website = None;
        if let Pin::Website { name, version } = &pin {
            match self.fetch_from_website(name, version, &tempdir)? {
                Some(fetched) => from_website = Some(fetched),
                None if matches!(spec, SourceSpec::Website { .. }) => {
                    let _ = std::fs::remove_dir_all(&tempdir);
                    bail!(
                        "the Limen website is not answering: {name} {version} was not fetched; try again later"
                    );
                }
                None => {
                    // GitHub, then — for this same version. It may lag behind
                    // the website, and an older release in place of the one
                    // that was listed is not what was asked for: for an
                    // update it would be a downgrade.
                    let _ = std::fs::remove_dir_all(&tempdir);
                    let on_github = self.github_pin(&spec)?;
                    if let Pin::Release(tag) = &on_github
                        && tag_version(tag) != version
                    {
                        bail!(
                            "the website stopped answering, and GitHub does not have {name} {version} \
                             (its latest is {tag}): try again later"
                        );
                    }
                    pin = on_github;
                }
            }
        }
        // A release is asked for by its tag from here on, so the source, the
        // statement's signature and a native library all come from it.
        let spec = match (&pin, spec) {
            (Pin::Release(tag), SourceSpec::Git { repo, .. }) => SourceSpec::Git { repo, version: Some(tag.clone()) },
            (_, spec) => spec,
        };
        let meta = match &from_website {
            Some(fetched) => fetched.meta.clone(),
            None => spec.fetch(&tempdir).with_context(|| format!("fetching {}", spec.describe()))?,
        };

        let manifest = Manifest::from_dir(&tempdir)
            .with_context(|| format!("reading manifest of {}", spec.describe()))?;
        let name = manifest.module.name.clone();
        let version = manifest.module.version.clone();

        // What the website gave is the module and the version that were
        // asked for, or it is not installed: a signature is over a name and
        // a version, and neither is taken on the website's word.
        if let Pin::Website { name: asked, version: listed } = &pin
            && (&name != asked || &version != listed)
        {
            let _ = std::fs::remove_dir_all(&tempdir);
            bail!("the website gave {name} {version} for {asked} {listed}: not installed");
        }

        // A release carries its own version. One that does not — `v0.2.0`
        // whose manifest says 0.1.9 — is not what its signature was made
        // over, and would install as unsigned. The team's is refused, said
        // plainly; another's is theirs to get right, and is only remarked on.
        if let (Pin::Release(tag), SourceSpec::Git { repo, .. }) = (&pin, &spec)
            && tag_version(tag) != version
        {
            let said = format!("release {tag} of {repo} says version {version} in its limen.toml");
            if crate::source::github_slug(repo).is_some_and(|slug| is_team(&slug)) {
                let _ = std::fs::remove_dir_all(&tempdir);
                bail!("{said}: a broken release, not installed");
            }
            eprintln!("[registry] warning: {said}");
        }
        let note = match &pin {
            Pin::Website { version, .. } => Some(format!("release {version}, from the website")),
            Pin::Release(tag) => Some(format!("release {tag}")),
            Pin::Branch => Some(format!("branch {}, no releases", meta.branch)),
            Pin::AsGiven => None,
        };

        // Relative `path` dependencies resolve against the module's *original*
        // location (a local dir), not its temp copy. A git module's path deps —
        // unusual — fall back to the fetched tree.
        let origin_dir = match &spec {
            SourceSpec::Path { path } => path.clone(),
            SourceSpec::Git { .. } | SourceSpec::Website { .. } => tempdir.clone(),
        };

        if let Some(existing) = acc.get(&name) {
            if existing.version != version {
                eprintln!(
                    "[registry] warning: {name} resolved to v{} and v{version}; keeping v{}",
                    existing.version, existing.version
                );
            }
            let _ = std::fs::remove_dir_all(&tempdir);
            return Ok(());
        }

        // For a native module installed from GitHub, fetch the prebuilt library
        // for this platform so the operator needs no toolchain. If there's no
        // matching release asset, the module still installs as source (and must
        // be built).
        // The files as fetched are what the statement was signed over: checked
        // now, before a native module's library joins them.
        let native = manifest.module.language == Language::Native && manifest.module.abi == Abi::Native;
        let mut signature = match (&from_website, &spec) {
            (Some(fetched), _) => {
                let digest = digest_dir(&tempdir)?;
                let signed = fetched.version.statement_signature();
                Some(crate::signing::check_statement(self.keys(), &name, &version, &digest, signed.as_deref()))
            }
            (None, SourceSpec::Git { repo, version: pinned }) => {
                Some(self.check_fetched(repo, pinned.as_deref(), &name, &version, &tempdir)?)
            }
            (None, SourceSpec::Path { .. } | SourceSpec::Website { .. }) => None,
        };

        if native && let Some(fetched) = &from_website {
            match self.native_from_website(&fetched.version, &manifest.module.entry, &tempdir) {
                Ok((lib, verdict)) => {
                    eprintln!("[registry] {name}: downloaded prebuilt {lib}");
                    signature = signature.map(|source| crate::signing::both(source, verdict));
                }
                Err(e) => eprintln!(
                    "[registry] {name}: no prebuilt library for {}/{} ({e:#}); \
                     installed as source — build it with `cargo build`",
                    std::env::consts::OS,
                    std::env::consts::ARCH
                ),
            }
        } else if native
            && let SourceSpec::Git { repo, version } = &spec {
                match fetch_native_asset(repo, &manifest.module.entry, version.as_deref(), &tempdir, self.keys())
                {
                    Ok((lib, verdict)) => {
                        eprintln!("[registry] {name}: downloaded prebuilt {lib}");
                        // The library is what runs: the module is the team's
                        // only if it is too.
                        signature = signature.map(|source| crate::signing::both(source, verdict));
                    }
                    Err(e) => eprintln!(
                        "[registry] {name}: no prebuilt library for {}/{} ({e}); \
                         installed as source — build it with `cargo build`",
                        std::env::consts::OS,
                        std::env::consts::ARCH
                    ),
                }
            }

        // Record before recursing so a dependency cycle terminates.
        acc.insert(
            name.clone(),
            Resolved {
                version,
                source: spec,
                tempdir: tempdir.clone(),
                branch: meta.branch,
                commit: meta.commit,
                note,
                signature,
                owner: from_website
                    .as_ref()
                    .map(|fetched| match &fetched.version.owner {
                        crate::website::Owner::Workspace { id, slug, .. } => LockOwner::Workspace {
                            id: id.clone(),
                            slug: slug.clone(),
                        },
                        // Nobody else's is fetched: see `fetch_from_website`.
                        _ => LockOwner::Team,
                    }),
            },
        );

        for (dep_name, dep_spec) in &manifest.dependencies {
            let sub = SourceSpec::from_dep(dep_spec, &origin_dir)
                .with_context(|| format!("dependency {dep_name} of {name}"))?;
            self.resolve(sub, None, catalogue, acc)?;
        }
        Ok(())
    }

    /// Fetch a catalogue module's `version` from the website into `dest`.
    ///
    /// `None` when the website cannot be asked: the caller goes to GitHub. An
    /// error is the website's own answer — no such version, too many
    /// requests — and stands.
    fn fetch_from_website(&self, name: &str, version: &str, dest: &Path) -> Result<Option<FromWebsite>> {
        use crate::choice::Tried;
        use crate::website::{self, Wait};
        let found = match crate::choice::ask(|| website::version(name, version, Wait::Yes)) {
            Tried::Website(found) => found,
            Tried::Refused(no) => return Err(anyhow::Error::from(no).context(format!("asking for {name} {version}"))),
            Tried::GitHub { why } => {
                eprintln!("[registry] {name}: from GitHub: {why}");
                return Ok(None);
            }
        };
        if let Some(why) = website::needs_newer_limen(name, &found.owner) {
            bail!("{why}");
        }
        let parent = dest.parent().unwrap_or_else(|| Path::new("."));
        std::fs::create_dir_all(parent).with_context(|| format!("creating {}", parent.display()))?;
        let archive = parent.join(format!(
            ".{}.download.tar.gz",
            dest.file_name().and_then(|s| s.to_str()).unwrap_or("module")
        ));
        match crate::choice::ask(|| website::source(&found, &archive)) {
            Tried::Website(()) => {}
            Tried::Refused(no) => return Err(anyhow::Error::from(no).context(format!("downloading {name} {version}"))),
            Tried::GitHub { why } => {
                eprintln!("[registry] {name}: from GitHub: {why}");
                return Ok(None);
            }
        }
        crate::source::unpack_archive(&archive, dest).with_context(|| format!("unpacking {name} {version}"))?;
        let meta = crate::source::GitMeta {
            // The release, as GitHub's copy of it is recorded.
            branch: format!("v{}", found.version),
            commit: found.commit.chars().take(7).collect(),
        };
        Ok(Some(FromWebsite { version: found, meta }))
    }

    /// Download the library of a native module's `version` for this machine
    /// from the website into the module's `dir`, checked against the
    /// signature beside it — as [`fetch_native_asset`] does from GitHub.
    fn native_from_website(
        &self,
        version: &crate::website::Version,
        entry: &str,
        dir: &Path,
    ) -> Result<(String, limen_sign::Verdict)> {
        let archs = running_arch_aliases();
        let ours: Vec<&crate::website::Asset> = version
            .assets
            .iter()
            .filter(|a| a.os == std::env::consts::OS && archs.contains(&a.arch.as_str()))
            .collect();
        let asset = ours
            .iter()
            .find(|a| is_lib(&a.filename))
            .or_else(|| ours.iter().find(|a| is_archive(&a.filename.to_lowercase())))
            .ok_or_else(|| anyhow::anyhow!("the website has no library for this machine"))?;
        let staged = native_staging(dir);
        crate::website::asset(version, asset, &staged)?;
        place_native(&staged, &asset.filename, entry, dir, asset.file_signature().as_deref(), self.keys())
    }

    fn new_temp(&self) -> Result<PathBuf> {
        let root = self.temp_root();
        std::fs::create_dir_all(&root)
            .with_context(|| format!("creating {}", root.display()))?;
        let id = TEMP_COUNTER.fetch_add(1, Ordering::SeqCst);
        let dir = root.join(format!("fetch-{}-{id}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        Ok(dir)
    }
}

/// Put the fetched module in `from` at `to`: renamed, or — across file
/// systems — copied.
fn place(from: &Path, to: &Path) -> Result<()> {
    if let Some(parent) = to.parent() {
        std::fs::create_dir_all(parent)
            .with_context(|| format!("creating {}", parent.display()))?;
    }
    if std::fs::rename(from, to).is_ok() {
        return Ok(());
    }
    // Not at `to` itself, where a copy cut short would be taken for the
    // module: beside it, then renamed.
    let name = to.file_name().and_then(|n| n.to_str()).unwrap_or("module");
    let beside = to.with_file_name(format!(".{name}.incoming"));
    let _ = std::fs::remove_dir_all(&beside);
    let copied = copy_tree(from, &beside).and_then(|()| Ok(std::fs::rename(&beside, to)?));
    if copied.is_err() {
        let _ = std::fs::remove_dir_all(&beside);
    }
    copied
}

// --------------------------------------------------------------------------- //
// Prebuilt native-library download.
// --------------------------------------------------------------------------- //

/// Whether `repo`'s release `tag` (its latest, with none given) carries a prebuilt library **and** a matching
/// checksum for the running OS/arch/bitness — i.e. a native module that can be
/// installed and verified here. Used to hide incompatible native modules from
/// the manager. Any error (no release, network) → `false`: don't advertise what
/// we can't confirm will run.
pub(crate) fn native_release_ready(repo: &str, tag: Option<&str>) -> bool {
    let slug = github_slug(repo);
    match release_assets(slug, tag) {
        Ok(assets) => assets
            .iter()
            .any(|(n, _)| is_platform_lib(n) && has_checksum(n, &assets)),
        Err(_) => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;

    fn tmp(tag: &str) -> PathBuf {
        let id = TEMP_COUNTER.fetch_add(1, Ordering::SeqCst);
        let dir = std::env::temp_dir().join(format!("limen-reg-{}-{tag}-{id}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn local_module_update_reads_manifest_version() {
        assert_eq!(module_name_from_repo("owner/limen-devices"), "devices");
        assert_eq!(module_name_from_repo("devices"), "devices");

        let root = tmp("modupd");
        let mod_dir = root.join("devices");
        std::fs::create_dir_all(&mod_dir).unwrap();
        std::fs::write(
            mod_dir.join("limen.toml"),
            "[module]\nname = \"devices\"\nversion = \"9.9.9\"\nlanguage = \"native\"\nentry = \"devices\"\n",
        )
        .unwrap();

        assert_eq!(
            local_module_version(&root, "CRC-BARRACUDA/limen-devices").as_deref(),
            Some("9.9.9")
        );
        // Missing module folder → None.
        assert!(local_module_version(&root, "owner/limen-nope").is_none());
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn slug_and_asset_matching() {
        assert_eq!(github_slug("owner/repo"), "owner/repo");
        assert_eq!(github_slug("https://github.com/owner/repo.git"), "owner/repo");

        let lib = native_lib_filename("local_devices");
        assert!(lib.contains("local_devices"));
        assert!(lib.ends_with(std::env::consts::DLL_SUFFIX));

        // Among a realistic asset set, pick the one for this platform's extension.
        let assets = vec![
            ("local_devices-linux-x86_64.so".to_string(), "u1".to_string()),
            ("local_devices-windows-x86_64.dll".to_string(), "u2".to_string()),
            ("local_devices-macos-aarch64.dylib".to_string(), "u3".to_string()),
            ("README.txt".to_string(), "u4".to_string()),
        ];
        let picked = match_platform_asset(&assets).unwrap();
        assert!(picked.0.ends_with(std::env::consts::DLL_SUFFIX));

        // With no raw lib, an archive is chosen as the fallback.
        let only_archives = vec![
            ("local_devices-linux-x86_64.tar.gz".to_string(), "a1".to_string()),
            ("README.txt".to_string(), "a2".to_string()),
        ];
        let picked = match_platform_asset(&only_archives).unwrap();
        assert!(is_archive(&picked.0));

        // A raw lib is preferred over an archive when both are present.
        let mixed = vec![
            (format!("m{}", std::env::consts::DLL_SUFFIX), "lib".to_string()),
            ("m-linux-x86_64.tar.gz".to_string(), "arc".to_string()),
        ];
        assert_eq!(match_platform_asset(&mixed).unwrap().1, "lib");
    }

    #[test]
    fn platform_lib_respects_os_arch_and_bitness() {
        let ext = std::env::consts::DLL_SUFFIX;
        let arch = std::env::consts::ARCH;
        let os = std::env::consts::OS;

        // A lib named for THIS os (via extension) and arch is accepted.
        assert!(is_platform_lib(&format!("mod-{os}-{arch}{ext}")));

        // A different OS is rejected purely by the extension mismatch.
        let foreign_ext = if ext == ".so" { ".dll" } else { ".so" };
        assert!(!is_platform_lib(&format!("mod-{os}-{arch}{foreign_ext}")));

        // A clearly different architecture / bitness is rejected even with the
        // right extension. Pick an arch token that isn't an alias of ours.
        let foreign_arch = if running_arch_aliases().contains(&"x86_64") {
            "aarch64"
        } else {
            "x86_64"
        };
        assert!(!is_platform_lib(&format!("mod-linux-{foreign_arch}{ext}")));

        // 32-bit must never satisfy a 64-bit host (x86 ⊄ x86_64) and vice versa.
        if arch == "x86_64" {
            assert!(!is_platform_lib(&format!("mod-linux-i686{ext}")));
            assert!(!is_platform_lib(&format!("mod-linux-x86{ext}")));
        }

        // No arch token at all → undecidable, so not rejected on that basis.
        assert!(is_platform_lib(&format!("mod{ext}")));
    }

    #[test]
    fn checksum_sibling_required() {
        let ext = std::env::consts::DLL_SUFFIX;
        let lib = format!("mod-linux-{}{ext}", std::env::consts::ARCH);
        let with_sha = vec![
            (lib.clone(), "u1".to_string()),
            (format!("{lib}.sha256"), "u2".to_string()),
        ];
        assert!(has_checksum(&lib, &with_sha));

        // Binary present but no checksum → not verifiable.
        let no_sha = vec![(lib.clone(), "u1".to_string())];
        assert!(!has_checksum(&lib, &no_sha));

        // The extension-stripped form (`mod-….sha256`) is also accepted.
        let stem_sha = vec![
            (lib.clone(), "u1".to_string()),
            (
                format!("mod-linux-{}.sha256", std::env::consts::ARCH),
                "u2".to_string(),
            ),
        ];
        assert!(has_checksum(&lib, &stem_sha));
    }

    #[test]
    fn extracts_lib_from_archive() {
        // A tarball shaped like a module release: <stem>/lib<name>.so inside.
        let base = std::env::temp_dir().join(format!("limen-reg-extract-{}", std::process::id()));
        let stem = base.join("local_devices-linux-x86_64");
        std::fs::create_dir_all(&stem).unwrap();
        let libname = native_lib_filename("local_devices");
        std::fs::write(stem.join(&libname), b"\x7fELF-stub").unwrap();
        std::fs::write(stem.join("README"), b"x").unwrap();
        let archive = base.join("local_devices-linux-x86_64.tar.gz");
        assert!(std::process::Command::new("tar")
            .arg("-czf")
            .arg(&archive)
            .arg("-C")
            .arg(&base)
            .arg("local_devices-linux-x86_64")
            .status()
            .unwrap()
            .success());

        let found = extract_lib(&archive, "local_devices-linux-x86_64.tar.gz", &base).unwrap();
        assert!(is_lib(&found.file_name().unwrap().to_string_lossy()));
        assert_eq!(std::fs::read(&found).unwrap(), b"\x7fELF-stub");
        let _ = std::fs::remove_dir_all(&base);
    }

    fn write_module(dir: &Path, body: &str) {
        std::fs::create_dir_all(dir).unwrap();
        std::fs::write(dir.join("limen.toml"), body).unwrap();
        std::fs::write(dir.join("main.py"), "# stub\n").unwrap();
    }

    #[test]
    fn installs_a_module_and_its_path_dependency() {
        let fixtures = tmp("fix");
        // provider (no deps)
        write_module(
            &fixtures.join("provider"),
            "[module]\nname=\"provider\"\nversion=\"1.0.0\"\nlanguage=\"python\"\nentry=\"main.py\"\n\
             [provides]\ncapabilities=[\"p.cap\"]\n",
        );
        // consumer depends on provider by relative path
        write_module(
            &fixtures.join("consumer"),
            "[module]\nname=\"consumer\"\nversion=\"0.1.0\"\nlanguage=\"python\"\nentry=\"main.py\"\n\
             [requires.capabilities]\n\"p.cap\"=\">=1.0\"\n\
             [dependencies]\nprovider={ path=\"../provider\" }\n",
        );

        let home = tmp("home");
        let reg = Registry::new(&home);
        let report = reg
            .add(fixtures.join("consumer").to_str().unwrap())
            .unwrap();

        // Both modules installed.
        assert_eq!(report.installed.len(), 2);
        assert!(reg.modules_dir().join("provider/limen.toml").is_file());
        assert!(reg.modules_dir().join("consumer/limen.toml").is_file());

        // Lockfile has both, with digests.
        let locked = reg.list().unwrap();
        assert_eq!(locked.len(), 2);
        assert!(locked.iter().all(|e| e.digest().starts_with("sha256:")));

        // No temp dirs left behind.
        assert!(!home.join(".tmp").exists());

        // Remove one and confirm it's gone from disk and lock.
        assert!(reg.remove("provider").unwrap());
        assert!(!reg.modules_dir().join("provider").exists());
        assert_eq!(reg.list().unwrap().len(), 1);

        std::fs::remove_dir_all(&fixtures).ok();
        std::fs::remove_dir_all(&home).ok();
    }
}
