//! The Limen desktop shell (egui/eframe).
//!
//! The shell is deliberately thin: a sidebar of modules, and a central panel
//! that renders whatever UI the selected module describes for itself (via the
//! GUI core in [`crate::ui`]). There are no domain-specific built-in views —
//! each module draws its own window, and the core keeps the styling uniform.
//!
//! * **Overview** — the (minimal) list of installed modules.
//! * **<module>** — that module's self-described UI + a standardized result pane.
//! * **demo-ui** — the component/style gallery (debug builds only).
//!
//! All engine work is on the [`Worker`] thread, so the UI never blocks.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::sync::mpsc;
use std::time::Duration;

use eframe::egui;
use limen_core::{ModuleSpec, Runtime};
use limen_proto::rpc;
use limen_registry::RemoteModule;

use crate::i18n;
use crate::ui;
use crate::worker::{Command, Event, RunTag, Worker};

// The shell is one module but not one file. Each of these is a piece of it;
// the re-exports keep every name reachable from where it was, so splitting
// the file moved code and nothing else.
mod account;
mod openpgp;
mod vault;
mod brand;
mod dialogs;
mod optional;
mod organization;
mod revocation;
mod workspace;
// Nothing to re-export: it holds the `eframe::App` impl and no names of its
// own.
mod frame;
mod pages;
mod remote;
mod search;
mod tabs;

pub use brand::*;
pub(crate) use dialogs::*;
pub use optional::*;
pub use organization::*;
pub(crate) use pages::*;
pub use revocation::*;
pub use search::*;
pub use tabs::*;
pub use workspace::*;

/// A path a file dialog returned: `(widget id, chosen path)`.
pub(crate) type FilePick = (String, String);

/// Max lines kept in the debug console.
pub(crate) const LOG_CAP: usize = 2000;

pub struct LimenApp {
    pub(crate) worker: Worker,
    pub(crate) status: String,
    pub(crate) fatal: Option<String>,
    pub(crate) modules: Vec<ModuleSpec>,
    /// Names of installed modules that came from a git install (vs. manual).
    pub(crate) git_installed: HashSet<String>,
    /// name → (branch, short commit) for git-installed modules.
    pub(crate) git_meta: HashMap<String, (String, String, String)>,
    /// name → what Limen says of the module (official, modified, third-party,
    /// local) and where it was installed from.
    pub(crate) standing: HashMap<String, (limen_registry::Standing, String)>,
    /// An install that stopped at the question about an organization: what
    /// was asked for, the question, and its words. Kept while the window
    /// closes; `organization_open` is whether it is up.
    pub(crate) organization: Option<(String, limen_registry::OrganizationQuestion, Asking)>,
    pub(crate) organization_open: bool,
    /// The workspace Limen works in, as the settings have it; `None`: no
    /// workspace.
    pub(crate) workspace: Option<limen_core::workspace::CurrentWorkspace>,
    /// The signed-in user's workspaces, as the website last listed them.
    pub(crate) workspaces: Vec<limen_registry::website::Workspace>,
    /// The workspaces that modules are installed under and that are not
    /// on that list: they stay in the switcher, marked.
    pub(crate) unlisted: Vec<Unlisted>,
    /// Whose they were asked for, by account id: `None` while nobody is
    /// signed in.
    pub(crate) workspaces_for: Option<String>,
    /// A workspace the user picked while a module that the move changes
    /// is working, until they say: the workspace, and the question as it
    /// is shown — kept while it closes.
    pub(crate) pending_switch: Option<Option<limen_core::workspace::CurrentWorkspace>>,
    pub(crate) switch_asked: (String, String),
    /// The organizations agreed to, as the Settings page shows them: read
    /// at the start, and again whenever the installed modules change.
    pub(crate) organizations: limen_registry::OrganizationsShown,
    /// An agreement the user asked to take back, until they confirm: the
    /// workspace id. `withdraw_title` is kept while the question closes.
    pub(crate) pending_withdraw: Option<String>,
    pub(crate) withdraw_title: String,
    /// A module refused as not its organization's: the title and the text.
    pub(crate) not_owners: Option<(String, String)>,
    pub(crate) not_owners_open: bool,
    /// A refused install to show: (name, installed from, asked for from).
    pub(crate) name_taken: Option<String>,
    pub(crate) name_taken_title: String,
    pub(crate) name_taken_text: Option<String>,
    /// What the move of an older Limen's modules has to say, and whether
    /// trying again is offered. `None`: nothing, or it was read.
    pub(crate) migration: Option<(String, bool)>,
    /// The words of that window, kept while it fades out.
    pub(crate) migration_text: Option<String>,
    pub(crate) migration_retry: bool,
    /// Installed git modules with a newer release available: name → latest version.
    pub(crate) available_updates: HashMap<String, String>,
    /// Modules that failed to start: name → error (shown in the module's tab).
    pub(crate) failed: HashMap<String, String>,
    /// The modules that are installed and not loaded, by what each goes
    /// by: the version that would run here was revoked.
    pub(crate) stopped: HashMap<String, limen_registry::Revoked>,
    /// The modules that are installed and not loaded because they are
    /// not what was installed: each is fetched again from its card.
    pub(crate) altered: HashSet<String>,
    /// The modules that run and are not updated: access to them ended.
    pub(crate) not_updated: HashMap<String, limen_registry::NotUpdated>,
    /// The organizations' public modules → where each is reported.
    pub(crate) report_pages: HashMap<String, String>,
    /// The revoked versions that are installed, as the worker last told
    /// them; the question that is up, kept while it closes; the offer to
    /// finish a roll back here, with its words; and what the user put
    /// off, until it is told again.
    pub(crate) revoked: Vec<limen_registry::RevokedShown>,
    pub(crate) revocation: Option<(limen_registry::RevokedShown, RevocationAsking)>,
    pub(crate) revocation_open: bool,
    pub(crate) pending_roll_back: Option<limen_registry::RevokedShown>,
    pub(crate) roll_back_asked: (String, String, String),
    /// The offer to turn on a module whose revocation was undone.
    pub(crate) pending_turn_on: Option<limen_registry::RevokedShown>,
    pub(crate) turn_on_asked: (String, String),
    pub(crate) revocation_later: HashSet<(String, String)>,
    /// Names of modules the user has granted their declared permissions
    /// (trusted at their current content digest).
    pub(crate) trusted: HashSet<String>,
    /// Modules the user starred, loaded from settings and written straight back
    /// on every change. A set, not a list: the only questions asked of it are
    /// "is this one starred" and "sort these with the starred first".
    pub(crate) favorites: HashSet<String>,
    /// The user's categories: name -> the modules in it. Ordered, so the menus
    /// and the dropdown list them the same way every time.
    pub(crate) categories: BTreeMap<String, BTreeSet<String>>,
    /// The category the Modules page is narrowed to, if any. Not persisted —
    /// it is where you are looking, like the search box, not a preference.
    pub(crate) category_filter: Option<String>,
    /// The list of modules shows only what the Barracuda team publishes.
    pub(crate) official_only: bool,
    /// What is typed in the "new category" box on a card's menu.
    pub(crate) new_category: String,
    /// When the Categories page was last shown, so its blocks can cascade in.
    /// `None` while the tab is not on screen, which is what replays the entrance
    /// on every return rather than only the first.
    pub(crate) categories_revealed_at: Option<f64>,
    /// When the Vault page was shown, for its entrance.
    pub(crate) vault_revealed_at: Option<f64>,
    /// The consent dialog still on screen, which outlives `pending_action` by
    /// the length of its closing animation.
    pub(crate) consent_showing: Option<ui::Invoke>,
    /// A close was asked for and is waiting on an answer.
    pub(crate) quit_asking: bool,
    /// The answer was yes, so the next close request goes through.
    pub(crate) quit_confirmed: bool,
    /// The tab content area, as of the last frame that drew one. Pop-ups are
    /// scoped to it rather than to the window.
    pub(crate) content_rect: Option<egui::Rect>,
    /// What each module tab was showing when it was last active, keyed by module
    /// name. The active tab's own state lives in the fields above; this is where
    /// the others wait.
    pub(crate) module_pages: HashMap<String, ModulePage>,
    /// The next step of a polling chain, and when it is due.
    ///
    /// A chain that asks again the moment it is answered asks as fast as the
    /// module can answer — and the application then spends every frame
    /// building and parsing a screen instead of drawing one or noticing a
    /// click. A module that knows its job is long says how often it wants to
    /// be asked; see [`ui::AutoAction::every_ms`].
    ///
    /// It belongs to the tab that asked; see [`take_due`].
    pub(crate) due_auto: Option<PendingStep>,
    /// A module action waiting on the question its button carried, and the one
    /// still fading out — the same pair as the consent dialog, for the same
    /// reason: an answered question has to keep drawing while it leaves.
    pub(crate) pending_confirm: Option<ui::Invoke>,
    pub(crate) confirm_showing: Option<ui::Invoke>,
    /// An elevated action awaiting the user's consent (shown as a dialog).
    pub(crate) pending_action: Option<ui::Invoke>,
    /// A module the user asked to remove, held until they confirm. Removal
    /// deletes the module's directory — including anything it had fetched into
    /// `tools/` — so it is not something to do on a stray click.
    pub(crate) pending_remove: Option<String>,
    /// An install refused as not signed by the team: the notice of it is
    /// open, and what it says. Nothing is asked: it is closed, and that is all.
    pub(crate) unsigned_notice: bool,
    pub(crate) unsigned_subject: Option<String>,
    /// A button pressed without the optional module it needs, held while the
    /// user is offered the install — and the copy of it that is drawn, kept
    /// while the window animates shut.
    pub(crate) optional_offer: Option<OptionalOffer>,
    pub(crate) optional_showing: Option<OptionalOffer>,
    /// An offer's function, to be run now that what it needed is installed.
    pub(crate) optional_resume: Option<ui::Invoke>,
    /// Every capability a running module provides.
    pub(crate) loaded: HashSet<String>,
    /// What each module's views may count on, by module name ("" for a view
    /// that is no module's). Emptied whenever the modules change.
    pub(crate) met_cache: HashMap<String, std::sync::Arc<HashSet<String>>>,
    /// The name shown in the confirmation, kept while it animates closed.
    pub(crate) confirm_subject: Option<String>,

