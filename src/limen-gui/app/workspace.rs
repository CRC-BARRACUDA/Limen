//! The workspace switcher of the header: which of the user's workspaces
//! Limen works in, with "no workspace" for none.
//!
//! It is there for somebody who is signed in, and lists what the website
//! says their workspaces are. The choice is the setting `limen-cli` reads
//! too. A workspace that is the current one and is no longer on the
//! website's list is still what the switcher says — it is not quietly
//! swapped for another — with no option marked.
//!
//! A workspace that modules are installed under stays in the switcher
//! when the website no longer lists it for the user, marked "no access",
//! and when nobody is signed in, marked "signed out": the versions
//! recorded for it run there, nothing is updated, and nothing new is
//! installed. It goes when the last of its modules does.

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

/// Why a workspace of the switcher is not on the website's list.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Unreachable {
    /// Nobody is signed in: the website is not asked whose it is.
    SignedOut,
    /// The website no longer lists it for the user.
    NoAccess,
}

/// A workspace that modules are installed under and that the website's
/// list does not have. `why`: `None` while the website has not said —
/// not asked yet, or away — which is not "no access".
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Unlisted {
    pub workspace: CurrentWorkspace,
    pub why: Option<Unreachable>,
}

/// The workspaces that modules are installed under (`remembered`) and
/// that are not among the listed ones, each with why.
pub fn unlisted(
    remembered: &[limen_registry::Remembered],
    list: &[Workspace],
    signed_in: bool,
) -> Vec<Unlisted> {
    remembered
        .iter()
        .filter(|known| !list.iter().any(|w| w.id == known.id))
        .map(|known| Unlisted {
            workspace: CurrentWorkspace {
                id: known.id.clone(),
                slug: known.slug.clone(),
                name: known.name.clone(),
            },
            why: match (signed_in, known.ended) {
                (false, _) => Some(Unreachable::SignedOut),
                (true, true) => Some(Unreachable::NoAccess),
                (true, false) => None,
            },
        })
        .collect()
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
    switcher_with(list, &[], current)
}

/// [`switcher`], with the workspaces that modules are installed under
/// and that are not on the list after the listed ones, each marked with
/// why it is not.
pub fn switcher_with(
    list: &[Workspace],
    kept: &[Unlisted],
    current: Option<&CurrentWorkspace>,
) -> Switcher {
    let none = i18n::t("workspace.none");
    let listed = list.iter().map(|w| (w.name.as_str(), w.slug.as_str()));
    let unlisted = kept
        .iter()
        .map(|k| (k.workspace.name.as_str(), k.workspace.slug.as_str()));
    let all: Vec<(&str, &str)> = listed.chain(unlisted).collect();
    let mut options = vec![none.clone()];
    options.extend(all.iter().enumerate().map(|(at, of)| {
        let called = label(*of, &all, &none);
        let why = at.checked_sub(list.len()).and_then(|i| kept[i].why);
        match why {
            Some(Unreachable::NoAccess) => i18n::t("workspace.kept_no_access"),
            Some(Unreachable::SignedOut) => i18n::t("workspace.kept_signed_out"),
            None => return called,
        }
        .replace("{name}", &called)
    }));
    let ids = list
        .iter()
        .map(|w| &w.id)
        .chain(kept.iter().map(|k| &k.workspace.id));
    let at = current.and_then(|now| ids.clone().position(|id| *id == now.id));
    let value = match (current, at) {
        (None, _) => none,
        (Some(_), Some(at)) => options[at + 1].clone(),
        // Not on the list (any more), and nothing is installed under it:
        // said as it was chosen.
        (Some(now), None) => label((&now.name, &now.slug), &[(&now.name, &now.slug)], &none),
    };
    Switcher { options, value }
}

/// What was picked in a [`switcher`] of `list`: `Some(None)` for "no
/// workspace", `Some(Some(_))` for one of them, `None` for a value that
/// is none of its options.
pub fn picked(list: &[Workspace], value: &str) -> Option<Option<CurrentWorkspace>> {
    picked_among(list, &[], value)
}

/// [`picked`], in a [`switcher_with`] of `list` and `kept`.
pub fn picked_among(
    list: &[Workspace],
    kept: &[Unlisted],
    value: &str,
) -> Option<Option<CurrentWorkspace>> {
    let shown = switcher_with(list, kept, None);
    let at = shown.options.iter().position(|option| option == value)?;
    Some(at.checked_sub(1).map(|i| match list.get(i) {
        Some(listed) => CurrentWorkspace {
            id: listed.id.clone(),
            slug: listed.slug.clone(),
            name: listed.name.clone(),
        },
        None => kept[i - list.len()].workspace.clone(),
    }))
}

