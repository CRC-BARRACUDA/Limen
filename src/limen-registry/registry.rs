//! The [`Registry`]: resolve a dependency graph, install it, and maintain the
//! lockfile.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Mutex;

use anyhow::{bail, Context, Result};
use limen_proto::{Abi, Language, Manifest};

use crate::lockfile::{
    GIT, GITHUB_DIR, Installed, LOCAL_DIR, LockEntry, LockOwner, Lockfile, PATH, TEAM_DIR, WEBSITE,
    hold,
};
use crate::migrate::{module_home, not_to_move, plain_name, version_dir};
use crate::signing::DependencyConflict;
use crate::source::SourceSpec;
use crate::util::{copy_tree, digest_dir};


pub(crate) use crate::release::*;

static TEMP_COUNTER: AtomicU64 = AtomicU64::new(0);

/// Dev-mode override: a local directory of module builds to update from instead
/// of the website. Layout: `<dir>/<name>/` holding the module's `limen.toml` and built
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

/// The version declared in `<dir>/<name>/limen.toml`, for the local update check.
pub(crate) fn local_module_version(dir: &Path, name: &str) -> Option<String> {
    if !plain_name(name) {
        return None;
    }
    let text = std::fs::read_to_string(dir.join(name).join("limen.toml")).ok()?;
    let manifest: Manifest = toml::from_str(&text).ok()?;
    Some(manifest.module.version)
}

/// What an `add`/`update` installed.
#[derive(Debug, Default)]
pub struct InstallReport {
    pub installed: Vec<LockEntry>,
    /// What there is to say of it, a line a module: which release was taken,
    /// that nothing newer is released, that it is not updated any more.
    pub notes: Vec<String>,
    /// The modules an `update` could not bring up to date, each with why:
    /// refused as not signed, not to be had from the website, not fitting
    /// what is here. The others were gone on with; these are as they were.
    pub refused: Vec<(String, anyhow::Error)>,
}

impl InstallReport {
    /// The report, when nothing was refused; else the first refusal, as the
    /// error it was. For one who updates a single module.
    pub fn or_refusal(mut self) -> Result<Self> {
        if self.refused.is_empty() {
            Ok(self)
        } else {
            Err(self.refused.remove(0).1)
        }
    }
}

/// The website answered, and does not give this user the module or the
/// version asked for: in its own words, as they always were.
#[derive(Debug)]
struct NotOffered(String);

impl std::fmt::Display for NotOffered {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for NotOffered {}

/// Whether an error says that the website cannot be asked now: the next
/// request would fare no better.
fn website_away(e: &anyhow::Error) -> bool {
    e.chain().any(|cause| {
        matches!(
            cause.downcast_ref::<crate::website::WebError>(),
            Some(crate::website::WebError::Unavailable(_) | crate::website::WebError::Busy)
        )
    })
}

/// A member's refusal as an error: what the website said to anybody —
/// away, busy, no such thing — stays what it is, to be told by.
fn as_member(no: crate::website::MemberError) -> anyhow::Error {
    match no {
        crate::website::MemberError::Web(no) => anyhow::Error::from(no),
        no => anyhow::Error::from(no),
    }
}

/// What a module of this owner and name goes by: [`LockEntry::id`] of
/// its entry. No owner is the team.
fn goes_by(owner: Option<&str>, name: &str) -> String {
    match owner {
        Some(owner) => format!("{owner}/{name}"),
        None => name.to_string(),
    }
}

/// Which version an install takes.
#[derive(Debug, Clone)]
enum Pin {
    /// A module of the website's, at this version: the one that was asked
    /// for, or the newest the website has. `owner`: the organization whose
    /// it is, by its short name; `None` for the team's.
    Website {
        owner: Option<String>,
        name: String,
        version: String,
    },
    /// A local path: what is there.
    AsGiven,
}

/// The result of verifying one installed module against the lockfile.
#[derive(Debug)]
pub struct VerifyItem {
    pub name: String,
    /// With its owner, `barracuda/sysinfo`: of two modules of one name,
    /// which this is.
    pub full_name: String,
    /// From the website: `update` fetches it again when its files are gone.
    pub from_website: bool,
    /// `tools/` at its root holds files: what the module fetched for
    /// itself. Limen does not check them, and that is said.
    pub fetched_tools: bool,
    /// Not what was installed, and so not loaded here
    /// ([`Registry::not_as_installed`]): `update` fetches it again.
    pub not_loaded: bool,
    pub status: VerifyStatus,
}

#[derive(Debug, PartialEq, Eq)]
pub enum VerifyStatus {
    /// On-disk digest matches the lockfile.
    Ok,
    /// The files changed since install (tamper / local edit).
    Modified { expected: String, actual: String },
    /// Installed from the website, and its folder holds a directory that
    /// was not installed with it — `node_modules/`, `target/`, `.git/`,
    /// `__pycache__/` — named here ([`crate::not_installed`]). Changed, as
    /// much as with a signed file changed: it is not loaded.
    Added { what: String },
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
    /// Published by the Barracuda team, and these are exactly the files they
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
    /// `None`: not asked yet.
    listed: std::cell::RefCell<Option<Vec<crate::website::CatalogueEntry>>>,
}

impl Catalogue {
    /// The catalogue's module called `name`. There is nowhere else to ask:
    /// that the website cannot be asked is an error.
    fn named(&self, name: &str) -> Result<Option<crate::website::CatalogueEntry>> {
        Ok(self.answered()?.into_iter().find(|m| m.name == name))
    }

    /// What the website lists, asked the once. An error is the website's:
    /// it cannot be asked, or says to ask later.
    fn answered(&self) -> Result<Vec<crate::website::CatalogueEntry>> {
        if self.listed.borrow().is_none() {
            let listed = crate::website::team_modules(crate::website::Wait::Yes)?;
            *self.listed.borrow_mut() = Some(listed);
        }
        Ok(self.listed.borrow().clone().unwrap_or_default())
    }
}

/// One fetched-but-not-yet-installed module, held in a temp dir during
/// resolve — under what it will go by ([`LockEntry::id`]): the team's
/// `sysinfo` and an organization's `org1/sysinfo` are two modules, and one
/// install may hold both.
struct Resolved {
    /// Its name, as its manifest has it.
    name: String,
    version: String,
    source: SourceSpec,
    tempdir: PathBuf,
    /// The commit of its sources the version was published from, as the
    /// website gives it. Empty for a local path.
    commit: String,
    /// Which release it was: for the report.
    note: Option<String>,
    /// What its signature says. None: from a local path, not checked.
    signature: Option<limen_sign::Verdict>,
    /// The website gave it, as this owner's: recorded as the website's
    /// module. `None`: from a path.
    owner: Option<LockOwner>,
    /// An organization's module: whose, and with which of its keys.
    organization: Option<OfOrganization>,
    /// What its `[dependencies]` ask of other modules.
    needs: Vec<Need>,
    /// The module it is fetched for, when it is as a dependency.
    wanted_by: Option<Need>,
    /// A private version of the current workspace: it runs there, and
    /// nowhere else.
    private: bool,
}

/// An organization the user agreed to, for a list: with the keys confirmed
/// and the modules of it that are installed.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct AgreedOrganization {
    /// The workspace's id: what it is taken back by.
    pub id: String,
    pub organization: crate::Organization,
    /// Its installed modules, by full name.
    pub modules: Vec<String>,
}

/// What the settings show of organizations.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct OrganizationsShown {
    /// Those agreed to, by short name.
    pub agreed: Vec<AgreedOrganization>,
    /// Installed modules of organizations that are not agreed to — the
    /// agreement was taken back: they stay, and are not updated. By full
    /// name.
    pub taken_back: Vec<String>,
}

/// What an organization's module was checked against: the organization,
/// its list of keys as the website has it now, and the one that signed.
struct OfOrganization {
    id: String,
    slug: String,
    name: String,
    list: crate::website::KeyList,
    /// The signing key's fingerprint.
    signed_by: String,
}

/// An organization the user said yes to in this install, to be put on
/// record: with the keys newly confirmed, each by fingerprint and user id.
struct Agreed {
    id: String,
    slug: String,
    name: String,
    keys: Vec<(String, String)>,
}

/// One module's requirement of another: `by` needs `on`, at a version
/// `requirement` allows. Each is named by what it goes by: the team's by
/// its name, an organization's by owner and name (`org1/sysinfo`).
#[derive(Debug, Clone)]
struct Need {
    by: String,
    by_version: String,
    on: String,
    requirement: String,
}

impl Need {
    /// "panel 1.0.0 needs crowdstrike >=0.2".
    fn said(&self) -> String {
        format!(
            "{} {} needs {} {}",
            self.by, self.by_version, self.on, self.requirement
        )
    }

    /// Whether `version` is one it allows. A version that cannot be read is
    /// not: nothing is taken for fitting on a guess.
    fn allows(&self, version: &str) -> bool {
        limen_proto::version_satisfies(&self.requirement, version).unwrap_or(false)
    }
}

/// What is installed, as an install finds it: what runs under each name,
/// and what those modules need of each other.
pub(crate) struct Here {
    /// The workspace whose versions are the ones that run, by its id.
    workspace: Option<String>,
    lock: Lockfile,
    /// What the modules that run here need: each by the version of this
    /// workspace, of a module that has one.
    needs: Vec<Need>,
    /// What the versions that run elsewhere and not here need: in another
    /// workspace (`Some`, its id), or with none. They have no say in what
    /// is installed for this workspace alone. They have one in a version
    /// that is the same everywhere, which is theirs too.
    elsewhere: Vec<(Option<String>, Need)>,
    /// The user's own modules that are on no record — put into `local/` by
    /// hand — by the name in their manifest: the version, and the
    /// directory's name. They run, and before any other of the name.
    by_hand: BTreeMap<String, (String, String)>,
    /// The copies in the directories given with `--modules-dir`, and in
    /// those of the settings: by name, the version and where it is.
    given: BTreeMap<String, (String, String)>,
    settings: BTreeMap<String, (String, String)>,
}

/// Whose the module that runs under a name is.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Whose {
    /// The user's own, in `local/`.
    Own,
    /// The team's: from the website, or from the team's repository by an
    /// older Limen.
    Team,
    /// Somebody else's, left by an older Limen.
    Other,
}

/// What runs under a name, as a dependency finds it.
struct Runs {
    version: String,
    whose: Whose,
    /// `local/helper`, `github/helper`: what it is removed by.
    full_name: String,
    /// Where it came from, to be shown.
    origin: String,
    /// In a directory that is not Limen's own — `--modules-dir`, the
    /// settings' `module_dirs` — which no command of Limen's removes.
    outside: bool,
}

/// Directories outside Limen's folder whose modules run in place of ones
/// Limen has: those given with `--modules-dir`, which come before every
/// other copy, and the settings' `module_dirs`, which come before what
/// Limen installed and after the user's own in `local/`.
static OTHER_COPIES: std::sync::RwLock<(Vec<PathBuf>, Vec<PathBuf>)> =
    std::sync::RwLock::new((Vec::new(), Vec::new()));

/// Say which directories outside Limen's folder are searched for modules
/// before what Limen installed: `given` with `--modules-dir`, `settings`
/// from `module_dirs`. A dependency is checked against the copy that runs,
/// and a copy in one of these runs in place of an installed module.
pub fn set_other_copies(given: Vec<PathBuf>, settings: Vec<PathBuf>) {
    if let Ok(mut held) = OTHER_COPIES.write() {
        *held = (given, settings);
    }
}

/// The modules in `roots`, by name: the first of a name, with its version
/// and where it is. A root is a module, or a directory of them.
fn copies_in(roots: &[PathBuf]) -> BTreeMap<String, (String, String)> {
    let mut found = BTreeMap::new();
    for root in roots {
        let mut dirs = if root.join("limen.toml").is_file() {
            vec![root.clone()]
        } else {
            std::fs::read_dir(root)
                .into_iter()
                .flatten()
                .flatten()
                .map(|e| e.path())
                .collect()
        };
        dirs.sort();
        for dir in dirs {
            if let Ok(manifest) = Manifest::from_dir(&dir) {
                found
                    .entry(manifest.module.name)
                    .or_insert((manifest.module.version, dir.display().to_string()));
            }
        }
    }
    found
}

impl Here {
    /// The modules that run here and need the one that goes by `id`.
    pub(crate) fn needed_by(&self, id: &str) -> Vec<String> {
        self.needs
            .iter()
            .filter(|need| need.on == id && need.by != id)
            .map(|need| need.by.clone())
            .collect()
    }

    /// The version here of the module that goes by `id`, if there is one:
    /// what runs under a name, or an organization's as it is on record.
    fn has(&self, id: &str) -> Option<String> {
        if id.contains('/') {
            let entry = self.lock.by_id(id)?;
            return entry
                .active_version(self.workspace.as_deref())
                .map(str::to_string);
        }
        self.running(id).map(|runs| runs.version)
    }

    /// What runs under `name`, if anything does: the user's own copy
    /// first, on record or not, as the loader takes them.
    fn running(&self, name: &str) -> Option<Runs> {
        let here = self.workspace.as_deref();
        let recorded = self
            .lock
            .entry(name)
            .filter(|e| e.active_version(here).is_some());
        let outside = |(version, dir): &(String, String)| Runs {
            version: version.clone(),
            whose: Whose::Own,
            full_name: dir.clone(),
            origin: dir.clone(),
            outside: true,
        };
        // In the order the loader goes by: a directory named on the
        // command line, the user's own in `local/`, a directory of the
        // settings, what Limen installed.
        if let Some(copy) = self.given.get(name) {
            return Some(outside(copy));
        }
        if let Some(copy) = self.settings.get(name)
            && !self.by_hand.contains_key(name)
            && recorded.is_none_or(|e| e.source != PATH)
        {
            return Some(outside(copy));
        }
        if let Some((version, dir)) = self.by_hand.get(name)
            && recorded.is_none_or(|e| e.source != PATH)
        {
            return Some(Runs {
                version: version.clone(),
                whose: Whose::Own,
                full_name: format!("{LOCAL_DIR}/{dir}"),
                origin: format!("{LOCAL_DIR}/{dir}, put there by hand"),
                outside: false,
            });
        }
        let entry = recorded?;
        let whose = match entry.source.as_str() {
            PATH => Whose::Own,
            WEBSITE if entry.owner == Some(LockOwner::Team) => Whose::Team,
            GIT if crate::release::is_team_repo(&entry.repo) => Whose::Team,
            _ => Whose::Other,
        };
        Some(Runs {
            version: entry.version_in(here).to_string(),
            whose,
            full_name: entry.full_name(),
            origin: entry.origin(),
            outside: false,
        })
    }
}

/// The module `[dependencies]` of a manifest, as needs of the module —
/// which goes by `by`: the team's by name, another owner's by owner and
/// name. A line that cannot be read is no need — it is for whoever
/// installs that module to refuse.
fn needs_of(manifest: &Manifest, by: &str) -> Vec<Need> {
    manifest
        .dependencies
        .iter()
        .filter_map(|(key, spec)| {
            match limen_proto::dependency("dependencies", key, spec).ok()? {
                limen_proto::Dependency::Module {
                    owner,
                    name,
                    requirement,
                } => Some(Need {
                    by: by.to_string(),
                    by_version: manifest.module.version.clone(),
                    on: goes_by(owner.as_deref(), &name),
                    requirement,
                }),
                _ => None,
            }
        })
        .collect()
}