    /// Open detail tabs (from row actions), keyed by the id in `Tab::Detail`.
    pub(crate) detail_tabs: HashMap<u64, DetailTab>,
    /// Monotonic id for the next detail tab.
    pub(crate) next_detail_id: u64,

    /// Open tabs (in order) and the active index. Sessions only — the nav's
    /// own pages are not among them; see [`Tab::is_chrome`].
    pub(crate) tabs: Vec<Tab>,
    pub(crate) active: usize,
    /// Which of Limen's own pages the nav last selected. Always a chrome page,
    /// so returning from a session lands where you were rather than nowhere.
    pub(crate) chrome: Tab,
    /// Whether that page is what is on screen. False means a tab is.
    pub(crate) showing_chrome: bool,

    pub(crate) view: Option<ui::View>,
    pub(crate) view_error: Option<String>,
    /// The active tab's module cannot be talked to, and why.
    pub(crate) inactive: Option<Inactive>,
    /// What the detail pop-up is showing — the tab's own reason, or the one
    /// named by a card in the manager.
    pub(crate) panic_shown: Option<Inactive>,
    /// The module it is showing that for.
    pub(crate) panic_for: Option<String>,
    /// The capabilities several modules provide, each with those modules:
    /// the one that runs first ([`limen_core::Engine::contested`]).
    pub(crate) contested: Vec<(String, Vec<String>)>,
    /// The detail pop-up is open / still animating away.
    pub(crate) panic_open: bool,
    pub(crate) panic_alive: bool,
    /// Module pop-ups, innermost last. A view that arrives with `modal` set is
    /// pushed here instead of replacing the screen behind it.
    pub(crate) modal_stack: Vec<ui::View>,
    /// The pop-up that was just closed, kept only until it has finished
    /// animating away — otherwise it would vanish instead of leaving.
    pub(crate) modal_closing: Option<ui::View>,
    pub(crate) inputs: HashMap<String, String>,
    pub(crate) output: String,
    pub(crate) busy: bool,
    /// The action currently in flight (its button shows a spinner).
    pub(crate) busy_action: Option<ui::Action>,

    // Modules page state
    pub(crate) search: String,
    pub(crate) filter: ModuleFilter,
    // Modules available on the website
    pub(crate) remote: Vec<RemoteModule>,
    /// Why the website gave no list, or no module: said on the Modules
    /// page, with a way to ask again.
    pub(crate) remote_error: Option<crate::worker::NoAnswer>,
    /// The list shown is the one the website gave last, not one it gives
    /// now: nothing is installed from it.
    pub(crate) remote_old: bool,
    /// What to say, in the user's language, in place of the next failure's
    /// own words: the website was away.
    pub(crate) down_status: Option<String>,
    pub(crate) remote_loading: bool,
    pub(crate) remote_fetched: bool,
    /// The repo currently being installed, if any (disables Install + shows a spinner).
    pub(crate) installing: Option<String>,

    // Developer tab
    pub(crate) dev_tab: DevTab,
    pub(crate) logs: std::collections::VecDeque<String>,
    pub(crate) log_autoscroll: bool,

    /// Dev mode: source app/module updates from local dirs instead of the website.
    /// Session-only — never persisted, so it resets on restart.
    pub(crate) dev_mode_on: bool,
    pub(crate) dev_limen_path: String,
    pub(crate) dev_modules_path: String,

    /// Global UI scale as a percentage (persisted in settings) — the one that
    /// was *chosen*, which the Settings chips show as selected.
    pub(crate) ui_scale: f32,
    /// The scale actually in force, on its way to `ui_scale`: the window grows
    /// into a new size rather than snapping to it.
    pub(crate) zoom: ui::Glide,

    /// Whether UI animations are enabled (persisted in settings).
    pub(crate) animations: bool,
    /// Whether passing notices are shown (persisted in settings).
    pub(crate) alerts: bool,

    /// The active UI language (persisted in settings; mirrors `i18n`'s global).
    pub(crate) language: i18n::Lang,

    /// Which page the content area is showing, and since when — drives the
    /// transition a page plays when it arrives. Distinct from the per-page
    /// reveal timers below: this one is about the *swap*, those about the items
    /// inside the page that lands.
    pub(crate) page_at: Option<(Tab, f64)>,

    /// When the About tab was last shown — drives its staggered content reveal.
    pub(crate) about_revealed_at: Option<f64>,
    /// Reveal timers for the Settings/Developer/License tab entrance animations.
    pub(crate) settings_revealed_at: Option<f64>,
    pub(crate) developer_revealed_at: Option<f64>,
    /// Whether the changelog pop-up is showing, and whether it is still on
    /// screen finishing its exit.
    pub(crate) changes_open: bool,
    pub(crate) changes_alive: bool,
    /// Whether the license pop-up is showing.
    /// A notice a module asked for, waiting for a frame to raise it in — a
    /// view arrives on the worker's message, which has no egui context.
    pub(crate) pending_notice: Option<(ui::toast::Level, String)>,
    pub(crate) license_open: bool,
    /// Whether it is still on screen — it has an exit animation to finish after
    /// it stops being open.
    pub(crate) license_alive: bool,
    /// Which module the current view entrance was armed for, and when it began.
    /// Switching to a *different* module rearms it, so each module plays its
    /// staggered entrance rather than snapping into place.
    pub(crate) module_reveal: Option<(String, f64)>,
    /// Results from native file dialogs. The dialog call blocks until the user
    /// answers, so it runs on a thread of its own and reports back here — the UI
    /// thread only ever drains this channel.
    pub(crate) file_pick: (mpsc::Sender<FilePick>, mpsc::Receiver<FilePick>),
    /// Developer sub-tab the reveal was started for; a change replays it.
    pub(crate) shown_dev_tab: DevTab,
    /// When the Modules tab was last shown — drives the staggered list reveal.
    pub(crate) modules_revealed_at: Option<f64>,
    /// The filter the current reveal was started for; a change replays the reveal.
    pub(crate) shown_filter: ModuleFilter,
    /// Arrival time per available module, so each card animates in from when
    /// *it* arrived.
    pub(crate) remote_arrivals: HashMap<String, f64>,

    /// Modules mid-removal: name → animation start time (or a negative sentinel
    /// once the actual removal has been sent). Drives the exit animation.
    pub(crate) removing: HashMap<String, f64>,

    /// An available app update (from the background check), if any.
    pub(crate) update: Option<limen_core::UpdateInfo>,
    /// True while an update download/install is in flight.
    pub(crate) updating: bool,
    /// The update was held back as not signed by the team: by an unknown key
    /// (Some(Some(key))) or by none (Some(None)). The Update page asks.
    pub(crate) update_unsigned: Option<Option<String>>,
    /// Signing in to the platform, and who is signed in.
    pub(crate) account: account::AccountUi,
    /// Limen's vault: secrets for Limen and its modules.
    pub(crate) vault: vault::VaultUi,
    /// The user's own OpenPGP key, and the `gpg` it is used through.
    pub(crate) openpgp: openpgp::OpenPgpUi,
    /// A portable interpreter currently being installed (e.g. "Python"), if any.
    pub(crate) installing_runtime: Option<String>,
    /// Startup splash: the frame time it first rendered (set lazily on the first
    /// frame), and whether the ~2s animated intro has finished. Once done, the
    /// normal UI takes over.
    pub(crate) splash_start: Option<f64>,
    pub(crate) splash_done: bool,
    /// Whether the window has been centered + revealed yet (it's created hidden
    /// to avoid a dark startup flash).
    pub(crate) window_shown: bool,
    /// How many startup frames have pre-warmed the font atlas so far (warmed for
    /// the first several, after zoom/DPI settles, then stops).
    pub(crate) fonts_warm_frames: u32,
    /// Tab strip horizontal scroll state (single row; overflow → arrows + wheel).
    /// `scroll` is the current offset; `content_w`/`view_w` (from last frame) drive
    /// arrow visibility/enablement; `scroll_to` is a pending offset from an arrow.
    pub(crate) tab_scroll: f32,
    pub(crate) tab_content_w: f32,
    pub(crate) tab_view_w: f32,
    pub(crate) tab_scroll_to: Option<f32>,
    /// The title bar has no room for all it holds: it shows a menu button
    /// instead, and what it held — and the tabs — are in the left panel.
    pub(crate) bar_compact: bool,
    /// The width the title bar's row needs to show everything, as last
    /// measured while it did (0: not measured yet).
    pub(crate) bar_needs: f32,
    /// How much of that is the right-hand group (settings, account, the
    /// window's buttons).
    pub(crate) bar_right_w: f32,
    /// The left panel is open (it only exists while the bar is compact).
    pub(crate) nav_drawer: bool,
}

