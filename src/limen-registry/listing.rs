//! The modules there are to install: the website's catalogue, as the module
//! manager shows it.

use crate::website::{self, Wait, WebError};

/// A module of the website's catalogue, as it is shown **before** it is
/// installed. Everything here is what the catalogue says of it.
#[derive(Debug, Clone, Default)]
pub struct RemoteModule {
    /// The module's name: what it is installed by, and what tells one module
    /// from another.
    pub name: String,
    /// Pretty display title for the card (localized), if the module supplies one.
    pub title: Option<String>,
    /// `owner/repo`: where its sources are, for a link. Empty when it has no
    /// repository. Nothing is ever fetched from there.
    pub repo: String,
    pub description: Option<String>,
    /// Browsable repo URL; empty with no repository.
    pub url: String,
    /// The version an install fetches: the newest published.
    pub version: Option<String>,
    /// Capabilities the module provides (from the manifest).
    pub capabilities: Vec<String>,
    /// Free-form tags from the manifest, for grouping/filtering in the manager.
    pub tags: Vec<String>,
    /// Why it cannot be installed here, if it cannot: it needs another
    /// Limen than this one — "needs Limen >=1.2.0; this is Limen 1.0.0".
    pub needs_limen: Option<String>,
    /// The organization that publishes it; `None` for the team's. An
    /// organization's module is installed by its full name, which is what
    /// `name` then holds: `org1/sysinfo`.
    pub owner: Option<RemoteOwner>,
    /// The version offered is private: shown to this workspace's members,
    /// not to everybody.
    pub private: bool,
    /// The workspace it is shown through, by its name: the one Limen works
    /// in. `None` for a list that was asked for with no workspace.
    pub through: Option<String>,
}

/// The organization a module in the list is published by, as the website
/// names it.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RemoteOwner {
    pub slug: String,
    /// Its name, for showing; its short name when it has none.
    pub name: String,
    /// The organization no longer exists: the module gets no updates.
    pub gone: bool,
}

/// The modules there are to install on this machine, by name.
///
/// The catalogue's, as anybody is shown it with no sign-in: the team's
/// modules, and the organizations' public ones, each with whose it is. A
/// module that does not run on this system is left out, and so is a
/// native one with no library for this machine — told from the catalogue
/// itself, with no request per module — and one of an owner of a kind
/// this Limen does not know. The card's words come in the language Limen
/// is shown in, or in English.
///
/// An error is the website's: it cannot be asked, or says to ask later.
/// There is nowhere else to ask.
pub fn list_modules(wait: Wait) -> Result<Vec<RemoteModule>, WebError> {
    Ok(shown(known_owners(website::catalogue(wait)?)))
}

/// [`list_modules`], from the catalogue as it was last read: no request.
/// Empty when it never was.
pub fn remembered_modules() -> Vec<RemoteModule> {
    shown(known_owners(website::remembered_catalogue()))
}

/// Those of the team and of organizations: an owner of another kind is
/// one this Limen cannot name, ask about or check the keys of.
fn known_owners(listed: Vec<website::CatalogueEntry>) -> Vec<website::CatalogueEntry> {
    listed
        .into_iter()
        .filter(|m| {
            matches!(
                m.owner,
                website::Owner::Team | website::Owner::Workspace { .. }
            )
        })
        .collect()
}

/// The modules there are to install for a member of a workspace: the
/// team's, and the organizations' that this workspace is shown — public
/// ones, and its private ones, each marked. A module of an owner of a kind
/// this Limen does not know is left out, as from [`list_modules`].
///
/// Asked as that member, and never from what is kept: an error says which
/// it is — not signed in, access ended, or the website away.
pub fn list_modules_in(
    member: &website::Member,
) -> Result<Vec<RemoteModule>, website::MemberError> {
    Ok(shown(known_owners(website::catalogue_in(member)?)))
}

fn shown(listed: Vec<website::CatalogueEntry>) -> Vec<RemoteModule> {
    let lang = limen_proto::locale::current();
    let os = std::env::consts::OS;
    let archs = crate::release::running_arch_aliases();
    let mut modules: Vec<RemoteModule> = listed
        .into_iter()
        .filter(|m| {
            m.os.is_empty()
                || m.os
                    .iter()
                    .any(|declared| limen_proto::os_matches(declared, os))
        })
        .filter(|m| {
            let native = m.language == "native" && m.abi == "native";
            !native
                || m.platforms
                    .iter()
                    .any(|p| p.os == os && archs.contains(&p.arch.as_str()))
        })
        .map(|m| {
            let words = |pick: fn(&website::Words) -> &Option<String>| {
                [lang.as_str(), "en"]
                    .iter()
                    .find_map(|l| m.locales.get(*l).and_then(|w| pick(w).clone()))
            };
            RemoteModule {
                title: words(|w| &w.title),
                description: words(|w| &w.description),
                // A link to the sources, where it has any.
                url: if m.repo.is_empty() {
                    String::new()
                } else {
                    format!("https://github.com/{}", m.repo)
                },
                needs_limen: limen_proto::needs_another_limen(m.limen.as_deref()),
                version: Some(m.version),
                private: m.visibility == "private",
                through: None,
                // An organization's goes by its full name.
                name: match m.owner.slug() {
                    Some(slug) if !m.owner.is_team() => format!("{slug}/{}", m.name),
                    _ => m.name,
                },
                owner: match &m.owner {
                    website::Owner::Workspace {
                        slug, name, gone, ..
                    } => Some(RemoteOwner {
                        slug: slug.clone(),
                        name: if name.is_empty() {
                            slug.clone()
                        } else {
                            name.clone()
                        },
                        gone: *gone,
                    }),
                    _ => None,
                },
                repo: m.repo,
                capabilities: m.capabilities,
                tags: m.tags,
            }
        })
        .collect();
    modules.sort_by(|a, b| a.name.cmp(&b.name));
    modules
}
