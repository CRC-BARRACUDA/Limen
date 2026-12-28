//! Open tabs, and the screen each one is holding while another is shown.

use super::*;

/// An open tab. All tabs are closable.
#[derive(Clone, PartialEq, Debug)]
pub enum Tab {
    About,
    Modules,
    /// The categories the user has made, and what is in them.
    Categories,
    /// Limen's vault: the secrets kept for Limen and its modules.
    Vault,
    /// The OpenPGP keys Limen trusts: whose signature it installs under.
    OpenPgp,
    Module(String),
    Settings,
    Developer,
    Update,
    /// A device/detail view opened from a row action (keyed into `detail_tabs`).
    Detail {
        id: u64,
    },
}

impl Tab {
    /// Whether this is one of Limen's own pages rather than a session.
    ///
    /// About, Modules, Categories, Settings and Developer are places in the
    /// app, not work in progress. A tab is a *session*: a module you are
    /// using, a detail view you opened, an update stepping through — something
    /// with state that closing throws away. Giving Limen's own pages tabs
    /// filled the strip with rows that could not be meaningfully closed and
    /// pushed the real sessions off the end of it.
    ///
    /// Update is not among them: it is a run of work with a place it has got
    /// to, which is exactly what a tab is for.
    pub fn is_chrome(&self) -> bool {
        matches!(
            self,
            Tab::About | Tab::Modules | Tab::Categories | Tab::Vault | Tab::OpenPgp | Tab::Settings | Tab::Developer
        )
    }

    pub fn title(&self) -> String {
        match self {
            Tab::About => i18n::t("tab.about"),
            Tab::Modules => i18n::t("tab.modules"),
            Tab::Categories => i18n::t("tab.categories"),
            Tab::Vault => i18n::t("tab.vault"),
            Tab::OpenPgp => i18n::t("tab.openpgp"),
            Tab::Module(n) => n.clone(),
            Tab::Settings => i18n::t("tab.settings"),
            Tab::Developer => i18n::t("tab.developer"),
            Tab::Update => i18n::t("tab.update"),
            // The real label comes from the stored view's title (looked up in the
            // tab bar); this is only a fallback.
            Tab::Detail { .. } => i18n::t("tab.details"),
        }
    }
}

/// Move the page on screen aside and bring another forward.
///
/// The whole rule of per-tab state in one place: what a tab was showing is kept
/// under its own name, and what the next tab was showing is handed back. A `from`
/// of `None` means the page being left belongs to no module tab and is simply
/// dropped; a `to` of `None` means the tab being opened is not a module tab and
/// starts empty — otherwise the last module's view would show behind an About
/// page.
/// Whether a restored tab picks its chain back up.
///
/// Resuming exists for a *loop* — a scan being polled, an install stepping
/// through — which a restored snapshot has stopped running. A step that opens a
/// tab is not a loop but a handover, and it has already happened: run again on
/// every return to the tab, it would open another copy of the same report each
/// time the user came back.
pub fn resumes(auto: &ui::AutoAction) -> bool {
    !auto.open_in_tab
}

/// Where the answer to a click belongs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Answer {
    /// A tab of its own — the click asked for one.
    NewTab,
    /// The tab the click was made in.
    SameTab(u64),
    /// The module's own screen.
    Screen,
}

/// Which of those, for a click made on `active`.
///
/// A view opened in a tab is interactive like any other — a row's details, a
/// form's buttons — and a module answers a click with the next screen. Sent to
/// the module's own tab, that screen arrived somewhere behind the user, while
/// the tab they were looking at went on showing the thing they had just clicked
/// out of.
pub fn answer_goes_to(active: Option<&Tab>, open_in_tab: bool) -> Answer {
    match (open_in_tab, active) {
        (true, _) => Answer::NewTab,
        (false, Some(Tab::Detail { id })) => Answer::SameTab(*id),
        (false, _) => Answer::Screen,
    }
}

/// What the two buttons of a module's confirmation say.
///
/// A module may name them; when it does not, the host supplies a word that
/// says only "go ahead" and one that backs out. The default used to be
/// *Remove* — the word the module manager's own dialog uses, borrowed because
/// that dialog came first — so a module asking "knock on every address?"
/// offered a button marked Remove, answering a question nobody had asked.
pub fn confirm_words(yes: &str, no: &str) -> (String, String) {
    (
        if yes.is_empty() {
            i18n::t("confirm.go")
        } else {
            yes.to_string()
        },
        if no.is_empty() {
            i18n::t("confirm.cancel")
        } else {
            no.to_string()
        },
    )
}