impl LimenApp {
    pub fn new(cc: &eframe::CreationContext<'_>, dirs: Vec<std::path::PathBuf>) -> Self {
        ui::apply_theme(&cc.egui_ctx);
        let animations = limen_core::Config::load()
            .map(|c| c.animations)
            .unwrap_or(true);
        ui::set_animations(animations);
        let alerts = limen_core::Config::load().map(|c| c.alerts).unwrap_or(true);
        ui::toast::set_enabled(alerts);
        // `ui` holds no catalog, so it does not know what to call the four
        // levels. It asks this, and asks again every frame — so a notice that is
        // already up follows a change of language.
        ui::toast::set_namer(|level| {
            i18n::t(match level {
                ui::toast::Level::Info => "toast.info",
                ui::toast::Level::Ok => "toast.ok",
                ui::toast::Level::Warning => "toast.warning",
                ui::toast::Level::Error => "toast.error",
            })
        });
        // Resolve the UI language: saved choice → OS locale → English.
        let language = limen_core::Config::load()
            .ok()
            .and_then(|c| c.language)
            .and_then(|code| i18n::Lang::from_code(&code))
            .unwrap_or_else(i18n::detect);
        i18n::set_locale(language);
        // Share it with the module host + registry (host.locale callback, and the
        // localized-description lookup when listing modules).
        limen_proto::locale::set(language.code());
        // Point the registry at ~/.limen for what it keeps of the website's
        // answers (the catalogue, with its ETag).
        limen_registry::set_registry_cache_dir(limen_core::paths::home());
        // Where the website is: the one place modules come from. Settings
        // that cannot be read are the defaults.
        limen_registry::set_website(limen_core::Config::load().unwrap_or_default().website_api());
        // The saved scale, as a percentage. Nothing saved (or a zero left by an
        // older settings file) means the unscaled 100%.
        let ui_scale = {
            let pct = limen_core::Config::load()
                .map(|c| c.ui_scale_percent)
                .unwrap_or(0);
            if pct == 0 { 100.0 } else { pct as f32 }
        };
        Self {
            worker: Worker::spawn(dirs),
            status: "starting modules…".to_string(),
            fatal: None,
            modules: Vec::new(),
            git_installed: HashSet::new(),
            git_meta: HashMap::new(),
            standing: HashMap::new(),
            organization: None,
            organization_open: false,
            workspace: limen_core::workspace::current(),
            workspaces: Vec::new(),
            unlisted: Vec::new(),
            workspaces_for: None,
            pending_switch: None,
            switch_asked: Default::default(),
            organizations: organizations_now(),
            pending_withdraw: None,
            withdraw_title: String::new(),
            not_owners: None,
            not_owners_open: false,
            name_taken: None,
            name_taken_title: String::new(),
            name_taken_text: None,
            migration: None,
            migration_text: None,
            migration_retry: false,
            available_updates: HashMap::new(),
            failed: HashMap::new(),
            stopped: HashMap::new(),
            altered: HashSet::new(),
            not_updated: HashMap::new(),
            report_pages: HashMap::new(),
            revoked: Vec::new(),
            revocation: None,
            revocation_open: false,
            pending_roll_back: None,
            roll_back_asked: Default::default(),
            pending_turn_on: None,
            turn_on_asked: Default::default(),
            revocation_later: HashSet::new(),
            trusted: HashSet::new(),
            favorites: limen_core::Config::load()
                .map(|c| c.favorites.into_iter().collect())
                .unwrap_or_default(),
            categories: limen_core::Config::load()
                .map(|c| {
                    c.categories
                        .into_iter()
                        .map(|(k, v)| (k, v.into_iter().collect()))
                        .collect()
                })
                .unwrap_or_default(),
            category_filter: None,
            official_only: false,
            new_category: String::new(),
            categories_revealed_at: None,
            vault_revealed_at: None,
            pending_action: None,
            pending_remove: None,
            unsigned_notice: false,
            unsigned_subject: None,
            optional_offer: None,
            optional_showing: None,
            optional_resume: None,
            loaded: HashSet::new(),
            met_cache: HashMap::new(),
            confirm_subject: None,
            detail_tabs: HashMap::new(),
            next_detail_id: 0,
            tabs: Vec::new(),
            active: 0,
            chrome: Tab::About,
            showing_chrome: true,
            view: None,
            view_error: None,
            inactive: None,
            panic_shown: None,
            panic_for: None,
            contested: Vec::new(),
            panic_open: false,
            panic_alive: false,
            consent_showing: None,
            quit_asking: false,
            quit_confirmed: false,
            content_rect: None,
            module_pages: HashMap::new(),
            due_auto: None,
            pending_confirm: None,
            confirm_showing: None,
            modal_stack: Vec::new(),
            modal_closing: None,
            inputs: HashMap::new(),
            output: String::new(),
            busy: false,
            busy_action: None,
            search: String::new(),
            filter: ModuleFilter::All,
            remote: Vec::new(),
            remote_error: None,
            remote_old: false,
            down_status: None,
            remote_loading: false,
            remote_fetched: false,
            installing: None,
            dev_tab: DevTab::DevMode,
            logs: std::collections::VecDeque::new(),
            log_autoscroll: true,
            dev_mode_on: false,
            dev_limen_path: String::new(),
            dev_modules_path: String::new(),
            ui_scale,
            // Resting at the saved scale: the first frame is drawn at the size
            // the application was left at, not zoomed into it.
            zoom: ui::Glide::resting(ui_scale),
            animations,
            alerts,
            language,
            page_at: None,
            about_revealed_at: None,
            settings_revealed_at: None,
            developer_revealed_at: None,
            changes_open: false,
            changes_alive: false,
            pending_notice: None,
            license_open: false,
            license_alive: false,
            module_reveal: None,
            file_pick: mpsc::channel(),
            shown_dev_tab: DevTab::DevMode,
            modules_revealed_at: None,
            shown_filter: ModuleFilter::All,
            remote_arrivals: HashMap::new(),
            removing: HashMap::new(),
            update: None,
            updating: false,
            update_unsigned: None,
            account: account::AccountUi::new(&cc.egui_ctx),
            vault: vault::VaultUi::new(&cc.egui_ctx),
            openpgp: openpgp::OpenPgpUi::new(&cc.egui_ctx),
            installing_runtime: None,
            splash_start: None,
            splash_done: false,
            window_shown: false,
            fonts_warm_frames: 0,
            tab_scroll: 0.0,
            tab_content_w: 0.0,
            tab_view_w: 0.0,
            tab_scroll_to: None,
            bar_compact: false,
            bar_needs: 0.0,
            bar_right_w: 0.0,
            nav_drawer: false,
        }
    }

    /// What the content area is showing: one of Limen's own pages, or the
    /// active tab. Named for the tab because that is what it was for most of
    /// the app's life, and everything that draws from it asks the same question.
    pub(crate) fn active_tab(&self) -> Option<Tab> {
        if self.showing_chrome {
            return Some(self.chrome.clone());
        }
        self.tabs.get(self.active).cloned()
    }

    /// Show one of Limen's own pages. Opens no tab: the nav is a place to go,
    /// not a session to keep.
    pub(crate) fn show_chrome(&mut self, tab: Tab) {
        // Put the module page away *before* the switch, while `active_tab` still
        // names the tab it belongs to — afterwards it names a chrome page, and
        // the page would be dropped instead of stored.
        self.stash_page();
        self.chrome = tab;
        self.showing_chrome = true;
        self.restore_page("");
    }

    /// Bring the tab at `index` back to the screen.
    pub(crate) fn show_tab(&mut self, index: usize) {
        if index >= self.tabs.len() || (!self.showing_chrome && index == self.active) {
            return;
        }
        self.stash_page();
        self.showing_chrome = false;
        self.active = index;
        match self.active_tab() {
            Some(Tab::Module(name)) => {
                self.restore_page(&name);
                self.resume_page();
            }
            // A tab of its own that was polling something picks its loop up
            // again, as a module tab does: its step was let go when it was left.
            Some(Tab::Detail { id }) => {
                self.restore_page("");
                if let Some(a) = self
                    .detail_tabs
                    .get(&id)
                    .and_then(|t| t.view.as_ref())
                    .and_then(|v| v.auto.clone())
                    && resumes(&a)
                {
                    self.chain(a);
                }
            }
            // Not a module tab: leave the fields empty rather than showing the
            // last module's view behind a Settings page.
            _ => self.restore_page(""),
        }
    }

    /// Lift the page currently in the fields out of them.
    pub(crate) fn take_page(&mut self) -> ModulePage {
        ModulePage {
            view: self.view.take(),
            view_error: self.view_error.take(),
            inactive: self.inactive.take(),
            modal_stack: std::mem::take(&mut self.modal_stack),
            modal_closing: self.modal_closing.take(),
            inputs: std::mem::take(&mut self.inputs),
            output: std::mem::take(&mut self.output),
            busy: std::mem::take(&mut self.busy),
            busy_action: self.busy_action.take(),
        }
    }

    /// Put a page into the fields, which is what the frame draws from.
    pub(crate) fn put_page(&mut self, p: ModulePage) {
        self.view = p.view;
        self.view_error = p.view_error;
        self.inactive = p.inactive;
        self.modal_stack = p.modal_stack;
        self.modal_closing = p.modal_closing;
        self.inputs = p.inputs;
        self.output = p.output;
        self.busy = p.busy;
        self.busy_action = p.busy_action;
    }

