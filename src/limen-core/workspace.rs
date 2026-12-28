//! The workspace Limen works in: which of the user's workspaces decides the
//! modules that are offered — its private ones among them — and the
//! versions of them.
//!
//! It is a setting, one for the window and `limen-cli` both: the workspace's
//! id, with its short name and its name as they were when it was chosen.
//! "No workspace" is a choice too, and the one a new Limen starts with:
//! then it is the team's modules, as for somebody who is not signed in.
//!
//! The workspace is not part of what a module is. `org1/sysinfo` is one
//! module whichever workspace it came through; the workspace says which
//! versions of it this user is shown.

use std::sync::Arc;

use anyhow::{Result, bail};
use limen_registry::{MemberError, SignedIn, website};

use crate::Config;
use crate::account::{Platform, Session};
pub use crate::config::CurrentWorkspace;

/// A workspace to ask the website in, and the sign-in to ask with.
#[derive(Clone)]
pub struct Member {
    pub workspace: CurrentWorkspace,
    pub session: Arc<Session>,
}

impl Member {
    /// As the website's client takes it.
    pub fn asking(&self) -> website::Member<'_> {
        website::Member {
            workspace: &self.workspace.id,
            who: self.session.as_ref(),
        }
    }
}

impl Member {
    /// `registry`, working in this workspace as the one signed in: an
    /// organization's module is installed and updated from what the
    /// workspace's members are shown.
    pub fn working(&self, registry: limen_registry::Registry) -> limen_registry::Registry {
        registry.in_workspace(&self.workspace.id, self.session.clone())
    }
}

/// The sign-in made in Limen's window, from the keychain: `None` when
/// signing in is not set up for this platform. Nothing is asked of anybody
/// until a token is.
///
/// With an API key given to this run (`LIMEN_TOKEN`, `limen-cli` only),
/// that is asked with instead: the keychain is not opened, and the
/// platform's client id is not needed.
pub fn session(config: &Config) -> Option<Arc<Session>> {
    if let Some(key) = crate::account::api_key() {
        return Some(Arc::new(Session::with_key(key)));
    }
    Platform::from_config(config).map(|p| Arc::new(Session::from_keychain(p)))
}

/// The current workspace, as the settings have it. Nobody is asked.
pub fn current() -> Option<CurrentWorkspace> {
    Config::load().ok()?.workspace
}

/// Make `to` the current workspace — `None`: no workspace — for the window
/// and `limen-cli` both. The other settings are as they were.
pub fn set_current(to: Option<&CurrentWorkspace>) -> Result<()> {
    let mut config = Config::load()?;
    if config.workspace.as_ref() != to {
        config.workspace = to.cloned();
        config.save()?;
    }
    // What it is called is remembered with the modules' record: for the
    // day modules are installed under it and it is no longer listed.
    if let Some(chosen) = to {
        limen_registry::access::remember(
            &crate::paths::home(),
            &chosen.id,
            &chosen.slug,
            &chosen.name,
        );
    }
    Ok(())
}

/// The workspaces `who` belongs to, as the website lists them now — and,
/// the website having answered, which of the workspaces that modules are
/// installed under are still among them is put on record: one that is
/// not is marked "no access", and its modules run on.
pub fn mine(who: &dyn SignedIn) -> Result<Vec<website::Workspace>, MemberError> {
    let mine = website::workspaces(who)?;
    let current = here().map(|w| w.id);
    limen_registry::access::listed(&crate::paths::home(), &mine, current.as_deref());
    Ok(mine)
}

/// The workspaces that modules are installed under and that the website
/// does not list for the user now: they stay to be worked in, with what
/// is installed. `listed`: what the website lists — nothing, when it was
/// not asked or did not answer.
pub fn unreachable(listed: &[website::Workspace]) -> Vec<limen_registry::Remembered> {
    limen_registry::Registry::new(crate::paths::home())
        .remembered_workspaces()
        .into_iter()
        .filter(|known| !listed.iter().any(|w| w.id == known.id))
        .collect()
}

/// One of [`unreachable`] by its short name, as a workspace to work in.
fn remembered(slug: &str, listed: &[website::Workspace]) -> Option<CurrentWorkspace> {
    let known = unreachable(listed).into_iter().find(|w| w.slug == slug)?;
    Some(CurrentWorkspace {
        id: known.id,
        slug: known.slug,
        name: known.name,
    })
}