/// Where an action's answer belongs when it comes back.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Landing {
    /// The tab that asked is the tab on screen: show it.
    OnScreen,
    /// The user has moved on. The answer belongs to the tab that asked for it,
    /// put away under that module's name.
    Stored(String),
}

/// Decide between those, for an answer to a call made from `asked_from` while
/// `active` is the tab now on screen.
///
/// An action used to have nowhere of its own to land, so its answer was given
/// to whatever tab was in front of the user when it arrived. A search still
/// polling in one tab painted its own screen over the module the user had
/// switched to — and went on painting it, because the view it delivered
/// carried the next step of the same loop.
///
/// A call made from somewhere that is not a module tab — Developer, an
/// update — has no tab to be put away in, and is shown as it always was.
pub fn answer_lands(asked_from: Option<&str>, active: Option<&Tab>) -> Landing {
    match asked_from {
        Some(name) if active != Some(&Tab::Module(name.to_string())) => {
            Landing::Stored(name.to_string())
        }
        _ => Landing::OnScreen,
    }
}

pub fn swap_page(
    current: ModulePage,
    stored: &mut HashMap<String, ModulePage>,
    from: Option<&str>,
    to: Option<&str>,
) -> ModulePage {
    if let Some(name) = from {
        stored.insert(name.to_string(), current);
    }
    to.and_then(|name| stored.remove(name)).unwrap_or_default()
}

/// Why a module's tab shows a wall instead of a screen.
///
/// Two different failures that leave the user in the same place: there is
/// nothing here to use, and the only thing to do is read what happened. They
/// are told apart because the answer differs — one is a bug in the module, the
/// other is usually something missing on this machine.
#[derive(Clone, PartialEq, Eq, Debug)]
pub enum Inactive {
    /// It panicked part-way through a call and the SDK caught the unwind. It is
    /// still loaded, but its state is whatever the panic left behind.
    Panicked(String),
    /// It never started: a manifest it could not read, a library that would not
    /// load, a runtime that is not installed. There was never a connection.
    FailedStart(String),
    /// It is installed and not loaded: the version that would run here was
    /// revoked, and the user has not said to keep it. Nothing is wrong on
    /// this machine, and nothing of it was removed.
    Revoked(String),
}

/// Why this module's tab has nothing to show, given what the host reported.
///
/// `Host::failed_modules` records every module that would not start, keyed by
/// name; the tab and the manager card both read their answer from it.
pub fn inactive_for(failed: &HashMap<String, String>, module: &str) -> Option<Inactive> {
    failed.get(module).map(|e| Inactive::FailedStart(e.clone()))
}

/// The capabilities `module` provides and does not run for, because another
/// module that provides them runs: what choosing it would give it.
/// `contested` is [`limen_core::Engine::contested`]: for each such
/// capability, the module that runs and then the ones put aside.
pub fn put_aside_for(contested: &[(String, Vec<String>)], module: &str) -> Vec<String> {
    contested
        .iter()
        .filter(|(_, modules)| modules.iter().skip(1).any(|m| m == module))
        .map(|(capability, _)| capability.clone())
        .collect()
}

impl Inactive {
    /// The line above the detail in the pop-up. The screen itself says the same
    /// thing either way — what differs is the explanation behind the button.
    pub fn help_key(&self) -> &'static str {
        match self {
            Inactive::Panicked(_) => "module.panic_help",
            Inactive::FailedStart(_) => "module.failed_start",
            Inactive::Revoked(_) => "module.revoked_help",
        }
    }

    /// The word on the card and on the tab.
    pub fn badge_key(&self) -> &'static str {
        match self {
            Inactive::Revoked(_) => "module.revoked",
            _ => "module.inactive",
        }
    }

    /// The button that shows the detail.
    pub fn show_key(&self) -> &'static str {
        match self {
            Inactive::Revoked(_) => "module.revoked_show",
            _ => "module.show_panic",
        }
    }

    /// The title of the pop-up with the detail.
    pub fn title_key(&self) -> &'static str {
        match self {
            Inactive::Revoked(_) => "module.revoked",
            _ => "module.panic_title",
        }
    }

    /// What the module (or the loader) actually said.
    pub fn detail(&self) -> &str {
        match self {
            Inactive::Panicked(d) | Inactive::FailedStart(d) | Inactive::Revoked(d) => d,
        }
    }
}