    /// Put the active module tab's state away, ready for another to take the
    /// fields.
    pub(crate) fn stash_page(&mut self) {
        let from = match self.active_tab() {
            Some(Tab::Module(name)) => Some(name),
            _ => None,
        };
        let cur = self.take_page();
        let next = swap_page(cur, &mut self.module_pages, from.as_deref(), None);
        self.put_page(next);
    }

    /// Take back what a module tab was showing, or start it empty.
    pub(crate) fn restore_page(&mut self, name: &str) {
        let cur = self.take_page();
        let to = (!name.is_empty()).then_some(name);
        let next = swap_page(cur, &mut self.module_pages, None, to);
        self.put_page(next);
    }

    /// The one door every tab change goes through, so a module tab's state is
    /// always put away before another takes the fields.
    pub(crate) fn activate(&mut self, index: usize) {
        self.show_tab(index);
    }

    /// Open `tab` (focus it if already open, else append), and activate it.
    pub(crate) fn open_tab(&mut self, tab: Tab) {
        // One of Limen's own pages is shown, never opened: it has no session to
        // keep and nothing to close.
        if tab.is_chrome() {
            self.show_chrome(tab);
            return;
        }
        match self.tabs.iter().position(|t| *t == tab) {
            Some(i) => self.show_tab(i),
            None => {
                self.stash_page();
                self.showing_chrome = false;
                self.tabs.push(tab);
                self.active = self.tabs.len() - 1;
                match self.active_tab() {
                    Some(Tab::Module(name)) => {
                        self.restore_page(&name);
                        self.resume_page();
                    }
                    _ => self.restore_page(""),
                }
            }
        }
    }

    /// Drop a detail tab and the tab holding it, wherever it sits.
    pub(crate) fn close_detail(&mut self, id: u64) {
        self.detail_tabs.remove(&id);
        if let Some(at) = self.tabs.iter().position(|t| *t == Tab::Detail { id }) {
            self.close_tab(at);
        }
    }

    /// Close the tab at `index`.
    pub(crate) fn close_tab(&mut self, index: usize) {
        if index >= self.tabs.len() {
            return;
        }
        // Free a tab's stored view when it closes.
        match &self.tabs[index] {
            Tab::Detail { id } => {
                self.detail_tabs.remove(id);
            }
            Tab::Module(name) => {
                self.module_pages.remove(name);
                // Closing the tab you are looking at also clears the fields, or
                // its view would linger under the next one.
                if index == self.active {
                    self.view = None;
                    self.view_error = None;
                    self.modal_stack.clear();
                    self.modal_closing = None;
                    self.inputs.clear();
                    self.output.clear();
                    self.busy = false;
                    self.busy_action = None;
                }
            }
            _ => {}
        }
        self.tabs.remove(index);
        // The last session closed: back to whichever of Limen's own pages the
        // nav last had, rather than an empty screen with nothing to click.
        if self.tabs.is_empty() {
            self.showing_chrome = true;
        }
        let was = self.active;
        if self.active >= self.tabs.len() {
            self.active = self.tabs.len().saturating_sub(1);
        } else if self.active > index {
            self.active -= 1;
        }
        // Closing a tab lands you on another one, which has to be given its own
        // state back just as switching to it would.
        if was != self.active || was == index {
            match self.active_tab() {
                Some(Tab::Module(name)) => {
                    self.restore_page(&name);
                    self.resume_page();
                }
                _ => self.restore_page(""),
            }
        }
    }

    /// Take the next step of a chain — now, or after the pause it asked for.
    pub(crate) fn chain(&mut self, auto: ui::AutoAction) {
        self.chain_from(auto, None);
    }

    /// The same, for a step asked for by the screen of pop-up `popup`.
    pub(crate) fn chain_from(&mut self, auto: ui::AutoAction, popup: Option<String>) {
        let wait = auto.every_ms;
        let invoke = auto.into_invoke();
        if wait == 0 {
            self.dispatch(invoke);
            return;
        }
        self.due_auto = Some(PendingStep {
            tab: self.active_tab(),
            invoke,
            when: std::time::Instant::now() + std::time::Duration::from_millis(wait),
            popup,
        });
    }

    /// Whatever the chain is waiting to do, once it is time. Returns how long
    /// is left to wait, so the frame can ask to be drawn again then.
    pub(crate) fn due_now(&mut self) -> Option<std::time::Duration> {
        let active = self.active_tab();
        // A step a pop-up asked for is not taken once the pop-up has gone.
        if let Some(id) = self.due_auto.as_ref().and_then(|s| s.popup.as_deref())
            && !self.modal_stack.iter().any(|v| v.modal.as_deref() == Some(id))
        {
            self.due_auto = None;
            return None;
        }
        match take_due(&mut self.due_auto, std::time::Instant::now(), active.as_ref()) {
            Due::Wait(left) => Some(left),
            Due::Run(invoke) => {
                self.dispatch(invoke);
                None
            }
            Due::Idle | Due::Dropped => None,
        }
    }

    /// Pick up a chain the tab was in the middle of.
    ///
    /// A view that carries an `auto` was polling something — a scan, an install.
    /// Restoring it puts the picture back but not the loop, so the loop is
    /// started again; otherwise a scan left running in one tab would be frozen
    /// mid-progress on return.
    pub(crate) fn resume_page(&mut self) {
        if let Some(a) = self.view.as_ref().and_then(|v| v.auto.clone()) {
            if !resumes(&a) {
                return;
            }
            self.chain(a);
        }
    }

    /// The user chose `module` to run, of the modules that provide
    /// `capabilities`: kept in the settings, and the modules are started
    /// again so that it is the one that does.
    pub(crate) fn prefer_module(&mut self, module: &str, capabilities: &[String]) {
        if let Ok(mut cfg) = limen_core::Config::load() {
            for capability in capabilities {
                cfg.providers.insert(capability.clone(), module.to_string());
            }
            if let Err(e) = cfg.save() {
                self.push_log(format!(
                    "[modules] the choice of {module} was not saved: {e:#}"
                ));
                return;
            }
            self.push_log(format!(
                "[modules] {module} runs from now on, for {}",
                capabilities.join(", ")
            ));
            self.worker.send(Command::Reload);
        }
    }

    /// Persist the current UI scale to settings.json (without clobbering others).
    pub(crate) fn save_ui_scale(&self) {
        if let Ok(mut cfg) = limen_core::Config::load() {
            cfg.ui_scale_percent = self.ui_scale.round() as u32;
            let _ = cfg.save();
        }
    }

    /// Persist the animations toggle to settings.json (without clobbering others).
    /// Star or unstar a module, and write it to settings immediately.
    ///
    /// Persisted on the spot rather than on exit: the app can be closed by the
    /// window button, by a crash, or by the updater swapping the binary out from
    /// under it, and a preference that only survives a tidy exit is one the user
    /// will eventually lose without ever knowing why.
    ///
    /// The stored list is rebuilt from the set, so its order is not meaningful —
    /// sorted on write only so the file does not churn between saves.
    pub(crate) fn toggle_favorite(&mut self, name: &str) {
        if !self.favorites.remove(name) {
            self.favorites.insert(name.to_string());
        }
        if let Ok(mut cfg) = limen_core::Config::load() {
            let mut list: Vec<String> = self.favorites.iter().cloned().collect();
            list.sort();
            cfg.favorites = list;
            let _ = cfg.save();
        }
    }

    /// Write the categories back to settings.
    ///
    /// Called by every mutation below rather than on exit, for the same reason
    /// the stars are: the app can be closed by the window button, by a crash, or
    /// by the updater swapping the binary out, and a preference that only
    /// survives a tidy exit is one the user eventually loses without knowing why.
    fn save_categories(&self) {
        if let Ok(mut cfg) = limen_core::Config::load() {
            cfg.categories = self
                .categories
                .iter()
                .map(|(k, v)| (k.clone(), v.iter().cloned().collect()))
                .collect();
            let _ = cfg.save();
        }
    }

    /// Put `module` in `category`, or take it out if it is already there.
    /// Creates the category if it does not exist yet.
    pub(crate) fn toggle_category(&mut self, module: &str, category: &str) {
        let members = self.categories.entry(category.to_string()).or_default();
        if !members.remove(module) {
            members.insert(module.to_string());
        }
        self.save_categories();
    }

    /// Create an empty category.
    ///
    /// A name already in use is not an error and not a second category: the
    /// existing one is left as it is, which is what somebody typing a name they
    /// have used before means.
    pub(crate) fn create_category(&mut self, name: &str) {
        let name = name.trim();
        if name.is_empty() {
            return;
        }
        self.categories.entry(name.to_string()).or_default();
        self.save_categories();
    }

    /// Delete a category. The modules in it are untouched — a category is a way
    /// of looking at them, not something they belong to.
    pub(crate) fn delete_category(&mut self, name: &str) {
        self.categories.remove(name);
        if self.category_filter.as_deref() == Some(name) {
            // The page was showing this category; leave it showing everything
            // rather than an empty list filtered by something gone.
            self.category_filter = None;
        }
        self.save_categories();
    }

    pub(crate) fn save_animations(&self) {
        if let Ok(mut cfg) = limen_core::Config::load() {
            cfg.animations = self.animations;
            let _ = cfg.save();
        }
    }

    pub(crate) fn save_alerts(&self) {
        if let Ok(mut cfg) = limen_core::Config::load() {
            cfg.alerts = self.alerts;
            let _ = cfg.save();
        }
    }