/// The user's workspace with this short name, as the website has it now.
/// One they do not belong to is an error that names those they do: it is
/// never taken on trust from what was typed.
///
/// One that modules are installed under stays a workspace to work in
/// when it is no longer the user's, and when the website cannot be asked
/// — signed out, or away: what is installed there runs, and nothing new
/// is to be had.
pub fn by_slug(who: &dyn SignedIn, slug: &str) -> Result<CurrentWorkspace> {
    let mine = match mine(who) {
        Ok(mine) => mine,
        Err(no) => {
            return match remembered(slug, &[]) {
                Some(kept) => Ok(kept),
                None => Err(not_listed(no)),
            };
        }
    };
    if let Some(kept) = remembered(slug, &mine) {
        return Ok(kept);
    }
    match mine.iter().find(|w| w.slug == slug) {
        Some(found) => Ok(CurrentWorkspace {
            id: found.id.clone(),
            slug: found.slug.clone(),
            name: found.name.clone(),
        }),
        None if mine.is_empty() => {
            bail!("{slug} is not a workspace of yours: you belong to no workspace that uses Limen")
        }
        None => bail!(
            "{slug} is not a workspace of yours that uses Limen. Yours: {}",
            mine.iter()
                .map(|w| w.slug.as_str())
                .collect::<Vec<_>>()
                .join(", ")
        ),
    }
}

/// Why the website did not list the user's workspaces, in the words for
/// one who asked from a terminal.
pub fn not_listed(no: MemberError) -> anyhow::Error {
    use limen_registry::WebError;
    match no {
        MemberError::NotSignedIn(why) => anyhow::anyhow!(
            "limen-cli has no sign-in of its own and uses the one made in Limen's window: \
             {why}. Nothing was asked of the website. On a machine with no window, set \
             LIMEN_TOKEN to a personal API key of the platform"
        ),
        MemberError::Web(WebError::Unavailable(why)) => anyhow::anyhow!(
            "the website is unavailable: {why}. Nothing was changed, and the sign-in is \
             as it was; try again later"
        ),
        no => anyhow::anyhow!("{no}"),
    }
}

/// The workspace named for this run of the program, in place of the
/// setting's: `limen-cli --workspace`. Unset: the setting's.
static THIS_RUN: std::sync::RwLock<Option<CurrentWorkspace>> = std::sync::RwLock::new(None);

/// This run of the program works in `workspace`, whatever the setting
/// says: `limen-cli --workspace`. The setting is not changed.
pub fn for_this_run(workspace: CurrentWorkspace) {
    if let Ok(mut held) = THIS_RUN.write() {
        *held = Some(workspace);
    }
}

/// The workspace this run of the program works in: the one named for it
/// ([`for_this_run`]), else the setting's ([`current`]). `None`: no
/// workspace. It decides, of each installed module, which version runs.
pub fn here() -> Option<CurrentWorkspace> {
    let named = THIS_RUN.read().ok().and_then(|held| held.clone());
    named.or_else(current)
}

/// The workspace of the user's called `slug`. The setting's own is taken
/// as it is, and nobody is asked; another is looked up among the user's
/// on the website, with the window's sign-in.
pub fn named(config: &Config, slug: &str) -> Result<CurrentWorkspace> {
    if let Some(current) = config.workspace.as_ref().filter(|w| w.slug == slug) {
        return Ok(current.clone());
    }
    let Some(session) = session(config) else {
        if let Some(kept) = remembered(slug, &[]) {
            return Ok(kept);
        }
        bail!(
            "--workspace {slug}: signing in is not set up for this platform (Limen has no \
             client id for it), so there is no workspace to work in"
        );
    };
    by_slug(session.as_ref(), slug)
}

/// The registry of the modules in `home`, going by the workspace this run
/// works in ([`here`]): of each module, that workspace's version. With a
/// sign-in to use, an organization's module is installed and updated from
/// what the workspace's members are shown; nobody is asked anything here.
pub fn registry(home: impl Into<std::path::PathBuf>) -> limen_registry::Registry {
    let registry = limen_registry::Registry::new(home);
    let config = Config::load().unwrap_or_default();
    match (here(), session(&config)) {
        (Some(workspace), Some(session)) => Member { workspace, session }.working(registry),
        (Some(workspace), None) => registry.of_workspace(&workspace.id),
        // In no workspace, and signed in: what is installed through a
        // workspace is still asked about there — whether it was revoked.
        (None, Some(session)) => registry.signed_in(session),
        (None, None) => registry,
    }
}