/// Draw the switcher in the header. What comes back is a choice the user
/// just made that differs from `current`.
pub(crate) fn workspace_switcher(
    ui: &mut egui::Ui,
    list: &[Workspace],
    kept: &[Unlisted],
    current: Option<&CurrentWorkspace>,
) -> Option<Option<CurrentWorkspace>> {
    let shown = switcher_with(list, kept, current);
    let mut value = shown.value.clone();
    ui::dropdown_slim(ui, "limen_workspace", &mut value, &shown.options)
        .on_hover_text(i18n::t("workspace.hint"));
    if value == shown.value {
        return None;
    }
    let to = picked_among(list, kept, &value)?;
    (to.as_ref().map(|w| &w.id) != current.map(|w| &w.id)).then_some(to)
}

/// The modules that are working now and that a move from the workspace
/// `from` to `to` would start again or stop: `busy` are the ones working,
/// by what each goes by. A module whose version is the same in both is
/// not touched by the move, working or not.
pub fn stopped_by_switch(
    lock: &limen_registry::Lockfile,
    from: Option<&CurrentWorkspace>,
    to: Option<&CurrentWorkspace>,
    busy: &[String],
) -> Vec<String> {
    let id = |w: Option<&CurrentWorkspace>| w.map(|w| w.id.clone());
    let (from, to) = (id(from), id(to));
    lock.changed_between(from.as_deref(), to.as_deref())
        .into_iter()
        .filter(|module| busy.contains(module))
        .collect()
}

/// The question about a move that stops working modules: its title, and
/// what is at stake.
pub fn switch_question(to: Option<&CurrentWorkspace>, stopped: &[String]) -> (String, String) {
    let name = match to {
        Some(w) => w.name.clone(),
        None => i18n::t("workspace.none"),
    };
    (
        i18n::t("workspace.switch_title").replace("{name}", &name),
        i18n::t("workspace.switch_text")
            .replace("{modules}", &stopped.join(", "))
            .replace("{name}", &name),
    )
}

impl LimenApp {
    /// The module tabs that are waiting on their module now, by module.
    fn working_modules(&self) -> Vec<String> {
        let mut working: Vec<String> = self
            .module_pages
            .iter()
            .filter(|(_, page)| page.busy)
            .map(|(name, _)| name.clone())
            .collect();
        if let (Some(Tab::Module(name)), true) = (self.active_tab(), self.busy) {
            working.push(name);
        }
        working
    }

    /// The user picked a workspace. Each module switches to that
    /// workspace's version, which starts it again: asked about first when
    /// one of those is working. Any other move is made at once.
    pub(crate) fn pick_workspace(&mut self, to: Option<CurrentWorkspace>) {
        let lock = limen_registry::Lockfile::load(&limen_core::paths::home().join("limen.lock"))
            .unwrap_or_default();
        let stopped = stopped_by_switch(
            &lock,
            self.workspace.as_ref(),
            to.as_ref(),
            &self.working_modules(),
        );
        if stopped.is_empty() {
            self.choose_workspace(to);
            return;
        }
        self.switch_asked = switch_question(to.as_ref(), &stopped);
        self.pending_switch = Some(to);
    }

    /// Draw the question about a move that stops working modules, and
    /// make the move on a yes. Anything else leaves the workspace as it
    /// is. Called every frame, so that it can fade out.
    pub(crate) fn switch_frame(&mut self, ctx: &egui::Context) {
        let answer = ui::confirm_dialog(
            ctx,
            "switch_workspace",
            self.pending_switch.is_some(),
            &self.switch_asked.0,
            Some(&self.switch_asked.1),
            &i18n::t("workspace.switch_yes"),
            &i18n::t("confirm.cancel"),
            self.content_rect,
        );
        let Some(yes) = answer else {
            return;
        };
        if let (Some(to), true) = (self.pending_switch.take(), yes) {
            self.choose_workspace(to);
        }
    }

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
        self.keep_unlisted();
        // What the worker holds of the sign-in is the last user's.
        self.worker.send(Command::SignInChanged);
        if who.is_some() {
            self.worker.send(Command::ListWorkspaces);
        }
    }

    /// Whether the switcher is shown: somebody is signed in, or Limen
    /// works in a workspace still, or modules are installed under one —
    /// signed out, that workspace stays, and so does the way out of it.
    pub(crate) fn has_workspaces(&self) -> bool {
        self.workspaces_for.is_some() || self.workspace.is_some() || !self.unlisted.is_empty()
    }

    /// Read again which workspaces modules are installed under and the
    /// website's list does not have: after the list came, a module was
    /// installed or removed, or the website said something of access.
    pub(crate) fn keep_unlisted(&mut self) {
        let remembered =
            limen_registry::Registry::new(limen_core::paths::home()).remembered_workspaces();
        self.unlisted = unlisted(&remembered, &self.workspaces, self.workspaces_for.is_some());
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