    /// Apply the chosen language globally and persist it to settings.json.
    ///
    /// The host's own chrome re-renders from the catalogue every frame, so it
    /// follows immediately. A module's screen does not: it is a stored view of
    /// strings the module already translated, and it only changes language when
    /// the module is asked again. So every cached view is dropped and the module
    /// on screen is re-asked — otherwise the app sits in two languages at once
    /// until something happens to invoke it.
    pub(crate) fn save_language(&mut self) {
        // Not `set_locale`: the change is played out on screen, the old text
        // erased and the new text typed in its place.
        i18n::switch_to(self.language);
        limen_proto::locale::set(self.language.code());
        if let Ok(mut cfg) = limen_core::Config::load() {
            cfg.language = Some(self.language.code().to_string());
            let _ = cfg.save();
        }

        // Tabs that are not on screen: drop what they were showing, so each is
        // rebuilt in the new language when it is next opened.
        self.module_pages.clear();

        // Tabs of their own keep the screen they were given — unless it says how
        // to ask for it again, in which case it is asked, in the new language.
        // One that does not say is left as it is: it may be the answer to an
        // action, and asking again would repeat the action.
        for (id, redraw) in redraws(&self.detail_tabs) {
            if let Some(tab) = self.detail_tabs.get_mut(&id) {
                tab.busy = true;
            }
            self.worker.send(Command::Run {
                tag: RunTag::Detail { id },
                capability: redraw.capability,
                method: redraw.method,
                params: serde_json::Value::Object(redraw.args),
            });
        }

        // The tab on screen: ask its module for its view again. `ui` is a
        // module's landing screen, so this returns the user to it — a language
        // change is rare and deliberate, and a screen half in the old language
        // is worse than starting a module over.
        if let Some(Tab::Module(name)) = self.active_tab() {
            self.view = None;
            self.view_error = None;
            self.modal_stack.clear();
            self.modal_closing = None;
            self.output.clear();
            self.busy = false;
            self.busy_action = None;
            self.select_module(name);
        }
    }

    /// The vault has just opened: the GitHub token an older Limen kept in
    /// it is erased. Nothing asks GitHub any more, and a secret nobody uses
    /// is not one to keep. (The copy in the settings file goes when the
    /// settings are read.)
    pub(crate) fn forget_github_token(&mut self) {
        self.vault
            .forget_limen_secret(crate::app::pages::GITHUB_TOKEN);
    }

    /// Apply any path the user chose in a file dialog to its widget's input.
    pub(crate) fn drain_file_picks(&mut self) {
        while let Ok((id, path)) = self.file_pick.1.try_recv() {
            self.inputs.insert(id, path);
        }
    }