/// Everything a module tab holds while it is not the one on screen.
///
/// The module page's state used to be the app's, so switching tabs threw it away
/// and rebuilt it — which meant a pop-up open in one tab could not survive a
/// glance at another. Each module tab keeps its own, and the app swaps the
/// active one in and out.
#[derive(Default)]
pub struct ModulePage {
    pub view: Option<ui::View>,
    pub view_error: Option<String>,
    /// The module cannot be talked to, and why. The tab shows this in place of
    /// a screen and stops calling it.
    pub inactive: Option<Inactive>,
    pub modal_stack: Vec<ui::View>,
    pub modal_closing: Option<ui::View>,
    pub inputs: HashMap<String, String>,
    pub output: String,
    /// The scan (or whatever) this tab is waiting on, so its spinner survives a
    /// look at another tab.
    pub busy: bool,
    pub busy_action: Option<ui::Action>,
}

/// A detail tab's content: a module-returned [`ui::View`] opened from a row
/// action (e.g. "About device"), with its own inputs and load state.
#[derive(Default)]
pub struct DetailTab {
    pub title: String,
    pub view: Option<ui::View>,
    pub error: Option<String>,
    pub inputs: HashMap<String, String>,
    pub busy: bool,
}

/// The next step of a polling chain: what it will call, when, and for which
/// tab.
#[derive(Debug, Clone)]
pub struct PendingStep {
    /// The tab that was on screen when the chain asked for this step.
    pub tab: Option<Tab>,
    pub invoke: ui::Invoke,
    pub when: std::time::Instant,
    /// The pop-up whose screen asked for this step, when one did. A pop-up
    /// that polls goes on polling only while it is open: closed, its next
    /// step would be answered with the pop-up, and put it back on screen.
    pub popup: Option<String>,
}

/// What to do about a pending step, now.
#[derive(Debug)]
pub enum Due {
    /// Nothing is waiting.
    Idle,
    /// Not yet: ask to be drawn again after this long.
    Wait(std::time::Duration),
    /// Take it.
    Run(ui::Invoke),
    /// Its tab is not the one on screen, so it was let go.
    Dropped,
}

/// Take the pending step if it is due — and only for the tab that asked for it.
///
/// A step is sent the way a click is: routed by the tab on screen, with that
/// tab's fields. Taken while another tab is showing, a host panel's "ask again"
/// would answer into a module's own page and replace it. So a step whose tab is
/// not on screen is dropped, not delayed; the loop picks itself up when its tab
/// is shown again, from the `auto` its last screen still carries.
pub fn take_due(
    pending: &mut Option<PendingStep>,
    now: std::time::Instant,
    active: Option<&Tab>,
) -> Due {
    let Some(step) = pending.as_ref() else {
        return Due::Idle;
    };
    if step.tab.as_ref() != active {
        *pending = None;
        return Due::Dropped;
    }
    let left = step.when.saturating_duration_since(now);
    if !left.is_zero() {
        return Due::Wait(left);
    }
    match pending.take() {
        Some(step) => Due::Run(step.invoke),
        None => Due::Idle,
    }
}

/// The tabs of their own whose screens say how to ask for them again, and how.
///
/// For a language change: those are asked, and the rest keep what they show.
pub fn redraws(tabs: &HashMap<u64, DetailTab>) -> Vec<(u64, ui::AutoAction)> {
    let mut out: Vec<(u64, ui::AutoAction)> = tabs
        .iter()
        .filter_map(|(id, tab)| Some((*id, tab.view.as_ref()?.redraw.clone()?)))
        .collect();
    out.sort_by_key(|(id, _)| *id);
    out
}

/// When the page now on screen arrived, remembering it in `shown`.
///
/// A page plays its arrival from the moment it *became* the page on screen, not
/// from the frame it is drawn in — it is drawn on every frame. So the time is
/// kept, and replaced only when the page underneath it changes: staying on a
/// page must not restart its entrance, and going back to one must.
pub fn page_arrived(shown: &mut Option<(Tab, f64)>, showing: Option<Tab>, now: f64) -> f64 {
    if shown.as_ref().map(|(t, _)| t) != showing.as_ref() {
        *shown = showing.map(|t| (t, now));
    }
    // No page at all (every tab closed) has no arrival to play: `now` leaves
    // the entrance finished rather than starting one on an empty screen.
    shown.as_ref().map_or(now, |&(_, at)| at)
}