impl Resolved {
    /// What the lockfile's `source` will say of it.
    fn kind(&self) -> &'static str {
        match &self.owner {
            Some(_) => WEBSITE,
            None => PATH,
        }
    }

    /// Whose directory in `modules/` it goes to — what
    /// [`LockEntry::owner_dir`] will say of its entry.
    fn owner_dir(&self) -> String {
        match &self.owner {
            None => LOCAL_DIR.to_string(),
            Some(LockOwner::Workspace { slug, .. }) if !slug.is_empty() => slug.clone(),
            Some(_) => TEAM_DIR.to_string(),
        }
    }

    /// What it will go by once installed, called `name` —
    /// [`LockEntry::id`] of its entry: an organization's by owner and
    /// name, any other by the name alone.
    fn id(&self, name: &str) -> String {
        match self.owner_dir().as_str() {
            LOCAL_DIR | TEAM_DIR | GITHUB_DIR => name.to_string(),
            owner => format!("{owner}/{name}"),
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

/// What an update of an installed module would be.
enum Newer {
    /// This, at this revision.
    To(SourceSpec, Pin),
    /// Nothing newer is published.
    Nothing,
    /// The website's catalogue does not have the module.
    NotListed,
    /// A newer version is, and it needs another Limen than this one: why.
    NotForThisLimen(String),
}

fn conflict(message: String) -> anyhow::Error {
    DependencyConflict { message }.into()
}

/// An error for a module that needs another Limen than this one: it is not
/// installed, and it is said which Limen it needs.
fn not_for_this_limen(name: &str, version: &str, limen: Option<&str>) -> Result<()> {
    match limen_proto::needs_another_limen(limen) {
        Some(why) => bail!("{name} {version} {why}. It was not installed; update Limen first"),
        None => Ok(()),
    }
}

/// A module as the website gave it: unpacked, with what the website says of
/// the version — its signatures and its libraries.
struct FromWebsite {
    version: crate::website::Version,
    /// Asked for as a member of the current workspace, and not as anybody
    /// asks.
    as_member: bool,
}

impl FromWebsite {
    /// An organization's version that anybody may be shown. One its
    /// members alone are shown is said to be `private`, and to a member
    /// only: said to anybody, it is not believed.
    fn public_of_an_organization(&self) -> bool {
        !self.version.owner.is_team() && !self.private_here()
    }

    /// An organization's version that the members of the current
    /// workspace alone are shown.
    fn private_here(&self) -> bool {
        !self.version.owner.is_team() && self.as_member && self.version.visibility == "private"
    }
}

pub struct Registry {
    home: PathBuf,
    /// The keys to check against, when not the team's (tests).
    keys: Option<std::sync::Arc<limen_sign::Keyring>>,
    /// Who is signed in, when somebody is: a workspace with no public
    /// module shows its keys to its members only.
    who: Option<std::sync::Arc<dyn crate::website::SignedIn + Send + Sync>>,
    /// The workspace this registry works in, by its id, when it works in
    /// one: an organization's module is then asked for as a member of it
    /// (`who`), and is what that workspace is shown.
    workspace: Option<String>,
    /// What the user said yes to, for this install.
    agreed: Vec<crate::signing::Agreement>,
    /// The workspace refused this user — [`REFUSED_NO_ACCESS`],
    /// [`REFUSED_SIGNED_OUT`] — and nothing more is asked as its member:
    /// see [`Registry::refusal`].
    refused: std::sync::atomic::AtomicU8,
    /// A version being fetched again in place of files that are not the
    /// ones installed ([`Registry::repair`]): what the module goes by,
    /// the version, and the digest on record. What is fetched is put in
    /// place only when it is those files.
    must_be: std::sync::Mutex<Option<(String, String, String)>>,
    /// This registry's own directory under `.tmp`: see [`Registry::temp_root`].
    temp: String,
}

const REFUSED_NO_ACCESS: u8 = 1;
const REFUSED_SIGNED_OUT: u8 = 2;
/// The workspace refused the API key Limen asks with.
const REFUSED_KEY: u8 = 3;

impl Registry {
    pub fn new(home: impl Into<PathBuf>) -> Self {
        let temp = format!(
            "{}-{}",
            std::process::id(),
            TEMP_COUNTER.fetch_add(1, Ordering::SeqCst)
        );
        Self {
            home: home.into(),
            keys: None,
            who: None,
            workspace: None,
            agreed: Vec::new(),
            refused: Default::default(),
            must_be: Default::default(),
            temp,
        }
    }

    /// Ask the website as this user where it shows a thing to members
    /// only: the signing keys of a workspace with no public module.
    pub fn signed_in(
        mut self,
        who: std::sync::Arc<dyn crate::website::SignedIn + Send + Sync>,
    ) -> Self {
        self.who = Some(who);
        self
    }

    /// Work in the workspace with this id, as `who`: organizations'
    /// modules are installed and updated from what its members are shown —
    /// its private versions among them. The team's modules are asked for
    /// as anybody asks, with no sign-in.
    pub fn in_workspace(
        self,
        id: &str,
        who: std::sync::Arc<dyn crate::website::SignedIn + Send + Sync>,
    ) -> Self {
        let mut this = self.of_workspace(id);
        this.who = Some(who);
        this
    }

    /// Go by the versions of the workspace with this id: of each module,
    /// the version recorded for it there — and of one with none recorded,
    /// the version that is the same everywhere. Nobody is asked anything
    /// by this: signed out, the workspace's versions are what they were.
    pub fn of_workspace(mut self, id: &str) -> Self {
        self.workspace = Some(id.to_string());
        self
    }

    /// Limen's home, which this registry is of.
    pub(crate) fn home(&self) -> &Path {
        &self.home
    }

    /// Who is signed in, to ask the website as.
    pub(crate) fn who(&self) -> Option<&dyn crate::website::SignedIn> {
        match &self.who {
            Some(who) => Some(who.as_ref()),
            None => None,
        }
    }

    /// The workspace this registry goes by, by its id.
    pub fn workspace(&self) -> Option<&str> {
        self.workspace.as_deref()
    }

    /// What is on the disk of the version of `entry` that runs here: in
    /// the workspace this registry goes by, or with none.
    pub fn runs(&self, entry: &LockEntry) -> Option<Installed> {
        entry.runs_in(self.workspace()).cloned()
    }

    /// What is known of a revocation of the version of `entry` that runs
    /// here, kept by the user or not; `None` when it was not revoked, and
    /// when nothing of the module runs here. Read from the disk.
    pub fn revoked(&self, entry: &LockEntry) -> Option<crate::Revoked> {
        let version = entry.active_version(self.workspace())?;
        crate::Revocations::load(&self.home)
            .ok()?
            .of(&entry.id(), version)
            .cloned()
    }

    /// The same, when it keeps the module from being loaded here: it is
    /// installed, not loaded.
    pub fn stopped(&self, entry: &LockEntry) -> Option<crate::Revoked> {
        self.revoked(entry).filter(|revoked| revoked.stops())
    }

    /// The workspace this registry works in, to ask the website as one of
    /// its members.
    fn member(&self) -> Option<crate::website::Member<'_>> {
        // Signed out there is nobody to ask as: what is asked is asked as
        // anybody asks, and the workspace's own versions stay as they are.
        let who = self.who.as_deref().filter(|who| who.signed_in())?;
        // And refused there, the same: the public part is unaffected.
        if self.refused().is_some() {
            return None;
        }
        Some(crate::website::Member {
            workspace: self.workspace.as_deref()?,
            who,
        })
    }

    /// Whether `no` is the workspace refusing this user — they are no
    /// longer a member of it, or the sign-in is not taken. From then on
    /// this registry asks as anybody asks ([`Registry::member`] is
    /// `None`): what is public is installed and updated as it is for
    /// somebody signed out, and the workspace's own versions stay as they
    /// are. An outage is not this.
    fn refusal(&self, no: &crate::website::MemberError) -> bool {
        use crate::website::MemberError::{AccessEnded, KeyRefused, NotSignedIn, SignedOut};
        let which = match no {
            AccessEnded => REFUSED_NO_ACCESS,
            NotSignedIn(_) | SignedOut => REFUSED_SIGNED_OUT,
            KeyRefused => REFUSED_KEY,
            _ => return false,
        };
        self.refused.store(which, Ordering::SeqCst);
        true
    }

    /// A refusal lasts for the one install or update it was heard in: the
    /// next asks the workspace again — the user may be a member again.
    fn asks_anew(&self) {
        self.refused.store(0, Ordering::SeqCst);
    }

    /// Why nothing is asked as a member of the workspace any more, when
    /// it refused ([`Registry::refusal`]).
    fn refused(&self) -> Option<crate::NotUpdated> {
        match self.refused.load(Ordering::SeqCst) {
            REFUSED_NO_ACCESS => Some(crate::NotUpdated::NoAccess),
            REFUSED_SIGNED_OUT => Some(crate::NotUpdated::SignedOut),
            REFUSED_KEY => Some(crate::NotUpdated::KeyRefused),
            _ => None,
        }
    }

    /// A version of an organization's module: what the current workspace
    /// is shown of it, or — with no workspace — what anybody is.
    fn version_of(
        &self,
        owner: &str,
        name: &str,
        version: &str,
    ) -> Result<crate::website::Version> {
        use crate::website::{self, MemberError, Wait, WebError};
        let full = format!("{owner}/{name}");
        let asked = match self.member() {
            Some(member) => website::version_in(&member, owner, name, version),
            None => website::version(owner, name, version, Wait::Yes).map_err(MemberError::Web),
        };
        // The workspace refuses this user: what anybody is shown of it.
        // With nothing public of it, the refusal is what is said.
        let asked = match asked {
            Err(no) if self.refusal(&no) => {
                website::version(owner, name, version, Wait::Yes).map_err(|_| no)
            }
            other => other,
        };
        match asked {
            Ok(found) => Ok(found),
            Err(MemberError::Web(WebError::Missing { code, .. })) => {
                let whom = match self.member() {
                    Some(_) => " for the current workspace",
                    None => "",
                };
                if code == "version_not_found" && version != "latest" {
                    return Err(anyhow::Error::new(NotOffered(format!(
                        "the website has no version {version} of {full}{whom}"
                    ))));
                }
                Err(anyhow::Error::new(NotOffered(format!(
                    "no such module on the website{whom}: {full}"
                ))))
            }
            Err(MemberError::Web(no)) => Err(anyhow::Error::from(no)
                .context(format!("{full} was not installed; try again later"))),
            Err(no) => {
                Err(as_member(no).context(format!("{full} is asked for in the current workspace")))
            }
        }
    }

    /// The installed modules of organizations that the current workspace
    /// is shown a newer version of: what each goes by → that version.
    /// `None` with no workspace, or when the website did not say.
    pub fn workspace_updates(&self) -> Option<std::collections::HashMap<String, String>> {
        self.asks_anew();
        let member = self.member()?;
        let listed = crate::website::catalogue_in(&member);
        // Access to the workspace ended, or it is there: heard here, at
        // the check, and from nothing that did not answer.
        self.heard(&listed);
        let listed = listed.ok()?;
        let lock = Lockfile::load(&self.lock_path()).ok()?;
        let mut updates = std::collections::HashMap::new();
        for entry in &lock.modules {
            let Some(slug) = entry.organization() else {
                continue;
            };
            let theirs = listed
                .iter()
                .find(|m| m.name == entry.name && m.owner.slug() == Some(slug.as_str()));
            // This workspace's own version of it, and the workspace is no
            // longer shown the module, or only an older version than the
            // one installed: taken back. One that was revoked is not
            // this: it is on the lists of those.
            if let Some(id) = self.workspace()
                && let Some(has) = entry.active_in.get(id)
            {
                let shown = theirs.is_some_and(|m| !is_newer(has, &m.version))
                    || self.known_revoked(&entry.id(), has).is_some();
                // Not shown, and what was revoked could not be read: it
                // may be that. Nothing is concluded of it.
                if shown || !self.revocations_unread() {
                    self.heard_shown(&entry.id(), shown);
                }
            }
            // One with no version here is not updated here: it is added.
            if let Some(theirs) = theirs
                && !theirs.owner.is_team()
                && entry.active_version(self.workspace()).is_some()
                && is_newer(&theirs.version, entry.version_in(self.workspace()))
                && limen_proto::needs_another_limen(theirs.limen.as_deref()).is_none()
                && self.known_revoked(&entry.id(), &theirs.version).is_none()
            {
                updates.insert(entry.id(), theirs.version.clone());
            }
        }
        Some(updates)
    }

    /// The installed modules of organizations whose version here is the
    /// one anybody has, and that the catalogue anybody is shown lists a
    /// newer version of: what each goes by → that version. `ask`: ask
    /// the website, without waiting; else the catalogue as it was last
    /// read. `None`: it could not be asked, or was never read.
    ///
    /// A workspace's own version is not among them: that is asked about
    /// as a member ([`Registry::workspace_updates`]).
    pub fn public_updates(&self, ask: bool) -> Option<std::collections::HashMap<String, String>> {
        use crate::website::{self, Wait};
        let listed = match ask {
            true => website::catalogue(Wait::No).ok()?,
            false => Some(website::remembered_catalogue()).filter(|kept| !kept.is_empty())?,
        };
        let lock = Lockfile::load(&self.lock_path()).ok()?;
        let mut updates = std::collections::HashMap::new();
        for entry in &lock.modules {
            let Some(slug) = entry.organization() else {
                continue;
            };
            let own = self
                .workspace()
                .is_some_and(|id| entry.active_in.contains_key(id));
            let Some(has) = entry.active_version(self.workspace()).filter(|_| !own) else {
                continue;
            };
            let theirs = listed.iter().find(|m| {
                m.name == entry.name
                    && m.owner.slug() == Some(slug.as_str())
                    && !m.owner.is_team()
                    && m.visibility != "private"
            });
            if let Some(theirs) = theirs
                && is_newer(&theirs.version, has)
                && limen_proto::needs_another_limen(theirs.limen.as_deref()).is_none()
                && self.known_revoked(&entry.id(), &theirs.version).is_none()
            {
                updates.insert(entry.id(), theirs.version.clone());
            }
        }
        Some(updates)
    }

    /// An organization's module and its versions, as this user is shown
    /// them: in the current workspace, what its members are; with none,
    /// what anybody is — where this Limen installs such a module at all.
    /// `None`: they are not shown it.
    pub(crate) fn shown_of(
        &self,
        owner: &str,
        name: &str,
    ) -> Result<Option<crate::website::Module>> {
        use crate::website::{self, MemberError, Wait, WebError};
        let asked = match self.member() {
            Some(member) => website::module_in(&member, owner, name),
            None => website::module(owner, name, Wait::Yes).map_err(MemberError::Web),
        };
        // Refused in the workspace: what anybody is shown of it.
        let asked = match asked {
            Err(no) if self.refusal(&no) => website::module(owner, name, Wait::Yes).map_err(|_| no),
            other => other,
        };
        match asked {
            Ok(found) => Ok(Some(found)),
            Err(MemberError::Web(WebError::Missing { .. })) => Ok(None),
            Err(no) => Err(as_member(no)),
        }
    }

    /// The user's answer to an [`crate::OrganizationQuestion`]: an install
    /// by this registry takes that organization's module when it is signed
    /// with one of the keys named, and records the agreement once the
    /// module is in place.
    pub fn agreeing(mut self, to: crate::signing::Agreement) -> Self {
        self.agreed.push(to);
        self
    }

    /// The organizations the user agreed to, and what is installed of
    /// organizations they did not — read from this home, nobody is asked.
    pub fn organizations(&self) -> Result<OrganizationsShown> {
        let on_record = crate::Organizations::load(&self.home)?;
        let lock = Lockfile::load(&self.lock_path()).unwrap_or_default();
        let of = |id: &str| -> Vec<String> {
            lock.modules
                .iter()
                .filter(
                    |e| matches!(&e.owner, Some(LockOwner::Workspace { id: its, .. }) if its == id),
                )
                .map(LockEntry::full_name)
                .collect()
        };
        let mut agreed: Vec<AgreedOrganization> = on_record
            .all()
            .map(|(id, organization)| AgreedOrganization {
                id: id.clone(),
                organization: organization.clone(),
                modules: of(id),
            })
            .collect();
        agreed.sort_by(|a, b| a.organization.slug.cmp(&b.organization.slug));
        let taken_back = lock
            .modules
            .iter()
            .filter(|e| {
                matches!(&e.owner, Some(LockOwner::Workspace { id, .. }) if on_record.get(id).is_none())
            })
            .map(LockEntry::full_name)
            .collect();
        Ok(OrganizationsShown { agreed, taken_back })
    }

    /// Whether `entry` is an organization's module whose organization the
    /// user does not agree to (any more): it stays installed, and no
    /// version of it is taken until they agree again.
    pub fn taken_back(&self, entry: &LockEntry) -> bool {
        let Some(LockOwner::Workspace { id, .. }) = &entry.owner else {
            return false;
        };
        crate::Organizations::load(&self.home).is_ok_and(|on_record| on_record.get(id).is_none())
    }

    /// Take back the agreement with an organization, named by its short
    /// name or its workspace id: it and every key confirmed for it are
    /// forgotten. Its installed modules are left as they are — they run,
    /// and get no update until the user agrees again, which is asked as
    /// the first time. What was taken back is returned.
    pub fn withdraw(&self, which: &str) -> Result<AgreedOrganization> {
        let shown = self.organizations()?;
        let named: Vec<&AgreedOrganization> = shown
            .agreed
            .iter()
            .filter(|org| org.id == which || org.organization.slug == which)
            .collect();
        let found = match named.as_slice() {
            [] => bail!("{which} is not an organization you agreed to: nothing was changed"),
            [one] => (*one).clone(),
            // A short name that changed hands: two workspaces, one name.
            several => bail!(
                "{which} names {} organizations you agreed to: say which by its id ({})",
                several.len(),
                several
                    .iter()
                    .map(|org| org.id.as_str())
                    .collect::<Vec<_>>()
                    .join(", ")
            ),
        };
        let mut on_record = crate::Organizations::load(&self.home)?;
        on_record.withdraw(&found.id);
        on_record.save(&self.home)?;
        Ok(found)
    }

    /// Install a module by what it is called on the website: a name alone
    /// is the team's, `owner/name` is that owner's. Never a directory —
    /// for the window, where what is asked for is a name on a card.
    pub fn add_named(&self, name: &str) -> Result<InstallReport> {
        match crate::source::full_name(name) {
            Some(_) => self.add(name),
            None => self.add_by_name(name, None),
        }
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

    pub fn modules_dir(&self) -> PathBuf {
        self.home.join("modules")
    }

    pub fn lock_path(&self) -> PathBuf {
        self.home.join("limen.lock")
    }

    /// Where this registry fetches to: a directory of its own under the
    /// home's `.tmp`, named by the process. Another Limen at work in the
    /// same home has another, and neither deletes what is not its own.
    fn temp_root(&self) -> PathBuf {
        self.home.join(".tmp").join(&self.temp)
    }

    /// Delete what this registry fetched, and `.tmp` itself once nothing is
    /// in it. What another Limen left there by being killed goes after a
    /// day: one still at work has touched its directory since.
    fn clear_temp(&self) {
        let _ = std::fs::remove_dir_all(self.temp_root());
        let shared = self.home.join(".tmp");
        let day = std::time::Duration::from_secs(24 * 60 * 60);
        for left in std::fs::read_dir(&shared).into_iter().flatten().flatten() {
            let old = left
                .metadata()
                .and_then(|m| m.modified())
                .ok()
                .and_then(|at| at.elapsed().ok())
                .is_some_and(|age| age > day);
            if old {
                let path = left.path();
                if std::fs::remove_dir_all(&path).is_err() {
                    let _ = std::fs::remove_file(&path);
                }
            }
        }
        // Only if it is empty.
        let _ = std::fs::remove_dir(&shared);
    }

    /// Install a module (and its dependency graph) from a ref: a name of
    /// the website's catalogue — `sysinfo`, `sysinfo@0.2.0` — or a
    /// `file:`/local path, updating the lockfile.
    ///
    /// A directory of the name that is here comes first, and the report
    /// says it did. A repository — `owner/repo`, a URL — is refused: the
    /// error names the catalogue's module that lives there, if the website
    /// knows one.
    pub fn add(&self, reference: &str) -> Result<InstallReport> {
        self.asks_anew();
        // Nothing named, or a version of nothing.
        let reference = reference.trim();
        if reference.is_empty() || reference.starts_with('@') {
            bail!(
                "no module was named. A module of the team's is added by its name \
                 (limen-cli add sysinfo), your own from its directory (limen-cli add ./dir)"
            );
        }
        if let Some((name, version)) = crate::source::catalogue_name(reference) {
            return self.add_by_name(name, version);
        }
        // `a/b` is a full name — an owner and a name on the website, never
        // a repository. `barracuda/sysinfo` is the team's `sysinfo`. Any
        // other owner's module is not installed by this Limen, and that is
        // what is said: not "no such module", and nobody is asked. What
        // names the team's organization on GitHub, as an older Limen took
        // it, is a repository: refused below, with what to do instead.
        if let Some((owner, name, version)) = crate::source::full_name(reference) {
            if owner == TEAM_DIR {
                return self.add_by_name(name, version);
            }
            if crate::website::RESERVED_OWNERS.contains(&owner) {
                bail!(
                    "{owner}/{name} is not a module to install: `{owner}` is no publisher's name"
                );
            }
            if !owner.eq_ignore_ascii_case(crate::release::TEAM_ORG) {
                // In a workspace, what its members are shown; with none,
                // what anybody is. Either way its publisher is asked
                // about before anything of it is installed.
                return self.add_of(owner, name, version);
            }
        }
        let root = match SourceSpec::parse_ref(reference) {
            Ok(root) => root,
            Err(e) => {
                let repo = reference
                    .split_once('@')
                    .map_or(reference, |(repo, _)| repo);
                // Asked without waiting: it is only for the hint.
                let known = crate::website::team_modules(crate::website::Wait::No)
                    .ok()
                    .and_then(|listed| {
                        listed.into_iter().find(|m| {
                            !m.repo.is_empty() && crate::source::same_repository(&m.repo, repo)
                        })
                    });
                return Err(match known {
                    Some(module) => anyhow::anyhow!(
                        "{e}. The module in that repository is {name} in the catalogue: install it by that name",
                        name = module.name
                    ),
                    None => e,
                });
            }
        };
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
        use crate::website::{self, Wait, WebError};
        let asked = version.unwrap_or("latest");
        let found = match website::version(website::TEAM_SLUG, name, asked, Wait::Yes) {
            Ok(found) => found,
            Err(WebError::Missing { code, .. })
                if code == "version_not_found" && version.is_some() =>
            {
                bail!("the catalogue has no version {asked} of {name}")
            }
            Err(WebError::Missing { .. }) => bail!("no such module in the catalogue: {name}"),
            Err(no) => {
                return Err(anyhow::Error::from(no)
                    .context(format!("{name} was not installed; try again later")));
            }
        };
        if let Some(why) = website::not_the_teams(name, &found.owner) {
            bail!("{why}");
        }
        not_for_this_limen(&found.name, &found.version, found.limen.as_deref())?;
        // Asked for by its name alone, it never goes below what is
        // installed: a website that lags — or lies — about what is newest
        // does not take a module back. An older version is installed only
        // when it is asked for as that version.
        if version.is_none()
            && let Some(installed) = Lockfile::load(&self.lock_path())?
                .named(name)
                .find(|m| m.source == WEBSITE && m.owner == Some(LockOwner::Team))
            && is_newer(installed.version_in(self.workspace()), &found.version)
            && !self.missing(installed)
        {
            return Ok(InstallReport {
                installed: Vec::new(),
                refused: Vec::new(),
                notes: vec![format!(
                    "{name}: {} is installed, and the website's newest is {}, which is older: left \
                     as it is. To go back to that version: limen-cli add {name}@{}",
                    installed.version_in(self.workspace()),
                    found.version,
                    found.version
                )],
            });
        }
        // The module is its name: whether it has a repository, and which,
        // is for a link to its sources and nothing else.
        let spec = SourceSpec::Website {
            name: found.name.clone(),
        };
        let pin = Pin::Website {
            owner: None,
            name: found.name,
            version: found.version,
        };
        self.install_from(spec, Some(pin), &Catalogue::default())
    }

    /// Install the module `owner/name` of an organization, at `version` or
    /// at its newest. It is that organization's or it is not installed:
    /// signed by a key on its own list, over the statement that names it —
    /// and only once the user has agreed to that organization and
    /// confirmed that key ([`crate::OrganizationQuestion`]).
    fn add_of(&self, owner: &str, name: &str, version: Option<&str>) -> Result<InstallReport> {
        use crate::website::Owner;
        let found = self.version_of(owner, name, version.unwrap_or("latest"))?;
        // Whose the website says it is, is who it was asked of: the
        // directory it goes to and the statement it is checked over both
        // carry that name.
        if !matches!(&found.owner, Owner::Workspace { slug, .. } if slug == owner) {
            bail!(
                "{owner}/{name} was not installed: the website gave a module of {} for it",
                found.owner
            );
        }
        not_for_this_limen(&found.name, &found.version, found.limen.as_deref())?;
        // Asked for by its name alone, it never goes below the version
        // that runs here — in this workspace: what another workspace runs,
        // newer or older, is that workspace's and is not compared with.
        // An older version is installed only when asked for as that one.
        let here = self.workspace();
        if version.is_none()
            && let Some(installed) = Lockfile::load(&self.lock_path())?.exact(owner, name)
            && installed.active_version(here).is_some()
            && is_newer(installed.version_in(here), &found.version)
            && !self.missing(installed)
        {
            return Ok(InstallReport {
                installed: Vec::new(),
                refused: Vec::new(),
                notes: vec![format!(
                    "{owner}/{name}: {} is installed, and the website's newest is {}, which is \
                     older: left as it is. To go back to that version: limen-cli add \
                     {owner}/{name}@{}",
                    installed.version_in(here),
                    found.version,
                    found.version
                )],
            });
        }
        let spec = SourceSpec::Website {
            name: found.name.clone(),
        };
        let pin = Pin::Website {
            owner: Some(owner.to_string()),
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
            entry.active_version(self.workspace())?,
        ))
    }

    /// The user's own modules that are on no record: directories put into
    /// `local/` by hand, each with its manifest, by directory. One whose
    /// manifest cannot be read is not here, nor a second of one name.
    fn put_by_hand(&self, lock: &Lockfile) -> Vec<(String, Manifest)> {
        let local = self.modules_dir().join(LOCAL_DIR);
        let mut dirs: Vec<PathBuf> = std::fs::read_dir(&local)
            .into_iter()
            .flatten()
            .flatten()
            .map(|e| e.path())
            .filter(|dir| dir.is_dir())
            .collect();
        dirs.sort();
        let mut found: Vec<(String, Manifest)> = Vec::new();
        for dir in dirs {
            let (Some(dir_name), Ok(manifest)) = (
                dir.file_name().and_then(|n| n.to_str()),
                Manifest::from_dir(&dir),
            ) else {
                continue;
            };
            let name = &manifest.module.name;
            if lock.named(name).any(|m| m.owner_dir() == LOCAL_DIR)
                || found.iter().any(|(_, other)| &other.module.name == name)
            {
                continue;
            }
            found.push((dir_name.to_string(), manifest));
        }
        found
    }

    /// The user's own modules that are in `local/` and on no record — put
    /// there by hand, not by `add` — as directory, name and version. They
    /// run as the others do.
    pub fn by_hand(&self) -> Result<Vec<(String, String, String)>> {
        let lock = Lockfile::load(&self.lock_path())?;
        Ok(self
            .put_by_hand(&lock)
            .into_iter()
            .map(|(dir, manifest)| (dir, manifest.module.name, manifest.module.version))
            .collect())
    }

    /// Whether the module on record is not on the disk: no directory of the
    /// version that runs, or none with a manifest in it.
    pub fn missing(&self, entry: &LockEntry) -> bool {
        !self
            .dir_of(entry)
            .is_some_and(|dir| dir.join("limen.toml").is_file())
    }

    /// The lockfile, to be changed: with the lock taken, and read after it
    /// was. Refused while the modules are still laid out as Limen 0.36.0
    /// left them — the move comes first.
    pub(crate) fn lock_to_change(&self) -> Result<(crate::lockfile::Held, Lockfile)> {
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
                 moved first, which could not be done: Limen's folder is read-only, or belongs \
                 to another user. Start Limen as one who can write to it. Nothing was changed"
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
        let mut updates =
            crate::release::updates_and(installed, true, |listed| match self.convert(listed) {
                Ok(names) => converted = names,
                Err(e) => limen_proto::say!(
                    "[registry] the entries of the team's modules were not updated: {e:#}"
                ),
            })?;
        // A version known to be revoked is not offered as an update.
        updates.retain(|name, version| self.known_revoked(name, version).is_none());
        Some((updates, converted))
    }

    /// The version of the module `id` that was a workspace's own is
    /// anybody's from now on ([`LockEntry::made_public`]). Whether the
    /// record changed.
    fn made_public(&self, id: &str, version: &str) -> Result<bool> {
        let (_held, mut lock) = self.lock_to_change()?;
        let Some(entry) = lock.modules.iter_mut().find(|m| m.id() == id) else {
            return Ok(false);
        };
        if !entry.made_public(version) {
            return Ok(false);
        }
        lock.save(&self.lock_path())?;
        Ok(true)
    }

    /// Why the module of `entry`, installed from the website, is not what
    /// was installed, where Limen works now ([`crate::not_as_installed`]).
    /// `None`: it is — or it is not the website's, or nothing of it runs
    /// here, or its files are gone.
    pub fn not_as_installed(&self, entry: &LockEntry) -> Option<crate::NotAsInstalled> {
        if entry.source != WEBSITE {
            return None;
        }
        let runs = entry.runs_in(self.workspace())?;
        crate::not_as_recorded(&self.dir_of(entry)?, runs)
    }

    /// Fetch again the version of `entry` that runs here, in place of
    /// files that are not the ones installed (`why`), and put it where
    /// they were: the same version, its signature checked as at any
    /// install, and its files the ones on record — by their digest — or
    /// nothing is replaced. What the module fetched for itself (`tools/`
    /// at its root) is kept; what it keeps outside its folder is not
    /// touched.
    ///
    /// Not a revoked version, and not one this user is not given now: the
    /// website decides the second, and the error says which it was.
    fn repair(
        &self,
        entry: &LockEntry,
        why: &crate::NotAsInstalled,
        catalogue: &Catalogue,
    ) -> Result<InstallReport> {
        let full = entry.full_name();
        let id = entry.id();
        let version = entry.version_in(self.workspace()).to_string();
        let not_done = "It stays as it is, and is not loaded";
        if let Some(revoked) = self.revoked(entry) {
            bail!(
                "{id} {version} is not fetched again: {}, and {why}. {not_done}. Answer about \
                 the revoked version first: limen-cli update {id} --revoked \
                 keep|remove|rollback|wait",
                revoked.why(),
                why = why.said()
            );
        }
        let private = self
            .workspace()
            .is_some_and(|here| entry.active_in.contains_key(here));
        if private && !self.who().is_some_and(|who| who.signed_in()) {
            bail!(
                "{id} {version} is not fetched again: it is the workspace's own, and nobody is \
                 signed in. {not_done}"
            );
        }
        let on_record = entry
            .runs_in(self.workspace())
            .map(|i| i.digest.clone())
            .unwrap_or_default();
        let dir = self.dir_of(entry);
        // What the module fetched for itself is set aside, and put back
        // into whichever folder is there in the end.
        let tools = dir.as_ref().map(|dir| dir.join("tools")).filter(|tools| {
            tools
                .symlink_metadata()
                .is_ok_and(|meta| meta.file_type().is_dir())
        });
        // Beside what is fetched, and not in it: that is cleared whatever
        // happens.
        let shared = self.home.join(".tmp");
        let aside = shared.join(format!("{}-tools", self.temp));
        if let Some(tools) = &tools {
            let _ = std::fs::remove_dir_all(&aside);
            std::fs::create_dir_all(&aside)?;
            // Where it goes back to, said first: a Limen that is killed
            // from here on leaves it to be put back by the next one
            // ([`crate::clear_leftovers`]).
            let inside = tools.strip_prefix(self.modules_dir()).unwrap_or(tools);
            std::fs::write(
                aside.join(crate::leftovers::WHERE),
                inside.to_string_lossy().as_bytes(),
            )?;
            std::fs::rename(tools, aside.join("tools"))
                .with_context(|| format!("setting {} aside", tools.display()))?;
        }
        let pin = Pin::Website {
            owner: entry.organization(),
            name: entry.name.clone(),
            version: version.clone(),
        };
        let spec = SourceSpec::Website {
            name: entry.name.clone(),
        };
        if let Ok(mut must_be) = self.must_be.lock() {
            *must_be = Some((id.clone(), version.clone(), on_record));
        }
        let done = self.install_from(spec, Some(pin), catalogue);
        if let Ok(mut must_be) = self.must_be.lock() {
            *must_be = None;
        }
        if let Some(tools) = &tools {
            let back = std::fs::rename(aside.join("tools"), tools);
            if back.is_ok() {
                let _ = std::fs::remove_dir_all(&aside);
            }
            let _ = std::fs::remove_dir(&shared);
            back.with_context(|| format!("putting {} back", tools.display()))?;
        }
        use crate::website::{MemberError, WebError};
        let mut report = done.map_err(|e| {
            let said = match (
                e.downcast_ref::<MemberError>(),
                crate::website::website_error(&e),
            ) {
                (Some(MemberError::AccessEnded), _) => {
                    "you no longer have access to the workspace it came through".to_string()
                }
                (Some(MemberError::SignedOut | MemberError::NotSignedIn(_)), _) => {
                    "nobody is signed in".to_string()
                }
                (Some(MemberError::KeyRefused), _) => {
                    "the website refused the API key in LIMEN_TOKEN".to_string()
                }
                (_, Some(WebError::Missing { .. })) => {
                    "the website no longer gives you this version".to_string()
                }
                _ if e.chain().any(|cause| cause.is::<NotOffered>()) => {
                    "the website no longer gives you this version".to_string()
                }
                (_, Some(WebError::Unavailable(_) | WebError::Busy)) => {
                    return e.context(format!(
                        "{id} {version} was not fetched again: the website cannot be asked \
                         now. {not_done}"
                    ));
                }
                _ => return e.context(format!("{id} {version} was not fetched again. {not_done}")),
            };
            anyhow::anyhow!("{id} {version} is not fetched again: {said}. {not_done}")
        })?;
        report.notes.insert(
            0,
            format!(
                "{full}: {version} was fetched again and put in place: {}",
                why.said()
            ),
        );
        Ok(report)
    }

    /// Whether a list of revoked versions that speaks of this place could
    /// not be read at the last check ([`crate::Revocations::not_read`]):
    /// the one anybody is shown, or one of the workspace Limen works in.
    fn revocations_unread(&self) -> bool {
        let Ok(record) = crate::Revocations::load(&self.home) else {
            return false;
        };
        record.not_read.iter().any(|from| {
            from == "public"
                || self
                    .workspace()
                    .is_some_and(|id| from.split_once(':').is_some_and(|(_, of)| of == id))
        })
    }

    /// The version of the module `id` as one on record as revoked, and
    /// not undone: it is not installed anew, and not offered as an update.
    /// What the record does not have — a version never installed here —
    /// is not known of.
    pub(crate) fn known_revoked(&self, id: &str, version: &str) -> Option<crate::Revoked> {
        let record = crate::Revocations::load(&self.home).ok()?;
        record
            .of(id, version)
            .filter(|known| !known.undone)
            .cloned()
    }

    /// Why an update does not bring `entry` to the version of `pin`: that
    /// version was revoked. Said, and not an error: nothing failed.
    fn not_offered(&self, entry: &LockEntry, pin: &Pin) -> Option<String> {
        let Pin::Website { version, .. } = pin else {
            return None;
        };
        let revoked = self.known_revoked(&entry.id(), version)?;
        Some(format!(
            "{}: {version} is not installed: {}",
            entry.full_name(),
            revoked.why()
        ))
    }

    /// The newest version is one that was revoked: in its place, the
    /// newest the website offers below it that is not revoked, when that
    /// is newer than the one that runs here. A module rolled back to what
    /// the disk had is brought up to it — and never to the revoked one.
    fn past_revoked(&self, entry: &LockEntry, pin: &Pin) -> Option<Pin> {
        let Pin::Website {
            owner,
            name,
            version,
        } = pin
        else {
            return None;
        };
        let offered = self.earlier_offered(entry, version, crate::website::Wait::Yes)?;
        is_newer(&offered, entry.version_in(self.workspace())).then(|| Pin::Website {
            owner: owner.clone(),
            name: name.clone(),
            version: offered,
        })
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

    /// The directories under `modules/<owner>/<name>/` that hold a version of
    /// `entry` the lockfile does not have. Nothing else in there is named:
    /// only what is a module's directory by its `limen.toml`.
    ///
    /// None at all unless the version that runs is there, whole. A lockfile
    /// that names a version the disk does not have — an old one put back by
    /// hand, without its directories — is no ground to delete by: what is
    /// there may be the only copy of the module.
    fn other_versions(&self, entry: &LockEntry) -> Vec<PathBuf> {
        // The user's own is one directory, and is never cleared.
        if !plain_name(&entry.name) || !plain_name(&entry.owner_dir()) || entry.source == PATH {
            return Vec::new();
        }
        let home = module_home(&self.modules_dir(), entry);
        // Every version that runs somewhere, and at least one.
        let runs = entry.in_use();
        let whole = |v: &&str| plain_name(v) && home.join(v).join("limen.toml").is_file();
        if runs.is_empty() || !runs.iter().all(whole) {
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
        let runs = entry.runs_in(self.workspace());
        // Whoever's it is: with a directory in it that was not installed,
        // it is not what was installed, and is not loaded.
        if entry.source == WEBSITE
            && self
                .dir_of(entry)
                .is_some_and(|dir| crate::not_installed(&dir).is_some())
        {
            return Standing::Modified;
        }
        if entry.owner != Some(LockOwner::Team) || runs.is_none_or(|i| i.signed_by.is_empty()) {
            return Standing::ThirdParty;
        }
        // …and the files are still those.
        match self.dir_of(entry).map(|dir| digest_dir(&dir)) {
            Some(Ok(now)) if runs.is_some_and(|i| i.digest == now) => Standing::Official,
            _ => Standing::Modified,
        }
    }

    /// Recompute each installed module's digest and compare to the lockfile,
    /// detecting tampering or drift.
    pub fn verify(&self) -> Result<Vec<VerifyItem>> {
        let lock = Lockfile::load(&self.lock_path())?;
        let mut items = Vec::with_capacity(lock.modules.len());
        for entry in &lock.modules {
            // The version that runs here. A module with none here — a
            // private one of another workspace — is checked as it runs
            // there: each of its versions that runs somewhere.
            let here: Vec<&str> = match entry.active_version(self.workspace()) {
                Some(version) => vec![version],
                None => entry.in_use(),
            };
            let mut status = match here.is_empty() {
                true => VerifyStatus::Missing,
                false => VerifyStatus::Ok,
            };
            let mut fetched_tools = false;
            for version in here {
                let dir = version_dir(&self.modules_dir(), entry, version);
                fetched_tools |= crate::fetched_tools(&dir);
                // What the website's archive cannot hold, before the
                // files that it did.
                if entry.source == WEBSITE
                    && let Some(what) = crate::not_installed(&dir)
                {
                    status = VerifyStatus::Added { what };
                    break;
                }
                let expected = entry
                    .installed
                    .iter()
                    .find(|i| i.version == version)
                    .map(|i| i.digest.clone())
                    .unwrap_or_default();
                if !dir.exists() {
                    status = VerifyStatus::Missing;
                    break;
                }
                let actual = digest_dir(&dir)?;
                if actual != expected {
                    status = VerifyStatus::Modified { expected, actual };
                    break;
                }
            }
            items.push(VerifyItem {
                name: entry.name.clone(),
                full_name: entry.full_name(),
                from_website: entry.source == WEBSITE,
                fetched_tools,
                not_loaded: self.not_as_installed(entry).is_some(),
                status,
            });
        }
        Ok(items)
    }

    /// Remove a module: delete its files — every version — and drop it from
    /// the lock. `name` is a full name (`barracuda/sysinfo`,
    /// `local/hello`) or a name alone, which is the one module of that name;
    /// with several of them nothing is removed, and they are named.
    pub fn remove(&self, name: &str) -> Result<bool> {
        let (owner, plain) = match name.split_once('/') {
            Some((owner, plain)) => (Some(owner), plain),
            None => (None, name),
        };
        // The name becomes a directory to delete, whole. Only a module's
        // name does: `..` here was Limen's whole folder, an empty name all
        // the modules, a path any directory at all.
        if !plain_name(plain) || owner.is_some_and(|owner| !plain_name(owner)) {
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
        let modules = self.modules_dir();
        // Whose modules of that name there are: on record, and the user's
        // own that is in `local/` without being.
        // A name alone is the team's module or the user's own: never an
        // organization's, which is removed by its full name only.
        let mut found: Vec<String> = lock
            .named(plain)
            .filter(|m| owner.is_some() || m.organization().is_none())
            .map(|m| m.owner_dir())
            .collect();
        if !found.iter().any(|owner| owner == LOCAL_DIR)
            && modules
                .join(LOCAL_DIR)
                .join(plain)
                .symlink_metadata()
                .is_ok()
        {
            found.push(LOCAL_DIR.to_string());
        }
        let which = match owner {
            Some(owner) => found.iter().find(|of| *of == owner).cloned(),
            None if found.len() > 1 => {
                found.sort();
                let all: Vec<String> = found.iter().map(|of| format!("{of}/{plain}")).collect();
                bail!(
                    "there are {} modules called {plain}: {}. Say which, by its full name; nothing was removed",
                    all.len(),
                    all.join(", ")
                );
            }
            None => found.first().cloned(),
        };
        let Some(which) = which else {
            // The user's own, in a directory of another name than its own:
            // it is that directory that is removed, and it is not picked
            // for them by a name that is only inside it.
            if owner.is_none()
                && let Some((dir, _)) = self
                    .put_by_hand(&lock)
                    .into_iter()
                    .find(|(dir, manifest)| manifest.module.name == plain && dir != plain)
            {
                bail!(
                    "{plain} is your own module in {LOCAL_DIR}/{dir}, and is removed by that \
                     name: limen-cli remove {LOCAL_DIR}/{dir}. Nothing was removed"
                );
            }
            // One put directly into `modules/` by hand, and left there, has
            // no entry and goes too. Only what is a module, or a link to
            // one: never the directory of an owner's modules.
            let flat = modules.join(plain);
            let by_hand = owner.is_none()
                && (flat.join("limen.toml").is_file()
                    || flat
                        .symlink_metadata()
                        .is_ok_and(|m| m.file_type().is_symlink()));
            if by_hand {
                std::fs::remove_dir_all(&flat)
                    .with_context(|| format!("removing {}", flat.display()))?;
            }
            // Nothing goes by that name alone, and an organization's module
            // has it: said, not taken for the one that was meant.
            let theirs: Vec<String> = lock.named(plain).map(LockEntry::full_name).collect();
            if owner.is_none() && !by_hand && !theirs.is_empty() {
                bail!(
                    "{plain} alone is the team's module, which is not installed. There is {}: \
                     to remove it, name it in full. Nothing was removed",
                    theirs.join(", ")
                );
            }
            return Ok(by_hand);
        };
        // Its directory, and — one that was never moved — where an older
        // Limen left it.
        let home = modules.join(&which).join(plain);
        let mut dirs = vec![home.clone()];
        let entry = lock.exact(&which, plain).cloned();
        if let Some(entry) = &entry {
            for installed in &entry.installed {
                let dir = version_dir(&modules, entry, &installed.version);
                if !dir.starts_with(&home) && !dirs.contains(&dir) {
                    dirs.push(dir);
                }
            }
        }
        let mut there = false;
        for dir in dirs {
            if dir.symlink_metadata().is_ok() {
                std::fs::remove_dir_all(&dir)
                    .with_context(|| format!("removing {}", dir.display()))?;
                there = true;
            }
        }
        // What that emptied: gone if it is empty, and only then.
        let _ = std::fs::remove_dir(modules.join(plain));
        let _ = std::fs::remove_dir(modules.join(&which));
        if lock.remove(&which, plain) {
            lock.save(&self.lock_path())?;
        }
        Ok(entry.is_some() || there)
    }

    /// Which version an install of `spec` takes when the caller has not
    /// worked it out: the newest the catalogue lists, for the website's
    /// module — a dependency, say.
    fn pin(&self, spec: &SourceSpec, catalogue: &Catalogue) -> Result<Pin> {
        let SourceSpec::Website { name } = spec else {
            return Ok(Pin::AsGiven);
        };
        let Some(listed) = catalogue.named(name)? else {
            bail!("no such module in the catalogue: {name}");
        };
        if let Some(why) = crate::website::not_the_teams(name, &listed.owner) {
            bail!("{why}");
        }
        Ok(Pin::Website {
            owner: None,
            name: listed.name,
            version: listed.version,
        })
    }

    /// What an update of `entry` installs: `None` when there is nothing to.
    ///
    /// The website's module moves to what the catalogue lists, and only
    /// upwards: a version that is not newer than what is installed is left
    /// alone, which is also what keeps an update from ever being a
    /// downgrade. One the catalogue no longer lists has nothing newer. A
    /// local path is read again as it is.
    fn newer(&self, spec: SourceSpec, entry: &LockEntry, catalogue: &Catalogue) -> Result<Newer> {
        let SourceSpec::Website { name } = &spec else {
            return Ok(Newer::To(spec, Pin::AsGiven));
        };
        let Some(listed) = catalogue.named(name)? else {
            return Ok(Newer::NotListed);
        };
        if let Some(why) = crate::website::not_the_teams(name, &listed.owner) {
            bail!("{why}");
        }
        if !is_newer(&listed.version, entry.version_in(self.workspace())) {
            return Ok(Newer::Nothing);
        }
        // Newer, and for another Limen than this: not an update to make.
        if let Some(why) = limen_proto::needs_another_limen(listed.limen.as_deref()) {
            return Ok(Newer::NotForThisLimen(format!(
                "{} {} {why}",
                listed.name, listed.version
            )));
        }
        Ok(Newer::To(
            spec,
            Pin::Website {
                owner: None,
                name: listed.name,
                version: listed.version,
            },
        ))
    }

    /// Bring locked modules (all, or just `name` — a name or a full name) to
    /// their latest release. A module with nothing newer released is left as
    /// it is, and said so in the report's notes — and so is one an older
    /// Limen installed from a repository, which is not updated any more, and
    /// the user's own in `local/`, which is theirs to change.
    ///
    /// A module that cannot be updated — not signed, not to be had, not
    /// fitting — does not stop the others: it is left as it was and named
    /// in the report's `refused`, with why. Once the website cannot be
    /// asked at all, the ones not yet tried are named as that. An error is
    /// only what kept the update from starting.
    pub fn update(&self, name: Option<&str>) -> Result<InstallReport> {
        self.asks_anew();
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
            && !self.convert(&catalogue.answered()?)?.is_empty()
        {
            lock = Lockfile::load(&self.lock_path())?;
        }
        let targets: Vec<&LockEntry> = lock
            .modules
            .iter()
            .filter(|m| name.is_none_or(|n| m.called(n)))
            .collect();
        if targets.is_empty() {
            // A name alone is the team's module: an organization's of that
            // name is not meant by it, and is named here in full.
            let theirs: Vec<String> = name
                .map(|n| lock.named(n).map(LockEntry::full_name).collect())
                .unwrap_or_default();
            if let (Some(n), false) = (name, theirs.is_empty()) {
                bail!(
                    "nothing to update: {n} alone is the team's module, which is not installed. \
                     There is {}: name it in full",
                    theirs.join(", ")
                );
            }
            bail!("nothing to update{}", name.map(|n| format!(" (no module {n})")).unwrap_or_default());
        }

        let mut report = InstallReport::default();
        let mut held: Vec<(String, SourceSpec, Pin)> = Vec::new();
        let mut away = false;
        for entry in targets {
            // Nothing of it runs in this workspace: there is nothing here
            // to bring up to date. It is another workspace's, and stays.
            if entry.active_version(self.workspace()).is_none() {
                if name.is_some() {
                    report.notes.push(format!(
                        "{}: no version of it is installed for this workspace; it is added \
                         with: limen-cli add {}",
                        entry.full_name(),
                        entry.id()
                    ));
                }
                continue;
            }
            if away {
                report.notes.push(format!(
                    "{}: not tried: the website cannot be asked now",
                    entry.full_name()
                ));
                continue;
            }
            // Its files are not the ones installed: it is not loaded, and
            // this is how it is repaired. The same version, fetched again.
            if let Some(why) = self.not_as_installed(entry) {
                match self.repair(entry, &why, &catalogue) {
                    Ok(sub) => {
                        report.installed.extend(sub.installed);
                        report.notes.extend(sub.notes);
                    }
                    Err(e) => {
                        away = website_away(&e);
                        report.refused.push((entry.full_name(), e));
                    }
                }
                continue;
            }
            // An organization's module is not the team's of its name: it is
            // never brought "up to date" from the team's catalogue. It is
            // what the current workspace is shown of it.
            if let Some(slug) = entry.organization() {
                let full = entry.full_name();
                // Access ended — signed out, no longer a member, taken
                // back: it stays and runs, and is not updated. Said, and
                // not a failure: nothing went wrong.
                let stays = |why: crate::NotUpdated| {
                    format!("{full}: {}. It stays as it is, and runs", why.why())
                };
                use crate::NotUpdated::{NoAccess, PublisherGone, SignedOut, Withdrawn};
                let private = self
                    .workspace()
                    .is_some_and(|id| entry.active_in.contains_key(id));
                if private && !self.who().is_some_and(|who| who.signed_in()) {
                    report.notes.push(stays(SignedOut));
                    continue;
                }
                // The workspace already refused, for a module before this
                // one: its own version here is not asked about again.
                if private && let Some(why) = self.refused() {
                    report.notes.push(stays(why));
                    continue;
                }
                // In a workspace, what its members are shown of it — its
                // private versions among them. With none, or signed out,
                // what anybody is: its public versions.
                use crate::website::{MemberError, Wait, WebError};
                let asked = match self.member() {
                    Some(member) => {
                        let asked =
                            crate::website::version_in(&member, &slug, &entry.name, "latest");
                        self.heard(&asked);
                        asked
                    }
                    None => crate::website::version(&slug, &entry.name, "latest", Wait::Yes)
                        .map_err(MemberError::Web),
                };
                // The workspace refuses this user — no longer a member,
                // the sign-in not taken: the public part is unaffected. A
                // version for everybody is updated as it is for somebody
                // signed out; the workspace's own stays, below.
                let asked = match asked {
                    Err(no) if self.refusal(&no) && !private => {
                        crate::website::version(&slug, &entry.name, "latest", Wait::Yes)
                            .map_err(MemberError::Web)
                    }
                    other => other,
                };
                let found = match asked {
                    Ok(found) => found,
                    // Its publisher no longer exists: said as that,
                    // whatever the website has left of the module. The
                    // list of modules says it; it is read once more, for
                    // what it says now.
                    Err(MemberError::Web(WebError::Missing { .. }))
                        if {
                            let _ = crate::website::catalogue(Wait::Yes);
                            self.publisher_gone(entry)
                        } =>
                    {
                        report.notes.push(stays(PublisherGone));
                        continue;
                    }
                    Err(MemberError::Web(WebError::Missing { .. })) => {
                        self.heard_shown(&entry.id(), false);
                        report.notes.push(match self.member() {
                            Some(_) => format!(
                                "{full}: the current workspace is not shown it; it stays as it \
                                 is, and is not updated"
                            ),
                            None => format!(
                                "{full}: the website no longer has it for anybody; it stays as \
                                 it is, and is not updated"
                            ),
                        });
                        continue;
                    }
                    Err(MemberError::AccessEnded) if private => {
                        report.notes.push(stays(NoAccess));
                        continue;
                    }
                    Err(MemberError::NotSignedIn(_) | MemberError::SignedOut) if private => {
                        report.notes.push(stays(SignedOut));
                        continue;
                    }
                    Err(MemberError::KeyRefused) if private => {
                        report.notes.push(stays(crate::NotUpdated::KeyRefused));
                        continue;
                    }
                    Err(no) => {
                        let e = as_member(no);
                        away = website_away(&e);
                        report.refused.push((full, e));
                        continue;
                    }
                };
                let gone = self.missing(entry);
                let has = entry.version_in(self.workspace());
                // The workspace's own version, and it is public now: the
                // same files, for everybody. Nothing is fetched; it stops
                // being the workspace's. Only when the website has it for
                // anybody, asked as anybody — not on a member's word.
                if private
                    && !gone
                    && found.version == has
                    && found.visibility != "private"
                    && crate::website::version(&slug, &entry.name, has, Wait::Yes)
                        .is_ok_and(|public| public.visibility != "private")
                    && self.made_public(&entry.id(), has)?
                {
                    self.heard_shown(&entry.id(), true);
                    report.notes.push(format!(
                        "{full}: {has} is public now: it is the version everywhere, and was \
                         not fetched again"
                    ));
                    continue;
                }
                // The newest it is shown is older than what is installed:
                // that version was taken back. Not so of one that was
                // revoked — that has its own record, and its own words.
                let taken_back = is_newer(has, &found.version) && self.revoked(entry).is_none();
                // Or revoked, and the list that would say so could not
                // be read: neither is concluded, and neither is said.
                if taken_back && self.revocations_unread() {
                    report.notes.push(format!(
                        "{full}: the website no longer offers {has}, and what was revoked could \
                         not be read: nothing is concluded from that. It stays as it is, and runs"
                    ));
                    continue;
                }
                self.heard_shown(&entry.id(), !taken_back);
                if taken_back && !gone {
                    report.notes.push(stays(Withdrawn));
                    continue;
                }
                if !is_newer(&found.version, has) && !gone {
                    // Nothing newer, and there will be none: the website
                    // says of the module that its publisher is gone.
                    let no_more = matches!(
                        found.owner,
                        crate::website::Owner::Workspace { gone: true, .. }
                    );
                    report.notes.push(match no_more {
                        true => stays(PublisherGone),
                        false => format!("{full}: nothing newer released"),
                    });
                    continue;
                }
                if let Some(why) = limen_proto::needs_another_limen(found.limen.as_deref()) {
                    report.notes.push(format!(
                        "{full}: not updated: {} {} {why}. Update Limen first",
                        found.name, found.version
                    ));
                    continue;
                }
                let spec = SourceSpec::Website {
                    name: entry.name.clone(),
                };
                let pin = Pin::Website {
                    owner: Some(slug),
                    name: entry.name.clone(),
                    // Its files are gone and nothing is newer: the version
                    // on record again.
                    version: match is_newer(&found.version, entry.version_in(self.workspace())) {
                        true => found.version,
                        false => entry.version_in(self.workspace()).to_string(),
                    },
                };
                let pin = match self.not_offered(entry, &pin) {
                    None => pin,
                    Some(note) => match self.past_revoked(entry, &pin) {
                        Some(pin) => pin,
                        None => {
                            report.notes.push(note);
                            continue;
                        }
                    },
                };
                match self.install_from(spec, Some(pin), &catalogue) {
                    Ok(sub) => {
                        report.installed.extend(sub.installed);
                        report.notes.extend(sub.notes);
                    }
                    Err(e) => {
                        away = website_away(&e);
                        report.refused.push((full, e));
                    }
                }
                continue;
            }
            // In dev mode a `--update-modules-dir` override installs from a
            // local copy instead.
            if entry.source == PATH {
                report.notes.push(format!(
                    "{}: your own module; it is not updated. To copy {} again: limen-cli add",
                    entry.full_name(),
                    entry.path
                ));
                continue;
            }
            let (spec, pin) = match (update_modules_dir(), SourceSpec::from_lock_latest(entry)) {
                (Some(dir), _) => (
                    SourceSpec::Path {
                        path: dir.join(&entry.name),
                    },
                    Pin::AsGiven,
                ),
                (None, None) => {
                    report.notes.push(format!(
                        "{}: installed from {} by an older Limen; it runs, and is no longer updated",
                        entry.name, entry.repo
                    ));
                    continue;
                }
                (None, Some(spec)) => match self.newer(spec, entry, &catalogue) {
                    Err(e) => {
                        away = website_away(&e);
                        report.refused.push((entry.name.clone(), e));
                        continue;
                    }
                    Ok(Newer::To(spec, pin)) => (spec, pin),
                    // Nothing newer, and its files are gone from the disk:
                    // the version on record is fetched again.
                    Ok(Newer::Nothing | Newer::NotListed)
                        if entry.source == WEBSITE && self.missing(entry) =>
                    {
                        report.notes.push(format!(
                            "{}: its files were missing; {} is fetched again",
                            entry.name,
                            entry.version_in(self.workspace())
                        ));
                        (
                            SourceSpec::Website {
                                name: entry.name.clone(),
                            },
                            Pin::Website {
                                owner: None,
                                name: entry.name.clone(),
                                version: entry.version_in(self.workspace()).to_string(),
                            },
                        )
                    }
                    Ok(Newer::Nothing) => {
                        report.notes.push(format!("{}: nothing newer released", entry.name));
                        continue;
                    }
                    // Not "nothing newer": nobody can say that of a module
                    // the website does not have.
                    Ok(Newer::NotListed) => {
                        report.notes.push(format!(
                            "{}: the website does not list it, for this machine or at all; it \
                             stays as it is, and is not updated",
                            entry.name
                        ));
                        continue;
                    }
                    Ok(Newer::NotForThisLimen(why)) => {
                        report.notes.push(format!(
                            "{}: not updated: {why}. Update Limen first",
                            entry.name
                        ));
                        continue;
                    }
                },
            };
            // Brought up to date already, as what another module needs.
            if report.installed.iter().any(|done| done.name == entry.name) {
                continue;
            }
            let pin = match self.not_offered(entry, &pin) {
                None => pin,
                Some(note) => match self.past_revoked(entry, &pin) {
                    Some(pin) => pin,
                    None => {
                        report.notes.push(note);
                        continue;
                    }
                },
            };
            match self.install_from(spec.clone(), Some(pin.clone()), &catalogue) {
                Ok(sub) => {
                    report.installed.extend(sub.installed);
                    report.notes.extend(sub.notes);
                }
                // It does not go with another module as that one is now:
                // again below, when the others have been updated.
                Err(e) if e.is::<DependencyConflict>() => {
                    held.push((entry.name.clone(), spec, pin));
                }
                // Refused, or not to be had: left as it was, and on with
                // the others.
                Err(e) => {
                    away = website_away(&e);
                    report.refused.push((entry.name.clone(), e));
                }
            }
        }
        for (name, spec, pin) in held {
            if report.installed.iter().any(|done| done.name == name) {
                continue;
            }
            match self.install_from(spec, Some(pin), &catalogue) {
                Ok(sub) => {
                    report.installed.extend(sub.installed);
                    report.notes.extend(sub.notes);
                }
                Err(e) if e.is::<DependencyConflict>() => {
                    report.notes.push(format!("{name}: not updated: {e:#}"));
                }
                Err(e) => report.refused.push((name, e)),
            }
        }
        Ok(report)
    }

    /// Core flow: resolve the graph rooted at `root`, install every module,
    /// digest it, and upsert the lockfile.
    ///
    /// `pin` is the revision of `root` when the caller has already worked it
    /// out (an update has: it asked what is newest to know whether to move).
    fn install_from(&self, root: SourceSpec, pin: Option<Pin>, catalogue: &Catalogue) -> Result<InstallReport> {
        self.install(|here, resolved| self.resolve(root, pin, None, here, catalogue, resolved))
    }

    /// What is installed now, for an install to go by. Read without the
    /// lock: it is what to fetch that is decided by it, and the lockfile is
    /// read again, with the lock held, before anything is put in place.
    pub(crate) fn here(&self) -> Result<Here> {
        let lock = Lockfile::load(&self.lock_path())?;
        let mut needs = Vec::new();
        let mut seen: Vec<String> = Vec::new();
        for listed in &lock.modules {
            // By what it goes by: an organization's module is another
            // module than the team's of its name, with needs of its own.
            let id = listed.id();
            if seen.contains(&id) {
                continue;
            }
            // The one that runs under the name.
            let Some(entry) = lock.by_id(&id) else {
                continue;
            };
            if let Some(dir) = self.dir_of(entry)
                && let Ok(manifest) = Manifest::from_dir(&dir)
            {
                needs.extend(needs_of(&manifest, &id));
            }
            seen.push(id);
        }
        // And the user's own that are on no record: a directory put into
        // `local/` by hand is a module that runs.
        let mut by_hand = BTreeMap::new();
        for (dir_name, manifest) in self.put_by_hand(&lock) {
            needs.extend(needs_of(&manifest, &manifest.module.name));
            by_hand.insert(
                manifest.module.name.clone(),
                (manifest.module.version.clone(), dir_name),
            );
        }
        let (given, settings) = OTHER_COPIES
            .read()
            .map(|held| (copies_in(&held.0), copies_in(&held.1)))
            .unwrap_or_default();
        // And of the versions that run elsewhere: every other workspace
        // that has a version of its own of anything, and no workspace.
        let here = self.workspace();
        let mut places: Vec<Option<&str>> = lock
            .modules
            .iter()
            .flat_map(|m| m.active_in.keys())
            .map(|id| Some(id.as_str()))
            .chain([None])
            .filter(|place| *place != here)
            .collect();
        places.sort();
        places.dedup();
        let mut elsewhere = Vec::new();
        for place in places {
            for entry in &lock.modules {
                let id = entry.id();
                if lock
                    .by_id(&id)
                    .is_none_or(|runs| !std::ptr::eq(runs, entry))
                {
                    continue;
                }
                let Some(version) = entry.active_version(place) else {
                    continue;
                };
                // The same version as here: its needs are known already.
                if entry.active_version(here) == Some(version) {
                    continue;
                }
                let dir = version_dir(&self.modules_dir(), entry, version);
                if let Ok(manifest) = Manifest::from_dir(&dir) {
                    elsewhere.extend(
                        needs_of(&manifest, &id)
                            .into_iter()
                            .map(|need| (place.map(str::to_string), need)),
                    );
                }
            }
        }
        Ok(Here {
            workspace: self.workspace.clone(),
            lock,
            needs,
            elsewhere,
            by_hand,
            given,
            settings,
        })
    }

    /// [`Registry::install_from`], with what is fetched left to `fetch`: it
    /// fills the set of modules to install, each in a temp dir.
    fn install(
        &self,
        fetch: impl FnOnce(&Here, &mut BTreeMap<String, Resolved>) -> Result<()>,
    ) -> Result<InstallReport> {
        let mut resolved: BTreeMap<String, Resolved> = BTreeMap::new();
        let result = self.here().and_then(|here| fetch(&here, &mut resolved));

        // Whatever happens, don't leave temp dirs behind.
        let cleanup = |resolved: &BTreeMap<String, Resolved>| {
            for r in resolved.values() {
                let _ = std::fs::remove_dir_all(&r.tempdir);
            }
            self.clear_temp();
        };
        if let Err(e) = result {
            cleanup(&resolved);
            return Err(e);
        }
        // What was asked for is here already, as it is wanted.
        if resolved.is_empty() {
            cleanup(&resolved);
            return Ok(InstallReport::default());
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
        // root and its dependencies are in this one set.
        //
        // What a module has — its secrets, its approval, its data — is kept
        // under what it goes by ([`LockEntry::id`]). An organization's
        // module goes by its owner and name, so it stands beside the
        // team's of the same name, and beside another organization's: both
        // are installed. Two that would go by one name — the team's, and
        // one an older Limen took from somebody's repository — would share
        // all of it: refused. The user's own copy in `local/` is the
        // exception: it stands beside the installed one, and is the one
        // that runs.
        let modules = self.modules_dir();
        let mut replaced = Vec::new();
        for r in resolved.values() {
            let name = &r.name;
            // The name is a directory's name, made and deleted by it — the
            // manifest's own word, so checked: `..` would be Limen's folder.
            if !plain_name(name) {
                cleanup(&resolved);
                bail!(
                    "a module that calls itself {name:?} cannot be installed: that is not a name a \
                     directory can have here (letters, digits, '.', '-', '_', '+')"
                );
            }
            let local = r.kind() == PATH;
            // The version is a directory's name from here on.
            if !local && !plain_name(&r.version) {
                cleanup(&resolved);
                bail!(
                    "{name} says its version is {:?}, which cannot be a directory's name: not installed",
                    r.version
                );
            }
            let owner = r.owner_dir();
            if !plain_name(&owner) || modules.join(&owner).join("limen.toml").is_file() {
                cleanup(&resolved);
                bail!(
                    "{name} was not installed: {} is a module put there by hand, where the directory \
                     of {owner}'s modules has to be. Move it away first",
                    modules.join(&owner).display()
                );
            }
            let mine = modules.join(LOCAL_DIR).join(name);
            // Only what goes by the same name is in its way.
            let id = r.id(name);
            let installed: Vec<&LockEntry> = lock
                .named(name)
                .filter(|m| m.source != PATH && m.id() == id)
                .collect();
            if local {
                // The copy made last time, as it was made: replaced. One
                // that was edited there since, or was put there by hand, is
                // the user's work and is not written over.
                let unchanged = match lock.exact(LOCAL_DIR, name) {
                    Some(held) => digest_dir(&mine).is_ok_and(|now| now == held.digest()),
                    None => false,
                };
                if mine.symlink_metadata().is_ok() && !unchanged {
                    cleanup(&resolved);
                    bail!(
                        "{LOCAL_DIR}/{name} is there already, and is not the copy Limen made: it was \
                         edited there, or put there by hand. Nothing was replaced. To replace it, \
                         remove it first: limen-cli remove {LOCAL_DIR}/{name}"
                    );
                }
                if let Some(held) = installed.first() {
                    replaced.push(format!(
                        "{name}: this copy ({LOCAL_DIR}/{name}) runs in place of {} from {}",
                        held.full_name(),
                        held.origin()
                    ));
                }
                continue;
            }
            for held in installed {
                let same = match held.source.as_str() {
                    WEBSITE => held.owner == r.owner,
                    // An older Limen's install of the team's module, and the
                    // website's module of that name: one module. Anybody
                    // else's repository under that name is another.
                    GIT => {
                        r.owner == Some(LockOwner::Team) && crate::release::is_team_repo(&held.repo)
                    }
                    _ => false,
                };
                if !same {
                    let taken = crate::signing::NameTaken {
                        name: name.clone(),
                        installed: held.origin(),
                        wanted: r.origin(),
                        full_name: held.full_name(),
                    };
                    cleanup(&resolved);
                    return Err(taken.into());
                }
            }
            if mine.join("limen.toml").is_file() {
                replaced.push(format!(
                    "{name}: installed; your own copy in {LOCAL_DIR}/{name} is the one that runs"
                ));
            }
        }

        // Is all of it the team's? What is not is refused, and nobody is
        // asked: a module of the user's own is added from its directory.
        let verdicts: Vec<_> = resolved
            .values()
            .map(|r| (r.name.clone(), r.version.clone(), r.signature.clone()))
            .collect();
        if let Err(mut e) = crate::signing::admit(&verdicts) {
            // Say where each comes from.
            if let Some(held) = e.downcast_mut::<crate::signing::UnsignedModules>() {
                for r in resolved.values() {
                    let name = &r.name;
                    if let Some(m) = held.modules.iter_mut().find(|m| &m.name == name) {
                        m.repo = r.origin();
                    }
                }
            }
            cleanup(&resolved);
            return Err(e);
        }

        // An organization's module is that organization's by now. Whether
        // the user takes that organization's modules, and trusts the key
        // this one is signed with, is theirs to say — and until they have,
        // nothing is put in place.
        let to_record = match self.agreed_to(&resolved) {
            Ok(to_record) => to_record,
            Err(e) => {
                cleanup(&resolved);
                return Err(e);
            }
        };

        // A version fetched again in place of files that are not the ones
        // installed: only when it is those files. A website that gives
        // other files under the same version repairs nothing.
        let must_be = self.must_be.lock().ok().and_then(|held| held.clone());
        if let Some((id, version, on_record)) = must_be {
            for r in resolved.values() {
                let owner = match &r.owner {
                    Some(LockOwner::Workspace { slug, .. }) => Some(slug.as_str()),
                    _ => None,
                };
                if goes_by(owner, &r.name) != id || r.version != version {
                    continue;
                }
                let fetched = digest_dir(&r.tempdir);
                if fetched.as_ref().ok() != Some(&on_record) {
                    cleanup(&resolved);
                    bail!(
                        "the files the website gives as {id} {version} are not the ones that \
                         were installed: nothing was replaced"
                    );
                }
            }
        }

        let mut lock = lock;
        let mut report = InstallReport { notes: replaced, ..InstallReport::default() };
        if let Err(e) = std::fs::create_dir_all(self.modules_dir()) {
            cleanup(&resolved);
            return Err(e).with_context(|| format!("creating {}", self.modules_dir().display()));
        }

        // What each took the place of, where an older Limen left it.
        let mut leftovers = Vec::new();
        for r in resolved.values() {
            let name = &r.name;
            // The user's own is the one directory `modules/local/<name>/`;
            // anything else a directory of its version under its owner's.
            // What is fetched is whole and checked by now, and is renamed
            // into place: a download that broke left nothing where a module
            // is looked for.
            let owner = r.owner_dir();
            let home = modules.join(&owner).join(name);
            let local = r.kind() == PATH;
            let dest = if local {
                home.clone()
            } else {
                home.join(&r.version)
            };
            if let Some(held) = lock.exact(&owner, name) {
                leftovers.extend(
                    held.installed
                        .iter()
                        .map(|i| version_dir(&modules, held, &i.version))
                        .filter(|dir| !dir.starts_with(&home)),
                );
            }
            // The same version again, or the copy made before: over itself.
            // What is there is moved aside and goes only once the new one
            // is in its place; if that fails it is put back, and what was
            // installed before this module stays on record.
            let placed = replace(&r.tempdir, &dest, &self.temp_root())
                .and_then(|()| digest_dir(&dest))
                .with_context(|| format!("installing {name} into {}", dest.display()));
            let digest = match placed {
                Ok(digest) => digest,
                Err(e) => {
                    let saved = if report.installed.is_empty() {
                        Ok(())
                    } else {
                        lock.save(&self.lock_path())
                    };
                    cleanup(&resolved);
                    saved?;
                    return Err(e);
                }
            };
            let (signed_by, fingerprint) = match &r.signature {
                Some(limen_sign::Verdict::Valid(signer)) => {
                    (signer.name.clone(), signer.fingerprint.clone())
                }
                _ => (String::new(), String::new()),
            };
            let entry = LockEntry {
                name: name.clone(),
                source: r.kind().to_string(),
                repo: String::new(),
                path: if local {
                    r.source.reference()
                } else {
                    String::new()
                },
                active: Some(r.version.clone()),
                owner: r.owner.clone(),
                active_in: BTreeMap::new(),
                // The one version: what stays on record beside it is said
                // below.
                installed: vec![Installed {
                    version: r.version.clone(),
                    digest,
                    signed_by,
                    fingerprint,
                    commit: r.commit.clone(),
                    branch: String::new(),
                    only_in: Vec::new(),
                }],
            };
            // The version it took the place of is kept, for going back to;
            // older ones that run nowhere go — deleted below, last. The
            // user's own is one directory; an older Limen's install was
            // kept otherwise, and nothing of it is carried over.
            //
            // A workspace's private version runs in that workspace, and
            // what runs elsewhere stays; any other is the same everywhere.
            let here = self.workspace.as_deref();
            let entry = match lock.exact(&owner, name) {
                Some(held) if !local && held.source == WEBSITE => {
                    entry.after(Some(held), here, r.private)
                }
                _ if r.private => entry.after(None, here, true),
                _ => entry,
            };
            lock.upsert(entry.clone());
            report.installed.push(entry);
            if let Some(note) = &r.note {
                report.notes.push(format!("{name}: {note}"));
            }
        }

        lock.save(&self.lock_path())?;
        // What the user agreed to, now that what they agreed to is here.
        if !to_record.is_empty() {
            let kept = crate::Organizations::load(&self.home).and_then(|mut on_record| {
                for yes in &to_record {
                    on_record.agree(&yes.id, &yes.slug, &yes.name, &yes.keys);
                }
                on_record.save(&self.home)
            });
            if let Err(e) = kept {
                report.notes.push(format!(
                    "the agreement could not be kept ({e:#}): it will be asked again"
                ));
            }
        }
        // Last, with the new version in place and on record: the versions
        // that are on record no longer — older than the one it took the
        // place of, and running nowhere. Nothing is carried over from one
        // version to another. One that is held open — a library a running
        // module has loaded — stays until the next start
        // ([`Registry::tidy`]).
        for entry in &report.installed {
            for old in self.other_versions(entry) {
                let _ = std::fs::remove_dir_all(old);
            }
        }
        // And one still where an older Limen kept it — but for a link or a
        // checkout, which is somebody's own work: that stays, and is theirs.
        for old in leftovers {
            if not_to_move(&old).is_none() {
                let _ = std::fs::remove_dir_all(&old);
                if let Some(parent) = old.parent().filter(|p| *p != modules) {
                    let _ = std::fs::remove_dir(parent);
                }
            }
        }
        cleanup(&resolved);
        Ok(report)
    }

    /// Recursively fetch `spec` and its dependencies into temp dirs.
    /// `wanted_by`: the module it is fetched for, as a dependency.
    fn resolve(
        &self,
        spec: SourceSpec,
        pin: Option<Pin>,
        wanted_by: Option<Need>,
        here: &Here,
        catalogue: &Catalogue,
        acc: &mut BTreeMap<String, Resolved>,
    ) -> Result<()> {
        let pin = match pin {
            Some(pin) => pin,
            None => self.pin(&spec, catalogue)?,
        };
        let tempdir = self.new_temp()?;

        // The website's module comes from the website: the files, and what
        // the team's signature says of them. A local path is copied.
        let from_website = match &pin {
            Pin::Website {
                owner,
                name,
                version,
            } => Some(self.fetch_from_website(owner.as_deref(), name, version, &tempdir)?),
            Pin::AsGiven => {
                spec.fetch(&tempdir)
                    .with_context(|| format!("fetching {}", spec.describe()))?;
                None
            }
        };

        let manifest = Manifest::from_dir(&tempdir)
            .with_context(|| format!("reading manifest of {}", spec.describe()))?;
        let name = manifest.module.name.clone();
        let version = manifest.module.version.clone();
        // The manifest's own word, whatever the website said of it — and a
        // local copy's, and a dependency's: one that would not be loaded is
        // not installed.
        not_for_this_limen(&name, &version, manifest.module.limen.as_deref())?;

        // What the website gave is the module and the version that were
        // asked for, or it is not installed: a signature is over a name and
        // a version, and neither is taken on the website's word.
        if let Pin::Website {
            name: asked,
            version: listed,
            ..
        } = &pin
            && (&name != asked || &version != listed)
        {
            let _ = std::fs::remove_dir_all(&tempdir);
            bail!("the website gave {name} {version} for {asked} {listed}: not installed");
        }

        let note = match &pin {
            Pin::Website { version, .. } => Some(format!("release {version}, from the website")),
            Pin::AsGiven => None,
        };

        // Relative `path` dependencies resolve against the module's *original*
        // location (a local dir), not its temp copy. The website's module has
        // none: the website refuses a `path` at upload.
        let origin_dir = match &spec {
            SourceSpec::Path { path } => path.clone(),
            SourceSpec::Website { .. } => tempdir.clone(),
        };

        // The organization it is asked of, when it is one's.
        let of_organization = match &pin {
            Pin::Website { owner, .. } => owner.clone(),
            Pin::AsGiven => None,
        };
        // What it goes by: the team's `sysinfo` and an organization's
        // `org1/sysinfo` are two modules, and may be installed together.
        let id = goes_by(of_organization.as_deref(), &name);
        if let Some(existing) = acc.get(&id) {
            if existing.version != version {
                limen_proto::say!(
                    "[registry] warning: {name} resolved to v{} and v{version}; keeping v{}",
                    existing.version, existing.version
                );
            }
            let _ = std::fs::remove_dir_all(&tempdir);
            return Ok(());
        }

        // Its dependencies, read before anything of it is kept: a line
        // written as a repository — as manifests were before modules came
        // from the website — is one to change, and the module is not
        // installed with it.
        let refused = |why: String| {
            let _ = std::fs::remove_dir_all(&tempdir);
            anyhow::anyhow!("{id} {version} was not installed: {why}")
        };
        // A version known to be revoked is never installed anew.
        if from_website.is_some()
            && let Ok(record) = crate::Revocations::load(&self.home)
            && let Some(revoked) = record.of(&id, &version)
            && !revoked.undone
        {
            return Err(refused(revoked.why()));
        }
        let dependencies = manifest.dependencies_read().map_err(&refused)?;
        // And the modules here that need this one: a version that takes
        // from one of them what it has is not installed.
        // (What needs a module by its name needs the team's: an
        // organization's of that name is another module, needed by its
        // owner and name.)
        if from_website.is_some()
            && let Some(broken) = here.needs.iter().find(|need| {
                need.on == id
                    && need.by != id
                    && !acc.contains_key(&need.by)
                    && here.has(&id).is_some_and(|now| need.allows(&now))
                    && !need.allows(&version)
            })
        {
            let _ = std::fs::remove_dir_all(&tempdir);
            return Err(conflict(format!(
                "{name} {version} does not go with {} {}, which needs {name} {}: not installed. \
                 Update {} first, if a version of it allows {name} {version}",
                broken.by, broken.by_version, broken.requirement, broken.by
            )));
        }

        // A version that is the same everywhere is every workspace's: it
        // is not taken from a module that runs in another workspace, or
        // with none, either. (A version of this workspace alone is this
        // workspace's affair: what another one runs is not asked.)
        if let Some(fetched) = &from_website
            && !fetched.private_here()
            && let Some(everywhere) = here.lock.by_id(&id).and_then(|e| e.active.as_deref())
            && let Some((place, broken)) = here.elsewhere.iter().find(|(place, need)| {
                need.on == id
                    && need.by != id
                    // That place goes by the version that is the same
                    // everywhere, not by one of its own.
                    && here.lock.by_id(&id).is_some_and(|e| {
                        place.as_deref().is_none_or(|ws| !e.active_in.contains_key(ws))
                    })
                    && need.allows(everywhere)
                    && !need.allows(&version)
            })
        {
            let _ = std::fs::remove_dir_all(&tempdir);
            return Err(conflict(format!(
                "{name} {version} does not go with {} {}, which needs {name} {} and runs {}: not \
                 installed. {name} is the same version in every workspace",
                broken.by,
                broken.by_version,
                broken.requirement,
                match place {
                    Some(_) => "in another workspace",
                    None => "with no workspace",
                }
            )));
        }

        // The files as fetched are what the statement was signed over: checked
        // now, before a native module's library joins them. A local path is
        // the developer's own: nothing is checked.
        let native = manifest.module.language == Language::Native && manifest.module.abi == Abi::Native;
        // An organization's public version is scripts only: not a native
        // module, none with a library published for it, and none with
        // native code among its files, whatever its manifest says. Before
        // the user is asked anything about that organization.
        if let Some(fetched) = &from_website
            && fetched.public_of_an_organization()
        {
            let carried = if manifest.module.language == Language::Native
                || manifest.module.abi == Abi::Native
            {
                Ok(Some("its manifest says it is a native module".to_string()))
            } else if let Some(library) = fetched.version.assets.first() {
                Ok(Some(format!(
                    "the website has a library for it, {}",
                    limen_proto::printable(&library.filename)
                )))
            } else {
                crate::native::native_code_in(&tempdir).map(|found| {
                    found.map(|file| format!("it holds {}", limen_proto::printable(&file)))
                })
            };
            let carried = match carried {
                Ok(carried) => carried,
                Err(e) => {
                    let _ = std::fs::remove_dir_all(&tempdir);
                    return Err(e.context(format!("reading what {name} {version} holds")));
                }
            };
            if let Some(why) = carried {
                let _ = std::fs::remove_dir_all(&tempdir);
                bail!(
                    "{}/{name} {version} was not installed: public modules from organizations \
                     cannot contain native code, and {why}. Nothing of it was kept",
                    fetched.version.owner.slug().unwrap_or("?")
                );
            }
        }
        // The team's module against the team's keys; an organization's
        // against its own list, over the statement that names it — and it
        // is that organization's, or it goes no further.
        let mut organization = None;
        let mut its_keys = None;
        let mut signature = match &from_website {
            Some(fetched) => {
                let digest = digest_dir(&tempdir)?;
                let signed = fetched.version.statement_signature();
                match &fetched.version.owner {
                    owner @ crate::website::Owner::Workspace { .. } => {
                        let checked = self.check_organizations(
                            owner,
                            &name,
                            &version,
                            &digest,
                            signed.as_deref(),
                        );
                        let (of, ring, verdict) = match checked {
                            Ok(checked) => checked,
                            Err(e) => {
                                let _ = std::fs::remove_dir_all(&tempdir);
                                return Err(e);
                            }
                        };
                        organization = Some(of);
                        its_keys = Some(ring);
                        Some(verdict)
                    }
                    _ => Some(crate::signing::check_statement(
                        self.keys(),
                        &name,
                        &version,
                        &digest,
                        signed.as_deref(),
                    )),
                }
            }
            None => None,
        };

        // The library is the file the website publishes for this machine,
        // with a signature of its own: never one that came in the archive,
        // where it would be loaded in that one's place.
        if native
            && from_website.is_some()
            && let Some(library) = library_in(&tempdir, &manifest.module.entry)
        {
            let _ = std::fs::remove_dir_all(&tempdir);
            bail!(
                "{name} {version} was not installed: its archive holds a library ({library}). A \
                 native module's library comes from the website as a file of its own, with its \
                 own signature, and never in the archive"
            );
        }

        // A native module's library for this machine, so that the user needs
        // no toolchain. With none published the module still installs, as
        // source, and must be built.
        if native && let Some(fetched) = &from_website {
            // Its library is its owner's too, by the same keys.
            let keys = its_keys.as_ref().unwrap_or_else(|| self.keys());
            match self.native_from_website(&fetched.version, &manifest.module.entry, &tempdir, keys)
            {
                Ok((lib, verdict)) => {
                    limen_proto::say!("[registry] {name}: downloaded prebuilt {lib}");
                    // The library is what runs: the module is the team's
                    // only if it is too.
                    signature = signature.map(|source| crate::signing::both(source, verdict));
                }
                Err(e) => limen_proto::say!(
                    "[registry] {name}: no library for {}/{} ({e:#}); installed, but it \
                     will not load on this machine. To build it yourself, add its sources as \
                     your own module: limen-cli add ./dir",
                    std::env::consts::OS,
                    std::env::consts::ARCH
                ),
            }
        }

        // Record before recursing so a dependency cycle terminates.
        acc.insert(
            id.clone(),
            Resolved {
                name: name.clone(),
                version,
                source: spec,
                tempdir: tempdir.clone(),
                commit: from_website
                    .as_ref()
                    .map(|fetched| fetched.version.commit.chars().take(7).collect())
                    .unwrap_or_default(),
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
                organization,
                needs: needs_of(&manifest, &id),
                wanted_by,
                private: from_website
                    .as_ref()
                    .is_some_and(|fetched| fetched.private_here()),
            },
        );

        for (key, dependency, optional) in dependencies {
            // What it can use and does not need is installed when asked for.
            if optional {
                continue;
            }
            match dependency {
                limen_proto::Dependency::Path { path } => {
                    let path = PathBuf::from(path);
                    let path = if path.is_absolute() {
                        path
                    } else {
                        origin_dir.join(path)
                    };
                    self.resolve(SourceSpec::Path { path }, None, None, here, catalogue, acc)
                        .with_context(|| format!("dependency {key} of {name}"))?;
                }
                // Another module: the team's by its name, another
                // owner's by owner and name — each by its own owner's
                // rules.
                limen_proto::Dependency::Module {
                    owner,
                    name: on,
                    requirement,
                } => {
                    let need = Need {
                        by: id.clone(),
                        by_version: manifest.module.version.clone(),
                        on: goes_by(owner.as_deref(), &on),
                        requirement,
                    };
                    self.resolve_need(need, here, catalogue, acc)?;
                }
            }
        }
        Ok(())
    }

    /// See to it that what `need` asks for is there: the module that runs
    /// under that name, if its version will do; else the newest version on
    /// the website that will — for this module, and for every other that
    /// needs the same one.
    ///
    /// An error names both modules when two do not go together, and what
    /// the website offers when nothing it has will do.
    fn resolve_need(
        &self,
        need: Need,
        here: &Here,
        catalogue: &Catalogue,
        acc: &mut BTreeMap<String, Resolved>,
    ) -> Result<()> {
        use crate::website::{self, Wait, WebError};
        let on = need.on.clone();
        // Whose it is: a name alone is the team's.
        let (owner, plain) = match on.split_once('/') {
            Some((owner, name)) => (Some(owner.to_string()), name.to_string()),
            None => (None, on.clone()),
        };
        // Being installed with it: the one version there will be.
        if let Some(coming) = acc.get(&on) {
            if need.allows(&coming.version) {
                return Ok(());
            }
            return Err(conflict(match &coming.wanted_by {
                Some(other) => format!(
                    "{}, and {on} {} is being installed because {}: no version of {on} is both",
                    need.said(),
                    coming.version,
                    other.said()
                ),
                None => format!(
                    "{}, and {on} {} is the version being installed",
                    need.said(),
                    coming.version
                ),
            }));
        }
        // An organization's, here already at a version that will do.
        if owner.is_some() && here.has(&on).is_some_and(|now| need.allows(&now)) {
            return Ok(());
        }
        // What runs here under that name.
        if owner.is_none()
            && let Some(runs) = here.running(&on)
        {
            // A name alone is the team's module. Somebody else's of that
            // name does not stand in for it, whatever its version: said,
            // as when the team's is asked for by itself.
            if runs.whose == Whose::Other {
                let taken = crate::signing::NameTaken {
                    name: on.clone(),
                    installed: runs.origin,
                    wanted: "the Barracuda team".to_string(),
                    full_name: runs.full_name,
                };
                return Err(anyhow::Error::from(taken).context(need.said()));
            }
            if need.allows(&runs.version) {
                return Ok(());
            }
            // The user's own copy is what would go on running, whatever
            // was installed beside it.
            if runs.outside {
                bail!(
                    "{}, and the copy in {} ({}) runs in place of it. Take that directory out \
                     of the ones Limen searches, or bring the copy to a version that will do",
                    need.said(),
                    runs.full_name,
                    runs.version
                );
            }
            if runs.whose == Whose::Own {
                bail!(
                    "{}, and your own copy {} ({}) runs in place of it. Remove that copy \
                     (limen-cli remove {}) or bring it to a version that will do",
                    need.said(),
                    runs.full_name,
                    runs.version,
                    runs.full_name
                );
            }
        }
        // Every other module's word on it: those that stay as they are, and
        // those being installed now.
        let others: Vec<&Need> = here
            .needs
            .iter()
            .filter(|n| !acc.contains_key(&n.by))
            .chain(acc.values().flat_map(|r| r.needs.iter()))
            .filter(|n| n.on == on && n.by != need.by)
            .collect();

        let offered = match &owner {
            None => match website::module(website::TEAM_SLUG, &on, Wait::Yes) {
                Ok(offered) => offered,
                Err(WebError::Missing { .. }) => {
                    bail!("{}, and the catalogue has no module {on}", need.said())
                }
                Err(no) => {
                    return Err(anyhow::Error::from(no).context(format!(
                        "{on}, which {} needs, was not installed; try again later",
                        need.by
                    )));
                }
            },
            // Another owner's: what this user is shown of it. One they
            // are not shown is said with both modules, and nothing is
            // installed.
            Some(owner) => match self.shown_of(owner, &plain) {
                Ok(Some(offered)) => offered,
                Ok(None) => bail!(
                    "{}, and {on} is not a module {} shown. Nothing was installed",
                    need.said(),
                    match self.member() {
                        Some(_) => "the current workspace is",
                        None => "you are",
                    }
                ),
                Err(e) => {
                    return Err(
                        e.context(format!("{on}, which {} needs, was not installed", need.by))
                    );
                }
            },
        };
        if owner.is_none()
            && let Some(why) = website::not_the_teams(&on, &offered.owner)
        {
            bail!("{why}");
        }
        // Newest first; those for another Limen than this are not offered.
        let mut versions: Vec<(semver::Version, &str)> = offered
            .versions
            .iter()
            .filter(|v| limen_proto::needs_another_limen(v.limen.as_deref()).is_none())
            .filter_map(|v| {
                Some((
                    limen_proto::read_version(&v.version).ok()?,
                    v.version.as_str(),
                ))
            })
            .collect();
        versions.sort_by(|a, b| b.0.cmp(&a.0));
        let has = || {
            if offered.versions.is_empty() {
                "it has no version of it".to_string()
            } else {
                let listed: Vec<&str> = offered
                    .versions
                    .iter()
                    .map(|v| v.version.as_str())
                    .collect();
                let other_limen = offered.versions.len() - versions.len();
                format!(
                    "it has {}{}",
                    listed.join(", "),
                    if other_limen > 0 {
                        format!(", {other_limen} of them not for this Limen")
                    } else {
                        String::new()
                    }
                )
            }
        };
        let mine: Vec<&str> = versions
            .iter()
            .map(|(_, v)| *v)
            .filter(|v| need.allows(v))
            .collect();
        if mine.is_empty() {
            // One that would do, were this another Limen: said with the
            // Limen it needs, the newest such first.
            let mut other_limen: Vec<(semver::Version, &str, String)> = offered
                .versions
                .iter()
                .filter(|v| need.allows(&v.version))
                .filter_map(|v| {
                    Some((
                        limen_proto::read_version(&v.version).ok()?,
                        v.version.as_str(),
                        limen_proto::needs_another_limen(v.limen.as_deref())?,
                    ))
                })
                .collect();
            other_limen.sort_by(|a, b| b.0.cmp(&a.0));
            if let Some((_, version, why)) = other_limen.first() {
                bail!(
                    "{}, and the website has no such version of {on} for this Limen ({}): \
                     {on} {version} {why}. Update Limen first",
                    need.said(),
                    has()
                );
            }
            bail!(
                "{}, and the website has no such version of {on} ({})",
                need.said(),
                has()
            );
        }
        let Some(version) = mine.iter().find(|v| others.iter().all(|o| o.allows(v))) else {
            // The first module that none of them goes with.
            let other = others
                .iter()
                .find(|o| !mine.iter().any(|v| o.allows(v)))
                .or(others.first())
                .expect("a version was refused by somebody");
            return Err(conflict(format!(
                "{} and {}: the website has no version of {on} that is both ({})",
                need.said(),
                other.said(),
                has()
            )));
        };
        let spec = SourceSpec::Website {
            name: plain.clone(),
        };
        let pin = Pin::Website {
            owner,
            name: plain,
            version: version.to_string(),
        };
        self.resolve(spec, Some(pin), Some(need), here, catalogue, acc)
    }

    /// Install what the entry `key = dep` of `[optional.dependencies]` asks
    /// for — the manifest's being the one in `module_dir`, against which a
    /// relative `path` is read. For a function that needs a module the user
    /// does not have, when they say to install it.
    ///
    /// The website's module is installed at the newest version the entry
    /// allows, with what it needs itself; one that is here already at such
    /// a version is left as it is, and the report is empty.
    pub fn add_dependency(
        &self,
        key: &str,
        dep: &limen_proto::DepSpec,
        module_dir: &Path,
    ) -> Result<InstallReport> {
        let table = "optional.dependencies";
        let (by, by_version) = match Manifest::from_dir(module_dir) {
            Ok(manifest) => (manifest.module.name, manifest.module.version),
            Err(_) => ("a module".to_string(), String::new()),
        };
        let wanted = SourceSpec::from_dep(table, key, dep, module_dir)
            .map_err(|why| anyhow::anyhow!("{by} {by_version}: {why:#}"))?;
        let catalogue = Catalogue::default();
        match (wanted.source, wanted.requirement) {
            (SourceSpec::Website { name }, Some(requirement)) => {
                let need = Need {
                    by,
                    by_version,
                    on: name,
                    requirement,
                };
                self.install(|here, resolved| self.resolve_need(need, here, &catalogue, resolved))
            }
            (source, _) => self.install_from(source, None, &catalogue),
        }
    }

    /// Fetch a catalogue module's `version` from the website into `dest`.
    ///
    /// An error is the website's: no such version, too many requests, or it
    /// cannot be asked. Nothing is left in `dest` then, and there is nowhere
    /// else to fetch it from.
    fn fetch_from_website(
        &self,
        owner: Option<&str>,
        name: &str,
        version: &str,
        dest: &Path,
    ) -> Result<FromWebsite> {
        use crate::website::{self, Wait};
        // The team's as anybody asks; an organization's as the current
        // workspace is shown it, when there is one.
        let found = match owner {
            Some(asked) => self.version_of(asked, name, version)?,
            None => {
                let asked = website::version(website::TEAM_SLUG, name, version, Wait::Yes);
                asked.map_err(|no| {
                    anyhow::Error::from(no).context(format!("asking for {name} {version}"))
                })?
            }
        };
        match owner {
            // The team's, asked for as the team's.
            None => {
                if let Some(why) = website::not_the_teams(name, &found.owner) {
                    bail!("{why}");
                }
            }
            // An organization's: the one it was asked of, and only where
            // such a module may be installed at all.
            Some(asked) => {
                let theirs =
                    matches!(&found.owner, website::Owner::Workspace { slug, .. } if slug == asked);
                if !theirs {
                    bail!(
                        "{asked}/{name} was not installed: the website gave a module of {} \
                         for it",
                        found.owner
                    );
                }
            }
        }
        // Before a byte of it is downloaded.
        not_for_this_limen(&found.name, &found.version, found.limen.as_deref())?;
        // As it was found: as a member of the workspace, or — with none,
        // or refused there — as anybody.
        let member = owner.and(self.member());
        let parent = dest.parent().unwrap_or_else(|| Path::new("."));
        std::fs::create_dir_all(parent).with_context(|| format!("creating {}", parent.display()))?;
        let archive = parent.join(format!(
            ".{}.download.tar.gz",
            dest.file_name().and_then(|s| s.to_str()).unwrap_or("module")
        ));
        let downloaded = match &member {
            Some(member) => website::source_in(member, &found, &archive).map_err(as_member),
            None => website::source(&found, &archive).map_err(anyhow::Error::from),
        };
        downloaded.map_err(|no| no.context(format!("downloading {name} {version}")))?;
        crate::source::unpack_archive(&archive, dest)
            .with_context(|| format!("unpacking {name} {version}"))?;
        // Everything in it has to be in the digest the signature is over:
        // an archive with more than that is not unpacked into a module.
        let extra = crate::util::outside_the_digest(dest);
        if !matches!(extra, Ok(None)) {
            let _ = std::fs::remove_dir_all(dest);
        }
        if let Some(extra) =
            extra.with_context(|| format!("reading what {name} {version} holds"))?
        {
            bail!(
                "{name} {version} was not installed: its archive holds {extra}/, which a signature \
                 does not cover. Nothing of it was kept"
            );
        }
        Ok(FromWebsite {
            version: found,
            as_member: member.is_some(),
        })
    }

    /// Download the library of a native module's `version` for this machine
    /// from the website into the module's `dir`, checked against the
    /// signature beside it.
    fn native_from_website(
        &self,
        version: &crate::website::Version,
        entry: &str,
        dir: &Path,
        keys: &limen_sign::Keyring,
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
        // An organization's, in a workspace: the file is under it too.
        match (version.owner.is_team(), self.member()) {
            (false, Some(member)) => {
                crate::website::asset_in(&member, version, asset, &staged).map_err(as_member)?
            }
            _ => crate::website::asset(version, asset, &staged)?,
        }
        place_native(
            &staged,
            &asset.filename,
            entry,
            dir,
            asset.file_signature().as_deref(),
            keys,
        )
    }

    /// Check an organization's module — its files already digested —
    /// against that organization's own keys: the list the website has for
    /// the workspace that owns it, asked for now. The statement is the one
    /// that names the organization, so a signature made for the team's
    /// module, or for another organization's, fits nothing here.
    ///
    /// An error unless it is signed by a key on that list: there is no
    /// installing an organization's module that is not that organization's.
    fn check_organizations(
        &self,
        owner: &crate::website::Owner,
        name: &str,
        version: &str,
        digest: &str,
        signature: Option<&[u8]>,
    ) -> Result<(OfOrganization, limen_sign::Keyring, limen_sign::Verdict)> {
        use limen_sign::Verdict;
        let crate::website::Owner::Workspace {
            id,
            slug,
            name: called,
            ..
        } = owner
        else {
            bail!("{owner} is not an organization");
        };
        let module = format!("{slug}/{name}");
        let refused = |why: String| crate::signing::NotTheOwners {
            module: module.clone(),
            version: version.to_string(),
            why,
        };
        let who = self
            .who
            .as_ref()
            .map(|who| who.as_ref() as &dyn crate::website::SignedIn);
        let list = crate::website::keys(id, who, crate::website::Wait::Yes).map_err(|no| {
            as_member(no).context(format!(
                "{module} {version} was not installed: the signing keys of {owner} could not be fetched"
            ))
        })?;
        let (ring, left_out) = list.ring();
        for why in left_out {
            limen_proto::say!("[registry] a key on the list of {owner} is not used: {why}");
        }
        let keys = crate::signing::ring_of(owner, self.keys(), Some(&ring)).map_err(&refused)?;
        let line = crate::signing::statement_of(slug, name, version, digest).map_err(&refused)?;
        let verdict = keys.verify(line.as_bytes(), signature);
        let signed_by = match &verdict {
            Verdict::Valid(signer) => signer.fingerprint.clone(),
            Verdict::Unsigned => {
                return Err(
                    refused(format!("it has no signature, and so is not {owner}'s")).into(),
                );
            }
            Verdict::UnknownSigner { key } => {
                return Err(refused(format!(
                    "it is signed with a key ({key}) that is not on the list of signing keys of {owner}"
                ))
                .into());
            }
            Verdict::Bad(why) => return Err(refused(why.clone()).into()),
        };
        let of = OfOrganization {
            id: id.clone(),
            slug: slug.clone(),
            name: if called.is_empty() {
                slug.clone()
            } else {
                called.clone()
            },
            list,
            signed_by,
        };
        Ok((of, ring, verdict))
    }

    /// Whether the user has said yes to each organization whose module is
    /// in `resolved`, and to the key it is signed with: on record, or in
    /// what this registry was told they [agreed](Registry::agreeing) to.
    /// The first that they have not is the error — a question, with the
    /// keys to confirm. What comes back otherwise is what to record once
    /// the modules are in place: each organization, with the keys newly
    /// confirmed.
    fn agreed_to(&self, resolved: &BTreeMap<String, Resolved>) -> Result<Vec<Agreed>> {
        use crate::organizations::fingerprint;
        let on_record = crate::Organizations::load(&self.home)?;
        let mut to_record = Vec::new();
        // What was asked for first, and then what it needs: the user is
        // asked about the organization they chose before any other.
        let mut all: Vec<&Resolved> = resolved.values().collect();
        all.sort_by_key(|r| r.wanted_by.is_some());
        for r in all {
            let name = &r.name;
            let Some(of) = &r.organization else {
                continue;
            };
            if on_record.confirmed(&of.id, &of.signed_by) {
                continue;
            }
            // The whole list the first time, the keys that are new after.
            let asked: Vec<crate::signing::AskedKey> = of
                .list
                .keys
                .iter()
                .filter(|key| key.verifies())
                .filter_map(|key| Some((key, key.fingerprint_hex()?)))
                .filter(|(_, hex)| !on_record.confirmed(&of.id, hex))
                .map(|(key, hex)| crate::signing::AskedKey {
                    fingerprint: hex,
                    user_id: key.key_user_id.clone(),
                    state: key.state.clone(),
                    added_at: key.added_at.clone(),
                })
                .collect();
            let signer = fingerprint(&of.signed_by);
            let yes = self.agreed.iter().find(|to| {
                to.workspace_id == of.id && to.fingerprints.iter().any(|f| fingerprint(f) == signer)
            });
            let Some(yes) = yes else {
                return Err(crate::signing::OrganizationQuestion {
                    workspace_id: of.id.clone(),
                    slug: of.slug.clone(),
                    name: of.name.clone(),
                    first: on_record.get(&of.id).is_none(),
                    keys: asked,
                    signed_by: signer,
                    module: format!("{}/{name}", of.slug),
                    version: r.version.clone(),
                }
                .into());
            };
            // Only keys that were asked about: a fingerprint that is not
            // on the organization's list confirms nothing.
            let said: Vec<String> = yes.fingerprints.iter().map(|f| fingerprint(f)).collect();
            let confirmed: Vec<(String, String)> = asked
                .into_iter()
                .filter(|key| said.contains(&key.fingerprint))
                .map(|key| (key.fingerprint, key.user_id))
                .collect();
            to_record.push(Agreed {
                id: of.id.clone(),
                slug: of.slug.clone(),
                name: of.name.clone(),
                keys: confirmed,
            });
        }
        Ok(to_record)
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

/// A file in the module's directory `dir` that the host would load as the
/// library of a native module with this `entry`: the entry's own name, or
/// any library by its suffix, on whichever system.
fn library_in(dir: &Path, entry: &str) -> Option<String> {
    let mut names: Vec<String> = std::fs::read_dir(dir)
        .ok()?
        .flatten()
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .collect();
    names.sort();
    names.into_iter().find(|name| {
        let lower = name.to_lowercase();
        name == entry
            || [".so", ".dll", ".dylib"]
                .iter()
                .any(|suffix| lower.ends_with(suffix))
    })
}

/// [`place`] where a module may be already: that one is moved aside, into
/// `aside` — this registry's own temporary directory, cleared afterwards —
/// and is deleted only when the new one is in its place. If the new one
/// cannot be put there the old one is put back, so that a failure leaves
/// what was installed.
fn replace(from: &Path, to: &Path, aside: &Path) -> Result<()> {
    if to.symlink_metadata().is_err() {
        return place(from, to);
    }
    static N: AtomicU64 = AtomicU64::new(0);
    let name = to.file_name().and_then(|n| n.to_str()).unwrap_or("module");
    let _ = std::fs::create_dir_all(aside);
    let mut out = aside.join(format!("outgoing-{}", N.fetch_add(1, Ordering::SeqCst)));
    if std::fs::rename(to, &out).is_err() {
        // Another file system: beside it, then.
        out = to.with_file_name(format!(".{name}.outgoing-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&out);
        std::fs::rename(to, &out).with_context(|| {
            format!(
                "moving the installed {} out of the way (is the module running?)",
                to.display()
            )
        })?;
    }
    match place(from, to) {
        Ok(()) => {
            let _ = std::fs::remove_dir_all(&out);
            Ok(())
        }
        Err(e) => {
            let _ = std::fs::remove_dir_all(to);
            let back = std::fs::rename(&out, to);
            match back {
                Ok(()) => Err(e),
                Err(lost) => Err(e.context(format!(
                    "and the installed one could not be put back ({lost}): it is at {}",
                    out.display()
                ))),
            }
        }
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
    fn a_module_that_cannot_be_replaced_stays_as_it_was() {
        let base = tmp("replace");
        let installed = base.join("modules/barracuda/x/1.0.0");
        std::fs::create_dir_all(&installed).unwrap();
        std::fs::write(installed.join("limen.toml"), "old").unwrap();
        let aside = base.join(".tmp/1-1");

        // What was to take its place is not there: the old one is put back.
        let err = replace(&base.join("nothing-fetched"), &installed, &aside).unwrap_err();
        assert!(
            !format!("{err:#}").contains("could not be put back"),
            "{err:#}"
        );
        assert_eq!(
            std::fs::read_to_string(installed.join("limen.toml")).unwrap(),
            "old"
        );

        // And one that is: in its place, and the old one gone.
        let fetched = base.join(".tmp/1-1/fetch-0");
        std::fs::create_dir_all(&fetched).unwrap();
        std::fs::write(fetched.join("limen.toml"), "new").unwrap();
        replace(&fetched, &installed, &aside).unwrap();
        assert_eq!(
            std::fs::read_to_string(installed.join("limen.toml")).unwrap(),
            "new"
        );
        assert_eq!(std::fs::read_dir(&aside).unwrap().count(), 0);
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn local_module_update_reads_manifest_version() {
        let root = tmp("modupd");
        let mod_dir = root.join("devices");
        std::fs::create_dir_all(&mod_dir).unwrap();
        std::fs::write(
            mod_dir.join("limen.toml"),
            "[module]\nname = \"devices\"\nversion = \"9.9.9\"\nlanguage = \"native\"\nentry = \"devices\"\n",
        )
        .unwrap();

        assert_eq!(
            local_module_version(&root, "devices").as_deref(),
            Some("9.9.9")
        );
        // Missing module folder → None.
        assert!(local_module_version(&root, "nope").is_none());
        // Not a module's name → not looked for anywhere.
        assert!(local_module_version(&root.join("devices"), "..").is_none());
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn the_library_is_named_as_the_host_looks_for_it() {
        let lib = native_lib_filename("local_devices");
        assert!(lib.contains("local_devices"));
        assert!(lib.ends_with(std::env::consts::DLL_SUFFIX));
        assert!(is_lib(&lib) && !is_archive(&lib));
        assert!(is_archive("local_devices-linux-x86_64.tar.gz") && !is_lib("README.txt"));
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
        assert!(
            reg.modules_dir()
                .join("local/provider/limen.toml")
                .is_file()
        );
        assert!(
            reg.modules_dir()
                .join("local/consumer/limen.toml")
                .is_file()
        );

        // Lockfile has both, with digests.
        let locked = reg.list().unwrap();
        assert_eq!(locked.len(), 2);
        assert!(locked.iter().all(|e| e.digest().starts_with("sha256:")));

        // No temp dirs left behind.
        assert!(!home.join(".tmp").exists());

        // Remove one and confirm it's gone from disk and lock.
        assert!(reg.remove("provider").unwrap());
        assert!(!reg.modules_dir().join("local/provider").exists());
        assert_eq!(reg.list().unwrap().len(), 1);

        std::fs::remove_dir_all(&fixtures).ok();
        std::fs::remove_dir_all(&home).ok();
    }
}