    /// Run a pending Browse request from a [`ui::Widget::File`].
    ///
    /// `rfd`'s dialog blocks until the user answers it, which would freeze the
    /// render loop — so it goes on its own thread and the result comes back
    /// through `file_pick`. A cancelled dialog simply sends nothing.
    pub(crate) fn serve_browse_request(&mut self, ctx: &egui::Context) {
        let req: Option<(String, bool)> = ctx.data_mut(|d| {
            let id = ui::browse_request_id();
            let v = d.get_temp::<(String, bool)>(id);
            if v.is_some() {
                d.remove::<(String, bool)>(id);
            }
            v
        });
        let Some((id, directory)) = req else { return };
        let tx = self.file_pick.0.clone();
        let start = self.inputs.get(&id).cloned().unwrap_or_default();
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            let mut dlg = rfd::FileDialog::new();
            // Reopen where the last pick left off, when that path still exists.
            let at = std::path::Path::new(&start);
            if let Some(dir) = at.parent().filter(|p| p.is_dir()) {
                dlg = dlg.set_directory(dir);
            }
            let picked = if directory {
                dlg.pick_folder()
            } else {
                dlg.pick_file()
            };
            if let Some(p) = picked {
                let _ = tx.send((id, p.display().to_string()));
                // The dialog stole focus; wake the app so the new path paints.
                ctx.request_repaint();
            }
        });
    }

    /// Draw the removal confirmation and report the name once the user agrees.
    ///
    /// Called every frame, not only while something is pending: the dialog
    /// animates itself out, and it can only do that if it is still being drawn
    /// after the answer. `confirm_subject` holds the name for those last frames,
    /// or the box would blink empty as it leaves.
    pub(crate) fn confirmed_removal(&mut self, ctx: &egui::Context) -> Option<String> {
        // Show what the user recognises — the module's display name, localized —
        // rather than the identifier they never chose.
        if let Some(name) = &self.pending_remove {
            let shown = self
                .modules
                .iter()
                .find(|m| &m.name == name)
                .map(|m| localized_name(ctx, m))
                .unwrap_or_else(|| name.clone());
            self.confirm_subject = Some(shown);
        }
        let answer = ui::confirm_dialog(
            ctx,
            "removal",
            self.pending_remove.is_some(),
            &i18n::t("confirm.remove_title"),
            self.confirm_subject.as_deref(),
            &i18n::t("confirm.remove_yes"),
            &i18n::t("confirm.cancel"),
            self.content_rect,
        );
        match answer {
            Some(true) => self.pending_remove.take(),
            Some(false) => {
                self.pending_remove = None;
                None
            }
            None => None,
        }
    }

    /// Draw the refusal of a module whose name another repository's module
    /// holds, and report the installed one's name once the user says to
    /// remove it. Called every frame, as the removal's is.
    pub(crate) fn confirmed_taken(&mut self, ctx: &egui::Context) -> Option<String> {
        let answer = ui::confirm_dialog(
            ctx,
            "name_taken",
            self.name_taken.is_some(),
            &self.name_taken_title,
            self.name_taken_text.as_deref(),
            &i18n::t("confirm.taken_yes"),
            &i18n::t("confirm.cancel"),
            self.content_rect,
        );
        match answer {
            Some(true) => self.name_taken.take(),
            Some(false) => {
                self.name_taken = None;
                None
            }
            None => None,
        }
    }

    /// Draw what the move of an older Limen's modules has to say, and report
    /// `true` once the user says to try it again — without restarting Limen.
    /// Called every frame, as the removal's is.
    pub(crate) fn confirmed_migration(&mut self, ctx: &egui::Context) -> bool {
        let yes = if self.migration_retry {
            "migration.retry"
        } else {
            "migration.ok"
        };
        let answer = ui::confirm_dialog(
            ctx,
            "migration",
            self.migration.is_some(),
            &i18n::t("migration.title"),
            self.migration_text.as_deref(),
            &i18n::t(yes),
            &i18n::t("migration.later"),
            self.content_rect,
        );
        match answer {
            Some(said) => self
                .migration
                .take()
                .is_some_and(|(_, retry)| said && retry),
            None => false,
        }
    }

    /// Draw the question about an organization, and what was asked for
    /// with the user's agreement once they give it. "No" — the button, Esc,
    /// the close control, Enter — keeps nothing and installs nothing.
    /// Called every frame, so that it can fade out.
    pub(crate) fn agreed_organization(
        &mut self,
        ctx: &egui::Context,
    ) -> Option<(String, limen_registry::Agreement)> {
        let asking = self.organization.as_ref().map(|(_, _, asking)| asking);
        let answer = organization_dialog(ctx, self.organization_open, asking, self.content_rect);
        let agreed = match answer {
            Some(yes) => {
                self.organization_open = false;
                let (asked, question, _) = self.organization.as_ref()?;
                if !yes {
                    self.push_log(format!(
                        "[modules] {} was not installed: declined",
                        question.module
                    ));
                    return None;
                }
                Some((asked.clone(), agreement(question)))
            }
            None => None,
        };
        // A module refused as not its organization's: told, not asked.
        let (title, text) = match &self.not_owners {
            Some((title, text)) => (title.as_str(), Some(text.as_str())),
            None => ("", None),
        };
        let closed = ui::notice_dialog(
            ctx,
            "not_the_owners",
            self.not_owners_open,
            title,
            text,
            &i18n::t("confirm.unsigned_close"),
            self.content_rect,
        );
        if closed {
            self.not_owners_open = false;
        }
        agreed
    }

    /// The Settings page's "take back" was pressed for the organization
    /// with this workspace id: asked about first.
    pub(crate) fn ask_withdrawal(&mut self, id: String) {
        let name = self
            .organizations
            .agreed
            .iter()
            .find(|org| org.id == id)
            .map(|org| org.organization.name.clone())
            .unwrap_or_else(|| id.clone());
        self.withdraw_title = i18n::t("settings.organizations_ask").replace("{name}", &name);
        self.pending_withdraw = Some(id);
    }

    /// Draw the question about taking an agreement back, and take it back
    /// on a yes: the organization and its confirmed keys are forgotten,
    /// its modules stay. Called every frame, so that it can fade out.
    pub(crate) fn withdrawal_frame(&mut self, ctx: &egui::Context) {
        let answer = ui::confirm_dialog(
            ctx,
            "withdraw_organization",
            self.pending_withdraw.is_some(),
            &self.withdraw_title,
            Some(&i18n::t("settings.organizations_ask_text")),
            &i18n::t("settings.organizations_take_back"),
            &i18n::t("confirm.cancel"),
            self.content_rect,
        );
        let Some(yes) = answer else {
            return;
        };
        let Some(id) = self.pending_withdraw.take() else {
            return;
        };
        if !yes {
            return;
        }
        let registry = limen_registry::Registry::new(limen_core::paths::home());
        match registry.withdraw(&id) {
            Ok(gone) => {
                let o = &gone.organization;
                self.status = format!("the agreement with {} is taken back", o.name);
                self.push_log(format!(
                    "[modules] the agreement with {} ({}) was taken back; still installed: {}",
                    o.name,
                    o.slug,
                    gone.modules.join(", ")
                ));
            }
            Err(e) => {
                self.status = format!("the agreement was not taken back: {e:#}");
                self.push_log(format!("[modules] {}", self.status));
            }
        }
        self.organizations = organizations_now();
    }

    /// Draw the notice of modules that were refused as not signed by the
    /// team. There is nothing to answer: it says which, and what to do with
    /// a module of one's own. Called every frame, as the removal's question
    /// is, so that it can fade out.
    pub(crate) fn unsigned_frame(&mut self, ctx: &egui::Context) {
        let closed = ui::notice_dialog(
            ctx,
            "unsigned_modules",
            self.unsigned_notice,
            &i18n::t("confirm.unsigned_title"),
            self.unsigned_subject.as_deref(),
            &i18n::t("confirm.unsigned_close"),
            self.content_rect,
        );
        if closed {
            self.unsigned_notice = false;
        }
    }

    /// Recompute which sensitive modules the user has granted (trusted at their
    /// current digest). Cheap enough to run on module load / after a grant.
    /// The module that provides `capability`, if any.
    pub(crate) fn module_of(&self, capability: &str) -> Option<&ModuleSpec> {
        self.modules
            .iter()
            .find(|m| m.capabilities.iter().any(|c| c == capability))
    }

    /// Does this action invoke an elevated method on a module the user hasn't
    /// granted yet? If so, it needs a consent prompt first.
    pub(crate) fn action_needs_consent(&self, a: &ui::Action) -> bool {
        match self.module_of(&a.capability) {
            Some(m) => {
                m.permissions.method_needs_consent(&a.method) && !self.trusted.contains(&m.name)
            }
            None => false,
        }
    }

    /// Grant a module its declared permissions: pin trust to its current digest,
    /// persist, and update the cached trusted set. Returns success.
    pub(crate) fn grant_trust(&mut self, name: &str) -> bool {
        let Some(spec) = self.modules.iter().find(|m| m.name == name) else {
            return false;
        };
        let Ok(digest) = limen_registry::digest_dir(&spec.cwd) else {
            return false;
        };
        let mut trust =
            limen_registry::TrustStore::load(&limen_core::paths::home()).unwrap_or_default();
        trust.approve_version(name, &spec.version, &digest);
        if trust.save(&limen_core::paths::home()).is_ok() {
            self.trusted.insert(name.to_string());
            true
        } else {
            false
        }
    }

    pub(crate) fn push_log(&mut self, line: String) {
        self.logs.push_back(line);
        while self.logs.len() > LOG_CAP {
            self.logs.pop_front();
        }
    }

    /// The list of modules there are to install, to take an answer in.
    fn listing(&mut self) -> remote::Listing<'_> {
        remote::Listing {
            modules: &mut self.remote,
            arrivals: &mut self.remote_arrivals,
            old: &mut self.remote_old,
            problem: &mut self.remote_error,
        }
    }

    pub(crate) fn drain_events(&mut self, now: f64) {
        while let Ok(evt) = self.worker.rx.try_recv() {
            match evt {
                Event::Ready(snap) | Event::Modules(snap) => {
                    // An install may have been the user's yes to somebody.
                    self.organizations = organizations_now();
                    self.modules = snap.specs;
                    self.git_installed = snap.git_installed.into_iter().collect();
                    self.git_meta = snap.git_meta;
                    self.standing = snap.standing;
                    self.failed = snap.failed;
                    self.stopped = snap.stopped;
                    self.altered = snap.altered;
                    self.not_updated = snap.not_updated;
                    self.report_pages = snap.report;
                    // Installed or removed: under which workspaces
                    // modules are may have changed.
                    self.keep_unlisted();
                    self.contested = snap.contested;
                    // Trust was digested on the worker thread — just take the result.
                    self.trusted = snap.trusted.into_iter().collect();
                    self.loaded = snap.loaded.into_iter().collect();
                    self.met_cache.clear();
                    // A reload follows a completed install/remove — clear the spinner.
                    self.installing = None;
                    self.status = format!("{} module(s) loaded", self.modules.len());
                }
                Event::Workspaces(Ok(list)) => {
                    self.workspaces = list;
                    self.keep_unlisted();
                }
                Event::Workspaces(Err(no)) => {
                    // The switcher keeps what it has: the current one, and
                    // "no workspace".
                    self.push_log(format!("[workspace] the workspaces were not listed: {no}"));
                }
                Event::NoWorkspaceList { workspace, why } => {
                    use limen_registry::MemberError;
                    let key = match &why {
                        MemberError::AccessEnded => "workspace.no_access",
                        MemberError::NotSignedIn(_) | MemberError::SignedOut => {
                            "workspace.signed_out"
                        }
                        // Not the window's: it never asks with a key.
                        MemberError::KeyRefused => "workspace.not_listed",
                        MemberError::Web(_) => "workspace.not_listed",
                    };
                    let text = i18n::t(key).replace("{name}", &workspace);
                    self.push_log(format!("[workspace] {workspace}: {why}"));
                    self.pending_notice = Some((ui::toast::Level::Warning, text));
                }
                Event::OrganizationQuestion { asked, question } => {
                    self.push_log(format!("[modules] {question}"));
                    let asking = asking(&question);
                    self.organization = Some((asked, question, asking));
                    self.organization_open = true;
                }
                Event::NotTheOwners(refused) => {
                    self.push_log(format!("[modules] {refused}"));
                    let owner = refused.module.split('/').next().unwrap_or_default();
                    self.not_owners = Some((
                        i18n::t("organization.refused_title").replace("{slug}", owner),
                        format!(
                            "{} {}\n\n{}\n\n{}",
                            refused.module,
                            refused.version,
                            refused.why,
                            i18n::t("organization.refused_hint").replace("{slug}", owner)
                        ),
                    ));
                    self.not_owners_open = true;
                }
                Event::NameTaken { name, installed, wanted } => {
                    self.name_taken_title = i18n::t("confirm.taken_title").replace("{name}", &name);
                    self.name_taken_text = Some(
                        i18n::t("confirm.taken_text").replace("{installed}", &installed).replace("{wanted}", &wanted),
                    );
                    self.name_taken = Some(name);
                }
                Event::ModulesUnsigned { modules } => {
                    // One line per module: which, where from, and what is
                    // wrong with it.
                    let lines: Vec<String> = modules
                        .iter()
                        .map(|m| {
                            let what = match &m.unknown_key {
                                Some(key) => i18n::t("confirm.unsigned_unknown").replace("{key}", key),
                                None => i18n::t("confirm.unsigned_none"),
                            };
                            if m.repo.is_empty() {
                                format!("{} {} — {what}", m.name, m.version)
                            } else {
                                format!("{} {} ({}) — {what}", m.name, m.version, m.repo)
                            }
                        })
                        .collect();
                    self.push_log(format!(
                        "[modules] refused, not signed by the Barracuda team: {}",
                        lines.join("; ")
                    ));
                    self.unsigned_subject = Some(format!(
                        "{}\n\n{}",
                        lines.join("\n"),
                        i18n::t("confirm.unsigned_hint")
                    ));
                    self.unsigned_notice = true;
                }
                Event::OptionalDone { restarted, error } => {
                    if let Some(e) = &error {
                        self.status = format!("install failed: {e}");
                        self.push_log(format!("[modules] optional install failed: {e}"));
                    }
                    // Run from the frame, where every other pressed button is:
                    // it may still have a question or a consent to ask.
                    self.optional_resume = self.optional_done(&restarted, error);
                }
                // The worker has moved: the modules it sends next are the
                // workspace's. Nothing to do here but say so.
                Event::InWorkspace(to) => {
                    self.push_log(format!(
                        "[workspace] the modules run as {} has them",
                        to.map(|w| w.name)
                            .unwrap_or_else(|| "no workspace".to_string())
                    ));
                }
                Event::Revoked(shown) => self.revoked_now(shown),
                Event::ModuleUpdates(map) => {
                    self.available_updates = map;
                }
                Event::NotUpdated(marks) => {
                    self.not_updated = marks;
                    self.keep_unlisted();
                }
                Event::RuntimeInstalling(rt) => {
                    self.installing_runtime = rt;
                }
                Event::RemoteFound(m) => self.listing().found(m, now),
                Event::RemoteRemembered(listed) => self.listing().remembered(listed),
                Event::RemoteDone(result) => {
                    self.remote_loading = false;
                    if let Err(why) = &result {
                        self.push_log(format!("[modules] no list from the website: {why:?}"));
                    }
                    self.listing().done(result);
                }
                Event::WebsiteDown { name, update, why } => {
                    let key = match (&why, update) {
                        (crate::worker::NoAnswer::Busy, false) => "modules.busy_install",
                        (crate::worker::NoAnswer::Busy, true) => "modules.busy_update",
                        (_, false) => "modules.down_install",
                        (_, true) => "modules.down_update",
                    };
                    self.down_status = Some(i18n::t(key).replace("{name}", &name));
                    self.listing().website_down(why);
                }
                Event::RunDone { tag, result } => match tag {
                    RunTag::Ui { module } => {
                        // A result for a tab the user has since left still has to
                        // land: its tab keeps its own state now, and dropping it
                        // would leave that tab waiting on a view that already
                        // arrived — and, because it would still look busy, never
                        // ask for another.
                        if self.active_tab() != Some(Tab::Module(module.clone())) {
                            let page = self.module_pages.entry(module).or_default();
                            page.busy = false;
                            match result {
                                Ok(v) => match serde_json::from_value::<ui::View>(v) {
                                    Ok(view) => {
                                        // Stored, not chained: a background tab's
                                        // `auto` loop resumes when it is next
                                        // shown (see `resume_page`).
                                        page.view = Some(view);
                                        page.view_error = None;
                                    }
                                    Err(e) => {
                                        page.view_error = Some(format!("invalid UI spec: {e}"))
                                    }
                                },
                                Err(e) => {
                                    if let Some(detail) = rpc::panic_detail(&e) {
                                        page.inactive =
                                            Some(Inactive::Panicked(detail.to_string()));
                                    }
                                    page.view_error = Some(e);
                                }
                            }
                            return;
                        }
                        if self.active_tab() == Some(Tab::Module(module)) {
                            self.busy = false;
                            match result {
                                Ok(v) => match serde_json::from_value::<ui::View>(v) {
                                    Ok(view) => {
                                        let auto = view.auto.clone();
                                        let popup = view.modal.clone();
                                        self.accept_view(view);
                                        // Chain the next step, if the view asked for one.
                                        if let Some(a) = auto {
                                            self.chain_from(a, popup);
                                        }
                                    }
                                    Err(e) => {
                                        self.view_error = Some(format!("invalid UI spec: {e}"));
                                    }
                                },
                                Err(e) => {
                                    self.note_panic(&e);
                                    self.view_error = Some(if e.contains("unknown method") {
                                        "This module does not provide a UI.".to_string()
                                    } else {
                                        e
                                    });
                                }
                            }
                        }
                    }
                    RunTag::Action { module } => {
                        // The tab that asked is no longer the tab on screen.
                        // Its answer belongs to it: stored, and not chained —
                        // a loop picks itself up when its tab is next shown
                        // (see `resume_page`), exactly as a `Ui` answer does.
                        if let Landing::Stored(name) =
                            answer_lands(module.as_deref(), self.active_tab().as_ref())
                        {
                            let page = self.module_pages.entry(name).or_default();
                            page.busy = false;
                            if let Ok(v) = result
                                && v.get("widgets").is_some()
                                && let Ok(view) = serde_json::from_value::<ui::View>(v)
                            {
                                page.view = Some(view);
                                page.view_error = None;
                            }
                            return;
                        }
                        self.busy = false;
                        self.busy_action = None;
                        match result {
                            // A method may return a *view* (object with "widgets")
                            // to re-render the module UI in place (e.g. Refresh /
                            // Search). Otherwise the result is shown as output.
                            Ok(v) if v.get("widgets").is_some() => {
                                match serde_json::from_value::<ui::View>(v) {
                                    Ok(view) => {
                                        let auto = view.auto.clone();
                                        let popup = view.modal.clone();
                                        self.accept_view(view);
                                        self.output.clear();
                                        // Chain the next step, if the view asked for one.
                                        if let Some(a) = auto {
                                            self.chain_from(a, popup);
                                        }
                                    }
                                    Err(e) => self.output = format!("invalid view: {e}"),
                                }
                            }
                            // A null result is a fire-and-forget acknowledgement
                            // (e.g. "open path") — nothing to show in the Result pane.
                            Ok(v) if v.is_null() => self.output.clear(),
                            Ok(v) => {
                                self.output = serde_json::to_string_pretty(&v)
                                    .unwrap_or_else(|e| e.to_string())
                            }
                            Err(e) => {
                                self.note_panic(&e);
                                self.output = format!("error: {e}");
                            }
                        }
                        self.status = "done".to_string();
                    }
                    RunTag::Detail { id } => {
                        // The step a screen in this tab asks to be taken next,
                        // and the pop-up that asked, when it was one.
                        let mut next: Option<ui::AutoAction> = None;
                        let mut popup: Option<String> = None;
                        // Whether a screen (not a pop-up) landed in the tab.
                        let mut landed = false;
                        // Fill the detail tab, if it's still open.
                        let Some(tab) = self.detail_tabs.get_mut(&id) else {
                            return;
                        };
                        tab.busy = false;
                        match result {
                            Ok(v) => match serde_json::from_value::<ui::View>(v) {
                                Ok(view) => {
                                    tab.error = None;
                                    // A view that says it is a pop-up is one
                                    // wherever it was asked for. Put in place of
                                    // the tab's screen it would replace the very
                                    // thing it is meant to stand over — a row's
                                    // details covering the table they came from.
                                    // The pop-up layer is drawn over whichever
                                    // tab is showing, so it belongs there.
                                    if view.modal.is_some() {
                                        // A tab opened *for this call* has
                                        // nothing else to show, and a pop-up is
                                        // not shown in a tab — so the tab it
                                        // was given is an empty one that
                                        // outlives the pop-up, drawing
                                        // "Loading…" for as long as it is left
                                        // open. It goes. A pop-up answering
                                        // into a tab that already had a screen
                                        // (a row's action inside a detail view)
                                        // leaves that screen alone.
                                        let empty = tab.view.is_none();
                                        // A pop-up polls like a screen does —
                                        // a list of scans in progress, say —
                                        // and here it was shown once and never
                                        // asked again.
                                        if !empty {
                                            next = view.auto.clone();
                                            popup = view.modal.clone();
                                        }
                                        self.accept_view(view);
                                        if empty {
                                            self.close_detail(id);
                                        }
                                    } else {
                                        if !view.title.is_empty() {
                                            tab.title = view.title.clone();
                                        }
                                        next = view.auto.clone();
                                        landed = true;
                                        tab.view = Some(view);
                                    }
                                }
                                Err(e) => tab.error = Some(format!("invalid view: {e}")),
                            },
                            Err(e) => {
                                tab.error = Some(format!("error: {e}"));
                                // A row's details come from the same handler as
                                // the screen they were opened from, so a panic
                                // here retires the module just the same — the
                                // detail tab keeps its own message.
                                self.note_panic(&e);
                            }
                        }
                        // A screen in a tab of its own polls like any other:
                        // without this, one that said "reading…, ask me again"
                        // was never asked, and sat there until clicked. Only
                        // while its tab is on screen — off screen, the loop
                        // resumes when the tab is shown (see `show_tab`).
                        let here = self.active_tab() == Some(Tab::Detail { id });
                        // A screen arriving in the tab on screen closes the
                        // pop-ups standing over it, as it does on a module's own
                        // page (see `accept_view`): the pop-up was a form, and
                        // this is its answer. Left open, a Save that worked
                        // would leave the form it saved still on screen.
                        if landed && here {
                            for v in std::mem::take(&mut self.modal_stack) {
                                self.forget_inputs(&v);
                            }
                        }
                        if let Some(a) = next
                            && here
                        {
                            self.chain_from(a, popup);
                        }
                    }
                },
                Event::Status(msg) => {
                    self.busy = false;
                    // A failed update leaves the Update button spinning — stop it.
                    if msg.starts_with("update failed") {
                        self.updating = false;
                        self.update_unsigned = None;
                    }
                    self.push_log(format!("[status] {msg}"));
                    // The website being away is said in the user's language;
                    // the failure's own words are in the log.
                    self.status = self.down_status.take().unwrap_or(msg);
                }
                Event::Log(line) => self.push_log(line),
                Event::UpdateAvailable(info) => {
                    self.push_log(format!("[update] v{} available", info.latest));
                    self.update = Some(info);
                    self.update_unsigned = None;
                }
                Event::Migration(outcome) => {
                    use limen_registry::Migration;
                    let each = |what: &[(String, String)], key: &str| -> Vec<String> {
                        what.iter()
                            .map(|(name, why)| format!("{name}: {} ({why})", i18n::t(key)))
                            .collect()
                    };
                    let (lines, retry) = match &outcome {
                        Ok(Migration::NotOwner) => (vec![i18n::t("migration.not_owner")], false),
                        Ok(Migration::Incomplete(moved)) => {
                            let mut lines = each(&moved.failed, "migration.failed");
                            lines.extend(each(&moved.left, "migration.left"));
                            lines.push(i18n::t("migration.nothing_lost"));
                            (lines, true)
                        }
                        Ok(Migration::Done(moved)) => (each(&moved.left, "migration.left"), false),
                        Ok(Migration::NotNeeded) => (Vec::new(), false),
                        Err(why) => (vec![i18n::t("migration.not_started"), why.clone()], true),
                    };
                    if !lines.is_empty() {
                        let text = lines.join("\n");
                        self.migration_text = Some(text.clone());
                        self.migration_retry = retry;
                        self.migration = Some((text, retry));
                    }
                }
                Event::Converted(names) => {
                    self.push_log(format!(
                        "[modules] now the website's modules: {}",
                        names.join(", ")
                    ));
                    // What is on the screen of them was read before.
                    self.worker.send(Command::Refresh);
                }
                Event::UpdateUnsigned { unknown_key } => {
                    self.updating = false;
                    self.busy = false;
                    self.push_log("[update] refused: not signed by the Barracuda team".to_string());
                    self.update_unsigned = Some(unknown_key);
                }
                Event::Fatal(e) => {
                    self.push_log(format!("[fatal] {e}"));
                    self.fatal = Some(e);
                    self.status = "failed to start".to_string();
                }
            }
        }
    }

    /// Note a module panic, if that is what this error was.
    ///
    /// A panicked module keeps its handle but not its wits: the SDK caught the
    /// unwind part-way through a method, so whatever that method was changing
    /// stayed half-changed. Calling it again asks it to reason from a state it
    /// never meant to be in, so the tab stops and says so instead.
    pub(crate) fn note_panic(&mut self, err: &str) -> bool {
        match rpc::panic_detail(err) {
            Some(detail) => {
                self.inactive = Some(Inactive::Panicked(detail.to_string()));
                true
            }
            None => false,
        }
    }

    /// Every module that cannot be used, and why: the ones the host could not
    /// start, plus any that panicked while the app has been running. The
    /// manager reads this so a card can say so before it is opened.
    pub(crate) fn inactive_modules(&self) -> HashMap<String, Inactive> {
        let mut out: HashMap<String, Inactive> = self
            .failed
            .keys()
            .filter_map(|n| Some((n.clone(), self.inactive_of(n)?)))
            .collect();
        for (name, page) in &self.module_pages {
            if let Some(reason) = &page.inactive {
                out.insert(name.clone(), reason.clone());
            }
        }
        // The tab on screen keeps its page in the app's own fields, not in
        // `module_pages` — so the module the user is looking at is the one that
        // would otherwise be missing from this.
        if let (Some(Tab::Module(name)), Some(reason)) = (self.active_tab(), &self.inactive) {
            out.insert(name, reason.clone());
        }
        out
    }

    /// Why the module `name` cannot be used, as the worker last said: it
    /// did not start — or it is installed and not loaded, its version
    /// here having been revoked.
    pub(crate) fn inactive_of(&self, name: &str) -> Option<Inactive> {
        match self.stopped.get(name) {
            Some(revoked) => Some(Inactive::Revoked(revoked.why())),
            None => inactive_for(&self.failed, name),
        }
    }

    pub(crate) fn select_module(&mut self, name: String) {
        // Opening the tab restores whatever it was showing, pop-up included.
        self.open_tab(Tab::Module(name.clone()));
        // A module that is out of service is not asked for anything, now or later.
        if self.inactive.is_some() {
            return;
        }
        // Coming back to a tab that already has a screen: leave it alone. Asking
        // the module for a fresh `ui` would throw away where the user was — a
        // half-filled form, an open settings pop-up, a finished scan's results.
        if self.view.is_some() || self.view_error.is_some() || self.busy {
            return;
        }
        // A module that failed to start has no live connection — say so and
        // offer the reason, instead of trying to call it (or blocking the app).
        if let Some(reason) = self.inactive_of(&name) {
            self.inactive = Some(reason);
            return;
        }
        match self.first_capability(&name) {
            Some(cap) => {
                self.busy = true;
                self.worker.send(Command::Run {
                    tag: RunTag::Ui { module: name },
                    capability: cap,
                    method: "ui".to_string(),
                    params: serde_json::json!({}),
                });
            }
            None => self.view_error = Some("This module provides no capability.".to_string()),
        }
    }

    /// Take a view a module returned for the module page.
    ///
    /// A `modal` view opens over what is already there; anything else replaces
    /// the screen and closes whatever pop-ups were open — a module that returns
    /// a fresh screen has moved on, so leaving a pop-up floating over it would
    /// strand the user on a form belonging to the previous one.
    pub(crate) fn accept_view(&mut self, view: ui::View) {
        // Whatever the module wants said about this arriving. Taken here rather
        // than at draw time: a view redraws many times, and each redraw is not
        // a new event.
        if let Some(n) = &view.notice {
            self.pending_notice = Some((n.level(), n.text.clone()));
        }
        if let Some(id) = view.modal.clone() {
            // Already open: redraw that pop-up where it stands, and close
            // anything that was opened over it — going back to a form means
            // leaving what it led to.
            if let Some(at) = self
                .modal_stack
                .iter()
                .position(|v| v.modal.as_deref() == Some(id.as_str()))
            {
                for v in self.modal_stack.split_off(at) {
                    self.forget_inputs(&v);
                }
            }
            // A module in a loop could otherwise stack pop-ups without end.
            const MAX_DEPTH: usize = 8;
            if self.modal_stack.len() < MAX_DEPTH {
                self.modal_stack.push(view);
            }
        } else {
            for v in std::mem::take(&mut self.modal_stack) {
                self.forget_inputs(&v);
            }
            self.view = Some(view);
        }
        self.view_error = None;
    }

    /// Close the pop-up entirely, however many steps deep it went.
    ///
    /// The cross means "I am done here" — three steps into a settings form that
    /// should not mean "take me back two". The back arrow is for that.
    pub(crate) fn close_modals(&mut self) {
        let top = self.modal_stack.last().cloned();
        for v in std::mem::take(&mut self.modal_stack) {
            self.forget_inputs(&v);
        }
        self.modal_closing = top;
    }

    /// Drop the field values belonging to a pop-up that has gone.
    ///
    /// A widget's default only seeds its entry the first time it is drawn, so
    /// leaving these behind would make Cancel a no-op: the pop-up would reopen
    /// showing exactly the edits it was meant to throw away.
    pub(crate) fn forget_inputs(&mut self, view: &ui::View) {
        for id in ui::widget_ids(view) {
            self.inputs.remove(&id);
        }
    }

    /// Close the top pop-up, keeping it just long enough to animate away.
    pub(crate) fn dismiss_modal(&mut self) {
        // Only the last one out animates: closing one pop-up to reveal another
        // behind it is a change of contents, not the layer going away.
        if let Some(v) = self.modal_stack.pop() {
            self.forget_inputs(&v);
            if self.modal_stack.is_empty() {
                self.modal_closing = Some(v);
            }
        }
    }

    pub(crate) fn dispatch(&mut self, invoke: ui::Invoke) {
        // Nothing reaches a module that is out of service — not a chained
        // `auto` step, not a button still on a screen drawn before it stopped.
        if self.inactive.is_some() {
            return;
        }
        // A button that carries a question is not run until it is answered. The
        // module is never told about the click, so it cannot skip asking.
        if invoke.confirm.is_some() {
            self.pending_confirm = Some(invoke);
            return;
        }
        // Base params come from what is on screen: the active tab's own view,
        // then every pop-up standing over it. Row/menu args (the row `id`,
        // `via`, …) are merged on top.
        let mut params: serde_json::Map<String, serde_json::Value> = serde_json::Map::new();
        match self.active_tab() {
            Some(Tab::Module(_)) => {
                if let serde_json::Value::Object(o) =
                    ui::collect_params_opt(self.view.as_ref(), &self.inputs)
                {
                    params.extend(o);
                }
            }
            // A detail tab has its own view + inputs (e.g. a config form).
            Some(Tab::Detail { id }) => {
                if let Some(tab) = self.detail_tabs.get(&id)
                    && let serde_json::Value::Object(o) =
                        ui::collect_params_opt(tab.view.as_ref(), &tab.inputs)
                {
                    params.extend(o);
                }
            }
            _ => {}
        }
        // Then the pop-ups, whatever kind of tab they are standing over. A
        // pop-up is drawn on its own layer rather than inside a tab, and it was
        // collected only for a module tab — so a dialog raised over a detail
        // tab sent none of what the user had just chosen in it, and the module
        // saw a call with every field missing.
        //
        // Last, and in stacking order: where a pop-up and the screen behind it
        // define the same field, the one in front is the one just edited.
        for v in self.modal_stack.iter() {
            if let serde_json::Value::Object(o) = ui::collect_params(v, &self.inputs) {
                params.extend(o);
            }
        }
        for (k, v) in &invoke.args {
            params.insert(k.clone(), v.clone());
        }
        let params = serde_json::Value::Object(params);
        let ui::Action { capability, method } = invoke.action.clone();

        match answer_goes_to(self.active_tab().as_ref(), invoke.open_in_tab) {
            // Open (or focus) a fresh detail tab and load it in the background.
            Answer::NewTab => {
                let id = self.next_detail_id;
                self.next_detail_id += 1;
                self.detail_tabs.insert(
                    id,
                    DetailTab {
                        title: method.clone(),
                        busy: true,
                        ..Default::default()
                    },
                );
                self.open_tab(Tab::Detail { id });
                self.status = format!("{capability}.{method}");
                self.worker.send(Command::Run {
                    tag: RunTag::Detail { id },
                    capability,
                    method,
                    params,
                });
                return;
            }
            // A button pressed *inside* a tab answers into that tab.
            Answer::SameTab(id) => {
                if let Some(tab) = self.detail_tabs.get_mut(&id) {
                    tab.busy = true;
                }
                self.status = format!("{capability}.{method}");
                self.worker.send(Command::Run {
                    tag: RunTag::Detail { id },
                    capability,
                    method,
                    params,
                });
                return;
            }
            Answer::Screen => {}
        }

        self.busy = true;
        self.busy_action = Some(invoke.action.clone());
        self.output.clear(); // the button spinner shows progress, not the Result pane
        self.status = format!("{capability}.{method}");
        self.worker.send(Command::Run {
            // Which tab asked, so the answer can be put away rather than shown
            // if the user has moved on by the time it comes back.
            tag: RunTag::Action {
                module: match self.active_tab() {
                    Some(Tab::Module(name)) => Some(name),
                    _ => None,
                },
            },
            capability,
            method,
            params,
        });
    }

    pub(crate) fn first_capability(&self, name: &str) -> Option<String> {
        self.modules
            .iter()
            .find(|m| m.name == name)
            .and_then(|m| m.capabilities.first().cloned())
    }
}

/// The organizations agreed to, as this home has them now. A record that
/// cannot be read shows as none: it is the install that says so.
fn organizations_now() -> limen_registry::OrganizationsShown {
    limen_registry::Registry::new(limen_core::paths::home())
        .organizations()
        .unwrap_or_default()
}
