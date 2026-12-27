//! The workspace switcher of the header: which of the user's workspaces
//! Limen works in, with "no workspace" for none.
//!
//! It is there for somebody who is signed in, and lists what the website
//! says their workspaces are. The choice is the setting `limen-cli` reads
//! too. A workspace that is the current one and is no longer on the
//! website's list is still what the switcher says — it is not quietly
//! swapped for another — with no option marked.

use super::*;
use limen_core::workspace::CurrentWorkspace;
use limen_registry::website::Workspace;

/// What the switcher shows: its options, "no workspace" first, and the
/// one that is current.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Switcher {
    pub options: Vec<String>,
    pub value: String,
}

/// How a workspace is called in the switcher: its name, with its short
/// name beside it when the name alone would not tell it from another
/// option.
fn label(of: (&str, &str), all: &[(&str, &str)], none: &str) -> String {
    let (name, slug) = of;
    let shown = if name.is_empty() { slug } else { name };
    let same = all
        .iter()
        .filter(|(n, s)| (if n.is_empty() { *s } else { *n }) == shown)
        .count();
    if same > 1 || shown == none {
        format!("{shown} ({slug})")
    } else {
        shown.to_string()
    }
}

/// The switcher for these workspaces, with `current` chosen.
pub fn switcher(list: &[Workspace], current: Option<&CurrentWorkspace>) -> Switcher {
    let none = i18n::t("workspace.none");
    let all: Vec<(&str, &str)> = list
        .iter()
        .map(|w| (w.name.as_str(), w.slug.as_str()))
        .collect();
    let mut options = vec![none.clone()];
    options.extend(all.iter().map(|of| label(*of, &all, &none)));
    let value = match current {
        None => none,
        Some(now) => match list.iter().position(|w| w.id == now.id) {
            Some(at) => options[at + 1].clone(),
            // Not on the list (any more): said as it was chosen.
            None => label((&now.name, &now.slug), &[(&now.name, &now.slug)], &none),
        },
    };
    Switcher { options, value }
}

/// What was picked in a [`switcher`] of `list`: `Some(None)` for "no
/// workspace", `Some(Some(_))` for one of them, `None` for a value that
/// is none of its options.
pub fn picked(list: &[Workspace], value: &str) -> Option<Option<CurrentWorkspace>> {
    let shown = switcher(list, None);
    let at = shown.options.iter().position(|option| option == value)?;
    Some(at.checked_sub(1).map(|i| CurrentWorkspace {
        id: list[i].id.clone(),
        slug: list[i].slug.clone(),
        name: list[i].name.clone(),
    }))
}

/// Draw the switcher in the header. What comes back is a choice the user
/// just made that differs from `current`.
pub(crate) fn workspace_switcher(
    ui: &mut egui::Ui,
    list: &[Workspace],
    current: Option<&CurrentWorkspace>,
) -> Option<Option<CurrentWorkspace>> {
    let shown = switcher(list, current);
    let mut value = shown.value.clone();
    ui::dropdown_slim(ui, "limen_workspace", &mut value, &shown.options)
        .on_hover_text(i18n::t("workspace.hint"));
    if value == shown.value {
        return None;
    }
    let to = picked(list, &value)?;
    (to.as_ref().map(|w| &w.id) != current.map(|w| &w.id)).then_some(to)
}

impl LimenApp {
    /// Keep up with who is signed in: their workspaces are asked for when
    /// somebody signs in, and forgotten when they sign out. Once a frame.
    pub(crate) fn follow_sign_in(&mut self) {
        let who = match &self.account.state {
            account::AccountState::SignedIn { who, .. } => Some(who.id.clone()),
            _ => None,
        };
        if who == self.workspaces_for {
            return;
        }
        // Whose modules are listed changes with who is signed in — once a
        // workspace is the current one.
        if self.workspaces_for.is_some() || self.workspace.is_some() {
            self.remote_fetched = false;
        }
        self.workspaces_for = who.clone();
        self.workspaces.clear();
        // What the worker holds of the sign-in is the last user's.
        self.worker.send(Command::SignInChanged);
        if who.is_some() {
            self.worker.send(Command::ListWorkspaces);
        }
    }

    /// Whether the switcher is shown: somebody is signed in.
    pub(crate) fn has_workspaces(&self) -> bool {
        self.workspaces_for.is_some()
    }

    /// The user picked a workspace, or none: kept in the settings, for
    /// `limen-cli` too, and told to the worker. The list of modules is
    /// asked for again: it is that workspace's now.
    pub(crate) fn choose_workspace(&mut self, to: Option<CurrentWorkspace>) {
        if let Err(e) = limen_core::workspace::set_current(to.as_ref()) {
            self.status = format!("the workspace was not changed: {e:#}");
            self.push_log(format!("[workspace] {}", self.status));
            return;
        }
        self.status = match &to {
            Some(w) => format!("working in {}", w.name),
            None => "no workspace".to_string(),
        };
        self.push_log(format!("[workspace] {}", self.status));
        self.workspace = to.clone();
        self.worker.send(Command::Workspace(to));
        self.remote_fetched = false;
    }
}
