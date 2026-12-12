//! The wire format a module answers with, and the renderer that draws it.

use crate::*;

/// A module-described view.
#[derive(Debug, Clone, Deserialize)]
pub struct View {
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub widgets: Vec<Widget>,
    /// When present, the GUI auto-invokes this action once, right after the view
    /// is shown — with no user click. Lets a module chain a multi-step flow
    /// (e.g. a progress checklist that advances on its own): each step returns a
    /// view carrying the next step's `auto`, and the chain ends at a view without
    /// one.
    #[serde(default)]
    pub auto: Option<AutoAction>,
    /// How to ask for this screen again as it stands — called when the language
    /// changes, so that a screen in a tab of its own is drawn in the new one
    /// rather than left in the old.
    ///
    /// Declared by the module rather than guessed by the host. The call that
    /// produced a screen may have been an action — a refresh, a delete — and
    /// repeating it to redraw would repeat what it did. A screen that does not
    /// say keeps what it shows.
    #[serde(default)]
    pub redraw: Option<AutoAction>,
    /// A passing notice to raise when this view arrives — the module reporting
    /// what just happened, rather than finding room for it on the screen.
    ///
    /// Raised once, when the view is accepted, not on every frame that draws
    /// it: a notice is an event, and a redraw is not one.
    #[serde(default)]
    pub notice: Option<Notice>,
    /// Show this view as a pop-up over whatever is already on screen, instead of
    /// replacing it. The value is the pop-up's identity.
    ///
    /// The view underneath stays visible and stops responding, so a module can
    /// put settings or a sub-form in front of the user without losing the screen
    /// they came from. Pop-ups stack: one can open another, and the last one
    /// opened is the live one.
    ///
    /// The identity is what lets a pop-up redraw itself. A view whose id is
    /// already open replaces that pop-up in place; a new id opens over it. Without
    /// it, a form that refreshes after every edit — adding a file to a list, say —
    /// would pile up a new pop-up per keystroke.
    #[serde(default)]
    pub modal: Option<String>,
    /// How wide this pop-up wants to be, in points. The host clamps it to the
    /// window — a module cannot know how much room there is, and a text field
    /// asking for infinite width must never be what decides.
    #[serde(default)]
    pub modal_width: Option<f32>,
    /// How tall it may grow before its contents scroll, in points. Also clamped.
    #[serde(default)]
    pub modal_height: Option<f32>,
}

/// What a module wants said in the corner: how serious, and in what words.
#[derive(Debug, Clone, Deserialize)]
pub struct Notice {
    /// "info", "ok", "warning" or "error". Anything else is read as info — a
    /// misspelt level should still deliver the message.
    #[serde(default)]
    pub level: String,
    #[serde(default)]
    pub text: String,
}

impl Notice {
    pub fn level(&self) -> crate::toast::Level {
        match self.level.as_str() {
            "ok" | "success" => crate::toast::Level::Ok,
            "warning" | "warn" => crate::toast::Level::Warning,
            "error" => crate::toast::Level::Error,
            _ => crate::toast::Level::Info,
        }
    }
}

/// The capability + method a button invokes.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct Action {
    pub capability: String,
    pub method: String,
}

/// An action a [`View`] asks the GUI to invoke automatically once it renders.
#[derive(Debug, Clone, Deserialize)]
pub struct AutoAction {
    pub capability: String,
    pub method: String,
    /// Extra params merged into the call.
    #[serde(default)]
    pub args: serde_json::Map<String, Value>,
    /// Put what comes back in a tab of its own, instead of on this screen.
    ///
    /// The chain that polls a long job runs in the tab that started it, and what
    /// it ends with is often not another step but a *result* — a scan report, a
    /// generated document. That belongs beside the screen that produced it
    /// rather than on top of it: the tab that ran the job goes back to being
    /// ready for the next one, and the result keeps its own place.
    #[serde(default)]
    pub open_in_tab: bool,
    /// How long to wait before asking again, in milliseconds.
    ///
    /// A chain with no pause asks as fast as the module can answer — sixteen
    /// hundred times a second for a cheap answer — and the application spends
    /// every frame building and parsing a screen instead of drawing one or
    /// noticing a click. What a progress screen needs is a cadence: often
    /// enough to look live, rarely enough to leave the machine to the work it
    /// is reporting on.
    ///
    /// Zero (the default) keeps the old behaviour: ask again at once. A module
    /// that polls something long should say a number.
    #[serde(default)]
    pub every_ms: u64,
}

impl AutoAction {
    /// The [`Invoke`] this auto-action dispatches.
    pub fn into_invoke(self) -> Invoke {
        Invoke {
            dismiss: false,
            confirm: None,
            needs: Vec::new(),
            action: Action {
                capability: self.capability,
                method: self.method,
            },
            args: self.args,
            open_in_tab: self.open_in_tab,
        }
    }
}

/// What double-clicking a table row does.
#[derive(Debug, Clone, Deserialize)]
pub struct RowAction {
    pub action: Action,
    /// Open the returned view in a new tab rather than replacing the current one.
    #[serde(default)]
    pub open_in_tab: bool,
}

/// One right-click menu entry on a table row. A leaf carries an `action`; an
/// entry with `children` is a submenu (e.g. the Windows "Open path" submenu).
#[derive(Debug, Clone, Deserialize)]
pub struct MenuItem {
    pub label: String,
    #[serde(default)]
    pub action: Option<Action>,
    /// Extra params merged into the call (e.g. `{"via":"explorer"}`).
    #[serde(default)]
    pub args: serde_json::Map<String, Value>,
    /// Open the result in a new tab instead of replacing the current view.
    #[serde(default)]
    pub open_in_tab: bool,
    /// Ask before running this, exactly as a button can. A destructive action
    /// is no less destructive for being in a menu.
    #[serde(default)]
    pub confirm: Option<Confirm>,
    /// Submenu entries; when present, `action` is ignored and this is a submenu.
    #[serde(default)]
    pub children: Vec<MenuItem>,
}

/// A question the host asks before running an action.
///
/// Carried by the button rather than handled by the module: the module never
/// sees the click unless the answer was yes, so it cannot forget to ask, and
/// every confirmation in the app looks and behaves the same — including the
/// module manager's own "remove this module?".
#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
pub struct Confirm {
    #[serde(default)]
    pub title: String,
    /// What the action happens *to*, drawn in its own frame. The thing at stake
    /// should be unmistakable rather than something to skim past in a sentence.
    #[serde(default)]
    pub subject: String,
    #[serde(default)]
    pub confirm_label: String,
    #[serde(default)]
    pub cancel_label: String,
}

/// A dispatched interaction: an [`Action`] plus any extra params (e.g. the
/// activated row's id) and whether its result view opens in a new tab. Produced
/// by a clicked button, a row context-menu item, or a row double-click.
#[derive(Debug, Clone)]
pub struct Invoke {
    pub action: Action,
    pub args: serde_json::Map<String, Value>,
    pub open_in_tab: bool,
    /// Close the top pop-up instead of calling the module. Set by a button the
    /// module marked `dismiss` — a Cancel that has nothing to cancel remotely,
    /// so it is answered here rather than by a round trip.
    pub dismiss: bool,
    /// Ask this before running it. The host handles the asking.
    pub confirm: Option<Confirm>,
    /// Optional capabilities this was pressed without: what the button needs
    /// and is not loaded. Empty for everything that can simply be run. The
    /// host offers to install them, and runs this once they are there.
    pub needs: Vec<String>,
}

/// One pane of a [`Widget::Commander`].
#[derive(Debug, Clone, Default, Deserialize)]
pub struct CommanderPane {
    /// What the pane shows: "This PC", a host's name.
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub path: String,
    /// Offer `..` — false at the top of a drive or of `/`.
    #[serde(default)]
    pub up: bool,
    /// Being listed: no rows until it is.
    #[serde(default)]
    pub busy: bool,
    /// Why it could not be listed.
    #[serde(default)]
    pub error: String,
    #[serde(default)]
    pub entries: Vec<CommanderEntry>,
    /// Where the cursor goes when the pane arrives at a new path: the folder
    /// just come up out of, as Midnight Commander does. The top when empty.
    #[serde(default)]
    pub select: String,
}

/// One file or folder in a [`CommanderPane`].
#[derive(Debug, Clone, Default, Deserialize)]
pub struct CommanderEntry {
    pub name: String,
    #[serde(default)]
    pub dir: bool,
    /// As it is to be shown: the module knows the units its users expect.
    #[serde(default)]
    pub size: String,
    #[serde(default)]
    pub modified: String,
}

/// One section in a [`Widget::Sidebar`].
#[derive(Debug, Clone, Deserialize)]
pub struct SidebarItem {
    /// What the module is told was picked.
    pub key: String,
    pub text: String,
    /// Drawn quieter: a section that is there but has nothing to show yet.
    #[serde(default)]
    pub muted: bool,
    /// Optional capabilities this entry cannot work without, as a button's
    /// `needs`: while one is not loaded the entry is drawn as an offer, and
    /// picking it offers the module that provides it before the module is
    /// told anything.
    #[serde(default)]
    pub needs: Vec<String>,
}

/// One bar in a [`Widget::Chart`].
#[derive(Debug, Clone, Deserialize)]
pub struct ChartBar {
    #[serde(default)]
    pub label: String,
    #[serde(default)]
    pub value: f64,
}

#[derive(Debug, Clone, Copy, Default, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LabelStyle {
    #[default]
    Normal,
    Heading,
    Strong,
    Weak,
    Mono,
}

#[derive(Debug, Clone, Copy, Default, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ButtonStyle {
    #[default]
    Default,
    Primary,
    /// Red: the action destroys something. Available to modules too — a module
    /// that deletes, revokes or wipes should be able to say so in the same
    /// language the host uses for its own destructive actions.
    Danger,
}

/// Serde default for `#[serde(default = "default_true")]` bool fields.
pub fn default_true() -> bool {
    true
}

/// One widget in a [`View`]. `kind` is the tag.
#[derive(Debug, Clone, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Widget {
    Label {
        text: String,
        #[serde(default)]
        style: LabelStyle,
    },
    Text {
        id: String,
        #[serde(default)]
        label: String,
        #[serde(default)]
        placeholder: String,
        #[serde(default)]
        multiline: bool,
        #[serde(default)]
        default: String,
        /// Mask the input (single-line only), for secrets.
        #[serde(default)]
        password: bool,
        /// Invoked as the field is typed in, so a form can act on what is in it
        /// rather than waiting for a button to be pressed. Without it a module
        /// learns a field's contents only when something else is clicked —
        /// which is no use to a control whose own state depends on the field,
        /// such as an "add another" that should do nothing while the last one
        /// is empty.
        ///
        /// Fires on every keystroke, so a module that takes it on should answer
        /// cheaply: redraw its form, and nothing more.
        #[serde(default)]
        on_change: Option<AutoAction>,
        /// The id of a checkbox on the same screen that, while ticked, makes this
        /// field read-only — "get the address from DHCP" over the address box.
        ///
        /// Decided here rather than by the module, so the field locks and frees
        /// as the box is clicked, with no round trip and no screen redrawn in
        /// between. The field still shows its value, greyed; what to do with it
        /// while locked is the module's to decide when the form is sent.
        #[serde(default)]
        locked_by: String,
    },
    /// A date, typed or picked off a calendar. Its value reaches the module in
    /// one canonical form whichever way it was given.
    #[serde(rename = "date")]
    DateField {
        id: String,
        #[serde(default)]
        label: String,
        #[serde(default)]
        placeholder: String,
        #[serde(default)]
        default: String,
        /// Carry a time of day as well as a day.
        #[serde(default)]
        time: bool,
    },
    /// Widgets that belong to the module rather than to the screen: a title, a
    /// version, the picker that chooses which screen you are on.
    ///
    /// They are drawn plainly and take no part in the entrance. The entrance
    /// exists so that swapping one screen for another reads as a change, and
    /// chrome is the part that did *not* change — replaying it makes the header
    /// flinch every time the thing below it is replaced.
    Chrome {
        children: Vec<Widget>,
    },
    Select {
        id: String,
        #[serde(default)]
        label: String,
        options: Vec<String>,
        #[serde(default)]
        default: String,
        /// Invoked as soon as the selection changes, so the module can answer
        /// with a different screen. Without it a dropdown can only record an
        /// answer, never act on one — which is the difference between a form
        /// field and a way of choosing what the form is.
        #[serde(default)]
        on_change: Option<AutoAction>,
    },
    /// A filesystem path input. The user can type a path, drop a file or folder
    /// onto it, or press Browse for the OS picker. Its `id` keys the chosen path
    /// in params, exactly like [`Widget::Text`].
    File {
        id: String,
        #[serde(default)]
        label: String,
        #[serde(default)]
        placeholder: String,
        #[serde(default)]
        default: String,
        /// What this field takes: `"file"`, `"dir"`, or `"file|dir"` for either.
        /// Empty falls back to `directory`, so a module built before this field
        /// existed keeps behaving as it did.
        #[serde(default)]
        accepts: String,
        /// Superseded by `accepts`. Kept so a module compiled against an earlier
        /// SDK still gets a directory picker rather than silently becoming a
        /// file picker.
        #[serde(default)]
        directory: bool,
        /// Label for the Browse button. Supplied by the module so it can be
        /// localized alongside the rest of its view; `ui` stays i18n-free.
        #[serde(default)]
        browse: String,
        /// Label for the *folder* button on a field that takes either kind.
        /// The OS has no "pick a file or a folder" dialog — GTK, the XDG portal
        /// and Windows all treat them as separate — so a dual field offers both.
        /// Left empty, only the file button shows and folders arrive by drag.
        #[serde(default)]
        browse_dir: String,
    },
    /// An animated on/off checkbox; its boolean state is returned in params.
    Checkbox {
        id: String,
        #[serde(default)]
        label: String,
        #[serde(default)]
        default: bool,
        /// Call the module as soon as the box is ticked or cleared, with its
        /// new state in the params under `id`. Without it the module learns
        /// of a tick only when a button is pressed — no use when something
        /// else on the screen depends on the box, such as a button that must
        /// go grey while a ticked item is not ready.
        #[serde(default)]
        on_change: Option<AutoAction>,
    },
    /// A progress step with an animated status icon — a loading spinner that
    /// morphs into a check when done. `state`: "pending" | "loading" | "done".
    Step {
        #[serde(default)]
        label: String,
        #[serde(default)]
        state: String,
    },
    Button {
        text: String,
        action: Action,
        #[serde(default)]
        style: ButtonStyle,
        /// Whether the button is clickable (default true).
        #[serde(default = "default_true")]
        enabled: bool,
        /// Extra params merged into the call (e.g. a device id/path).
        #[serde(default)]
        args: serde_json::Map<String, Value>,
        /// Open the result view in a new tab instead of replacing this one.
        #[serde(default)]
        open_in_tab: bool,
        /// Close the pop-up this button is in, without calling the module.
        #[serde(default)]
        dismiss: bool,
        /// Ask before running this. The host shows the question and only calls
        /// the module if the answer is yes.
        #[serde(default)]
        confirm: Option<Confirm>,
        /// Draw a painted icon instead of the label, which becomes its tooltip.
        ///
        /// Painted rather than a glyph because the app ships one font and
        /// JetBrains Mono has no trash character — a module asking for "🗑"
        /// would get an empty box on every machine.
        #[serde(default)]
        icon: String,
        /// Optional capabilities this button cannot work without.
        ///
        /// The button is drawn either way. While one of these is not loaded it
        /// is drawn as an offer, and pressing it asks the user to install the
        /// module that provides it — from the `[optional.dependencies]` of the
        /// module's manifest — and then does what the button does.
        #[serde(default)]
        needs: Vec<String>,
    },
    Separator,
    /// Inside a [`Widget::Row`], pushes everything after it to the right edge.
    ///
    /// What makes a column of trailing buttons line up when the text before them
    /// does not: without it, each button sits wherever its own row's text ended.
    Spacer,
    Row {
        children: Vec<Widget>,
    },
    /// A list of sections down the left, and the open section beside it.
    ///
    /// Picking a section calls `action` with that item's `key` merged into
    /// `args`; the module answers with the same sidebar, that item `selected`,
    /// and that section's `body`. The list can be folded away to give the body
    /// its width — the host's alone, with no call made — and stays folded
    /// across sections, remembered by `id`. See [`crate::sidebar`].
    Sidebar {
        id: String,
        items: Vec<SidebarItem>,
        #[serde(default)]
        selected: String,
        action: Action,
        /// Extra params merged into every call (e.g. which host the sections
        /// are about). `key` is added on top.
        #[serde(default)]
        args: serde_json::Map<String, Value>,
        /// What the open section shows, drawn the way a screen is.
        #[serde(default)]
        body: Vec<Widget>,
    },
    /// A terminal: the transcript so far and a prompt to type at, in one box,
    /// as an SSH session is. Enter calls `on_submit` with the typed line under
    /// `id`, and the line empties; the module answers with `lines` grown. See
    /// [`crate::terminal`].
    Terminal {
        id: String,
        /// What has been run and printed, oldest first.
        #[serde(default)]
        lines: String,
        /// Written before the line being typed: `C:\Users>`, `/home $`.
        #[serde(default)]
        prompt: String,
        on_submit: AutoAction,
        /// How many lines tall it is (20 when not given).
        #[serde(default)]
        rows: u32,
        /// A command is running: no prompt until it is done.
        #[serde(default)]
        busy: bool,
        /// Take the height that is left, down to the bottom of the window, and
        /// follow the window as it is resized — `rows` is ignored.
        #[serde(default)]
        fill: bool,
    },
    /// Two file panes side by side, as Midnight Commander has them. Limen
    /// keeps the cursor, the marks and which pane is active; what is asked of
    /// the module goes through `on_action` as `{op, pane, path, names}` — copy
    /// and delete after Limen's confirmation window. See [`crate::commander`].
    Commander {
        id: String,
        left: CommanderPane,
        right: CommanderPane,
        on_action: AutoAction,
        /// A line under the panes: what is being done, or what was.
        #[serde(default)]
        status: String,
        /// Rows tall (20 when not given), unless it fills.
        #[serde(default)]
        rows: u32,
        /// Take the height left, down to the bottom of the window.
        #[serde(default)]
        fill: bool,
    },
    /// A table with a header row and string cells. Rows become interactive
    /// (right-click menu + double-click) when `menu` or `on_activate` is set.
    Table {
        #[serde(default)]
        columns: Vec<String>,
        #[serde(default)]
        rows: Vec<Vec<String>>,
        /// Per-row identity (parallel to `rows`), sent as `id` on a row action.
        #[serde(default)]
        row_ids: Vec<String>,
        /// Right-click context-menu items shared by every row.
        #[serde(default)]
        menu: Vec<MenuItem>,
        /// Optional per-row menus (parallel to `rows`); a non-empty entry here
        /// overrides the shared `menu` for that row — so rows can offer
        /// different actions (or none).
        #[serde(default)]
        row_menus: Vec<Vec<MenuItem>>,
        /// What double-clicking a row does.
        #[serde(default)]
        on_activate: Option<RowAction>,
        /// Per-row emphasis (parallel to `rows`): `""` for an ordinary row,
        /// or `ok` / `warning` / `error` — the same words a notice takes, so a
        /// module says severity one way throughout.
        ///
        /// A marked row's text is tinted rather than its background filled: the
        /// rows already zebra-stripe and highlight on hover, and a third
        /// background would fight both. Colour alone is not the whole message,
        /// so a table that marks rows should also carry a column saying why —
        /// tinting is how a reader finds the row, not how they learn what is
        /// wrong with it.
        #[serde(default)]
        row_levels: Vec<String>,
    },
    /// A horizontal bar chart (a value per labelled bar).
    Chart {
        #[serde(default)]
        title: String,
        #[serde(default)]
        data: Vec<ChartBar>,
    },
    /// The shares of one whole — where a chart compares magnitudes and a
    /// diagram answers what is joined to what.
    Donut {
        #[serde(default)]
        title: String,
        #[serde(default)]
        data: Vec<crate::donut::DonutSlice>,
        /// What goes in the hole; empty for the total the slices add up to.
        #[serde(default)]
        centre: String,
    },
    /// Boxes and the lines between them: what is connected to what, where a
    /// chart would answer how much of each.
    Diagram {
        #[serde(default)]
        title: String,
        #[serde(default)]
        nodes: Vec<crate::diagram::DiagramNode>,
        #[serde(default)]
        edges: Vec<crate::diagram::DiagramEdge>,
        /// Take every bit of height left over, with whatever follows pinned to
        /// the bottom of the screen. A map is the thing being read, so on a
        /// screen that is mostly map it should be given the screen.
        #[serde(default)]
        fill: bool,
        /// What a double click on a circle asks for, carrying that node's id —
        /// the same bargain a table's rows make.
        #[serde(default)]
        on_activate: Option<RowAction>,
    },
}

/// Render a view; returns the action of a clicked button, if any. `busy` is the
/// action currently in flight (its button shows a spinner).
/// Draw a module's view.
///
/// `reveal_at` is when this view's entrance begins: top-level widgets fade in
/// one after another from that moment, so switching to a module plays the same
/// staggered entrance the module cards use. Pass `0.0` for "already revealed" —
/// the elapsed time is then effectively infinite and everything draws at full
/// opacity immediately.
pub fn render_view(
    ui: &mut egui::Ui,
    view: &View,
    inputs: &mut HashMap<String, String>,
    busy: Option<&Action>,
    reveal_at: f64,
) -> Option<Invoke> {
    render_list(ui, &view.widgets, inputs, busy, reveal_at)
}

/// Draw a list of widgets the way a screen is drawn: arriving, leaving and
/// entering as one.
///
/// A screen is one of these, and so is anything that holds a screenful of its
/// own — a sidebar's open section — so that what changes inside it animates
/// exactly as a screen's widgets do, keyed under the `Ui` it is drawn in.
pub(crate) fn render_list(
    ui: &mut egui::Ui,
    widgets: &[Widget],
    inputs: &mut HashMap<String, String>,
    busy: Option<&Action>,
    reveal_at: f64,
) -> Option<Invoke> {
    let mut clicked = None;
    let now = ui.input(|i| i.time);

    // What has changed on this screen since last frame, worked out once. A
    // screen replaced wholesale restarts the entrance; a screen that has gained
    // or lost a widget animates that widget and leaves the rest alone. See
    // [`crate::flow`].
    let flow = flow::flow(ui, ui.id(), widgets);
    // Whichever entrance is newer: the tab's, or this screen's own.
    let reveal_at = reveal_at.max(flow.shown);

    // Publish this entrance so widgets nested deeper — tables, which clock
    // themselves — can join it instead of snapping in.
    ui.data_mut(|d| d.insert_temp(view_reveal_id(), reveal_at));
    // One widget may ask for all the height that is left. What comes after it
    // then goes at the bottom of the screen rather than directly underneath,
    // which is where a row of buttons belongs when the thing above it is the
    // whole point of the screen.
    let fills = widgets.iter().position(fills_the_screen);

    // The gap between widgets is taken over from the layout, so that a widget
    // on its way in or out can take its gap with it: left to the layout, a
    // widget still at no height would already have pushed everything below it
    // down by a whole gap.
    let gap = ui.spacing().item_spacing.y;
    ui.spacing_mut().item_spacing.y = 0.0;

    // The gap between two widgets belongs to the one above it, and travels with
    // it: a widget still at nothing brings no gap with it, so the one after it
    // stays exactly where it was — and a widget removed from the middle takes
    // its gap away with it rather than leaving one behind.
    let mut prev_grow = 1.0_f32;
    for (place, step) in flow.steps.iter().enumerate() {
        let w = match (&step.ghost, step.at) {
            (Some(ghost), _) => ghost,
            (None, Some(i)) => &widgets[i],
            (None, None) => continue,
        };
        let grow = step.grow.clamp(0.0, 1.0);
        if place > 0 {
            ui.add_space(gap * prev_grow);
        }
        prev_grow = grow;
        if let Some(i) = fills
            && step.at == Some(i)
        {
            let t = reveal_t(ui, place, reveal_at, now, 0.02, 0.13);
            render_filling(
                ui,
                w,
                &widgets[i + 1..],
                inputs,
                busy,
                &mut clicked,
                (place, reveal_at, now, t),
            );
            break;
        }
        // Chrome is not part of the entrance: it was already there.
        if matches!(w, Widget::Chrome { .. }) {
            render_widget(ui, w, inputs, busy, &mut clicked);
            continue;
        }

        // A widget in motion is drawn whole inside a band as tall as it has
        // grown, and clipped to it. Its own height is only known by drawing it,
        // so the first frame of an arrival opens from nothing and measures while
        // it is invisible — after which it has a height to grow into.
        if !step.settled() {
            let full = step.full.map(|f| f.y).unwrap_or(0.0);
            let dx = (1.0 - grow) * if step.leaving { -22.0 } else { 18.0 };
            let avail = ui.available_width();
            let (band, _) =
                ui.allocate_exact_size(egui::vec2(avail, full * grow), egui::Sense::hover());
            let room = egui::Rect::from_min_size(
                band.min + egui::vec2(dx, 0.0),
                egui::vec2(avail, full.max(1.0) * 4.0 + 2000.0),
            );
            let mut inner = ui.child_ui_with_id_source(
                room,
                egui::Layout::top_down(egui::Align::Min),
                step.token,
                None,
            );
            // Nothing outside the band is painted, and nothing outside it can
            // be clicked either — egui tests a hit against the clip rect.
            inner.set_clip_rect(band.intersect(ui.clip_rect()));
            inner.set_opacity(grow);
            render_widget(&mut inner, w, inputs, busy, &mut clicked);
            let natural = inner.min_rect().size();
            flow::remember(ui, ui.id(), step.token, natural);
            if (natural.y - full).abs() > 0.5 {
                // Drawn against a height it has only now learned; the frame
                // after this one has it right.
                ui.ctx().request_repaint();
            }
            continue;
        }

        let t = reveal_t(ui, place, reveal_at, now, 0.02, 0.13);
        // Slide as well as fade. A fade alone is easy to miss on a screen that
        // swaps for a similar one — Basic to Advanced keeps the same header and
        // target field — so the motion is what reads as "this changed".
        //
        // The offset is a frame margin, not a `horizontal` wrapper: wrapping
        // turns the child into a *row*, which stands separators on end and puts
        // every label beside its field instead of above it.
        let dx = (1.0 - t) * 18.0;
        // Keyed by the widget rather than by its place in the list: a line
        // inserted above a text box must not hand that box the id — and with it
        // the cursor and the scroll — of the box that used to be there.
        let inner = ui.push_id(step.token, |ui| {
            egui::Frame::none()
                .outer_margin(egui::Margin {
                    left: dx,
                    ..Default::default()
                })
                .show(ui, |ui| {
                    ui.set_opacity(t);
                    render_widget(ui, w, inputs, busy, &mut clicked);
                })
        });
        // How tall it is when whole, for its own departure to close against and
        // for the next widget like it to open into.
        flow::remember(ui, ui.id(), step.token, inner.response.rect.size());
    }
    clicked
}

/// Whether this widget takes all the width it is offered.
///
/// A box to type in has no width of its own — it is as wide as it is allowed to
/// be. Put two of them side by side without sharing the row out and the first
/// takes the lot: a date field followed by another was one enormous box and a
/// second one off the right edge of the window, where it could not be reached.
fn takes_the_width(w: &Widget) -> bool {
    matches!(
        w,
        Widget::Text { .. } | Widget::File { .. } | Widget::DateField { .. }
    )
}

/// Whether this widget wants the height that is left.
fn fills_the_screen(w: &Widget) -> bool {
    matches!(w, Widget::Diagram { fill: true, .. })
}

/// Draw the widget that fills, and pin what follows to the bottom.
///
/// How much room the one that fills may have is decided by how tall the tail
/// is, and how tall the tail is is only known once it has been drawn. It is
/// drawn against the height it had last frame, which is right every frame after
/// the first and settles in one when it changes.
#[allow(clippy::too_many_arguments)]
fn render_filling(
    ui: &mut egui::Ui,
    filling: &Widget,
    tail: &[Widget],
    inputs: &mut HashMap<String, String>,
    busy: Option<&Action>,
    clicked: &mut Option<Invoke>,
    (index, reveal_at, now, t): (usize, f64, f64, f32),
) {
    let rest = ui.available_rect_before_wrap();
    let id = ui.id().with("limen_fill_tail");
    let was: f32 = ui.data(|d| d.get_temp(id)).unwrap_or(0.0);
    // Never so much that the thing the screen is about is squeezed out.
    let tail_top = (rest.max.y - was).max(rest.min.y + 120.0);

    let room = egui::Rect::from_min_max(rest.min, egui::pos2(rest.max.x, tail_top));
    let mut middle = ui.child_ui(room, egui::Layout::top_down(egui::Align::Min), None);
    middle.set_opacity(t);
    render_widget(&mut middle, filling, inputs, busy, clicked);

    let below = egui::Rect::from_min_max(egui::pos2(rest.min.x, tail_top), rest.max);
    let mut bottom = ui.child_ui(below, egui::Layout::top_down(egui::Align::Min), None);
    for (k, w) in tail.iter().enumerate() {
        let t = reveal_t(&bottom, index + 1 + k, reveal_at, now, 0.02, 0.13);
        bottom.scope(|ui| {
            ui.set_opacity(t);
            render_widget(ui, w, inputs, busy, clicked);
        });
    }

    let used = bottom.min_rect().height();
    if (used - was).abs() > 0.5 {
        ui.data_mut(|d| d.insert_temp(id, used));
        // Draw again now that the height is known, rather than leaving the tail
        // a frame out of place.
        ui.ctx().request_repaint();
    }
    ui.advance_cursor_after_rect(rest);
}


/// Draw the children of a row, with the same arriving and leaving a screen's
/// widgets get — sideways.
///
/// A button that joins a row opens across, from nothing to its own width, and
/// the buttons after it travel right by exactly as much as it has opened. One
/// that has gone closes the same way. See [`crate::flow`]; this is that
/// machinery laid on its side.
fn render_row_flow(
    ui: &mut egui::Ui,
    children: &[Widget],
    inputs: &mut HashMap<String, String>,
    busy: Option<&Action>,
    clicked: &mut Option<Invoke>,
) {
    let flow = flow::flow(ui, ui.id(), children);
    // The gap between two children travels with them, as it does on a screen.
    let gap = ui.spacing().item_spacing.x;
    ui.spacing_mut().item_spacing.x = 0.0;
    let mut prev_grow = 1.0_f32;
    for (place, step) in flow.steps.iter().enumerate() {
        let w = match (&step.ghost, step.at) {
            (Some(ghost), _) => ghost,
            (None, Some(i)) => &children[i],
            (None, None) => continue,
        };
        let grow = step.grow.clamp(0.0, 1.0);
        if place > 0 {
            // The gap belongs to the child before it — see `render_view`.
            ui.add_space(gap * prev_grow);
        }
        prev_grow = grow;

        if step.settled() {
            let inner = ui.push_id(step.token, |ui| {
                render_widget(ui, w, inputs, busy, clicked);
            });
            flow::remember(ui, ui.id(), step.token, inner.response.rect.size());
            continue;
        }

        let full = step.full.unwrap_or(egui::Vec2::ZERO);
        // A little vertical travel as well, so the motion reads as arriving
        // rather than as the row being stretched.
        let dy = (1.0 - grow) * if step.leaving { -8.0 } else { 8.0 };
        let (band, _) = ui.allocate_exact_size(
            egui::vec2(full.x * grow, full.y),
            egui::Sense::hover(),
        );
        // Drawn at its own size and cut to the band, which is as wide as it has
        // opened. On its first frame it has no size yet: it is given room to
        // lay out in, measured there, and seen from the next frame on.
        let room = egui::Rect::from_min_size(
            band.min + egui::vec2(0.0, dy),
            egui::vec2(
                if full.x > 0.0 { full.x } else { ui.available_width() },
                if full.y > 0.0 { full.y } else { ui.available_height().max(200.0) },
            ),
        );
        // From the top of the room, not centred in it. The room is taller than
        // the child whenever the child's height is not known yet, and a child
        // centred in it was drawn — and then measured — half a room too low:
        // the row stood two hundred pixels tall for as long as the button took
        // to open, with the buttons after it hanging in the middle of the gap.
        let mut inner = ui.child_ui_with_id_source(
            room,
            egui::Layout::left_to_right(egui::Align::Min),
            step.token,
            None,
        );
        inner.set_clip_rect(band.intersect(ui.clip_rect()));
        inner.set_opacity(grow);
        render_widget(&mut inner, w, inputs, busy, clicked);
        let natural = inner.min_rect().size();
        flow::remember(ui, ui.id(), step.token, natural);
        if (natural - full).length() > 0.5 {
            ui.ctx().request_repaint();
        }
    }
}

pub fn render_widgets(
    ui: &mut egui::Ui,
    widgets: &[Widget],
    inputs: &mut HashMap<String, String>,
    busy: Option<&Action>,
    clicked: &mut Option<Invoke>,
) {
    for w in widgets {
        render_widget(ui, w, inputs, busy, clicked);
    }
}

pub fn render_widget(
    ui: &mut egui::Ui,
    widget: &Widget,
    inputs: &mut HashMap<String, String>,
    busy: Option<&Action>,
    clicked: &mut Option<Invoke>,
) {
    match widget {
        Widget::Label { text, style } => {
            ui.label(styled(text, *style));
        }
        Widget::Text {
            id,
            label,
            placeholder,
            multiline,
            default,
            password,
            on_change,
            locked_by,
        } => {
            if !label.is_empty() {
                ui.label(styled(label, LabelStyle::Weak));
            }
            // Read before this field's own entry is borrowed: the box that
            // locks it lives in the same map.
            let locked = !locked_by.is_empty()
                && inputs.get(locked_by).is_some_and(|v| v == "true");
            let value = field_value(ui, id, default, inputs);
            let before = value.clone();
            // A locked field is drawn as it is, greyed, and takes no input.
            ui.add_enabled_ui(!locked, |ui| {
                if *multiline {
                    ui.add(
                        egui::TextEdit::multiline(value)
                            .desired_rows(4)
                            .desired_width(f32::INFINITY)
                            .hint_text(placeholder.as_str()),
                    );
                } else {
                    // Single-line fields — including password/secret ones — get
                    // the animated focus border.
                    text_field(ui, value, placeholder.as_str(), f32::INFINITY, *password);
                }
            });
            // A field that tells the module as it is typed, so a form can act
            // on what is in it rather than waiting for a button — a button
            // whose own state depends on the field cannot wait for itself.
            //
            // Every keystroke, so a module that takes this on should answer
            // cheaply: redraw its form, and nothing more.
            if let (Some(a), true) = (on_change, *value != before) {
                let mut args = a.args.clone();
                // The new text goes with the call, so the module does not have
                // to guess which of its fields was typed in.
                args.insert(id.clone(), Value::String(value.clone()));
                *clicked = Some(Invoke {
                    action: Action {
                        capability: a.capability.clone(),
                        method: a.method.clone(),
                    },
                    args,
                    open_in_tab: false,
                    dismiss: false,
                    confirm: None,
                    needs: Vec::new(),
                });
            }
        }
        Widget::Select {
            id,
            label,
            options,
            default,
            on_change,
        } => {
            if !label.is_empty() {
                ui.label(styled(label, LabelStyle::Weak));
            }
            let initial = if default.is_empty() {
                options.first().cloned().unwrap_or_default()
            } else {
                default.clone()
            };
            let value = field_value(ui, id, &initial, inputs);
            let before = value.clone();
            dropdown(ui, id.clone(), value, options);
            if let (Some(a), true) = (on_change, *value != before) {
                let mut args = a.args.clone();
                // The new value goes with the call, so the module does not have
                // to guess which of its dropdowns moved.
                args.insert(id.clone(), Value::String(value.clone()));
                *clicked = Some(Invoke {
                    action: Action {
                        capability: a.capability.clone(),
                        method: a.method.clone(),
                    },
                    args,
                    open_in_tab: false,
                    dismiss: false,
                    confirm: None,
                    needs: Vec::new(),
                });
            }
        }
        Widget::File {
            id,
            label,
            placeholder,
            default,
            accepts,
            directory,
            browse,
            browse_dir,
        } => {
            if !label.is_empty() {
                ui.label(styled(label, LabelStyle::Weak));
            }
            let value = field_value(ui, id, default, inputs);
            let mut path = value.clone();
            let browse_label = if browse.is_empty() {
                "Browse…"
            } else {
                browse
            };
            if file_field(
                ui,
                id,
                &mut path,
                placeholder,
                browse_label,
                browse_dir,
                Accepts::of(accepts, *directory),
            ) {
                *value = path;
            }
        }
        Widget::Checkbox { id, label, default, on_change } => {
            // Through `field_value`, like every other field: a module that
            // turns its own box off must be able to.
            let entry = field_value(ui, id, &default.to_string(), inputs);
            let mut on = entry.as_str() == "true";
            let before = on;
            toggle(ui, &mut on, label);
            *entry = on.to_string();
            if let (Some(a), true) = (on_change, on != before) {
                let mut args = a.args.clone();
                // The new state goes with the call, so the module does not
                // have to guess which of its boxes was clicked.
                args.insert(id.clone(), Value::Bool(on));
                *clicked = Some(Invoke {
                    action: Action {
                        capability: a.capability.clone(),
                        method: a.method.clone(),
                    },
                    args,
                    open_in_tab: false,
                    dismiss: false,
                    confirm: None,
                    needs: Vec::new(),
                });
            }
        }
        Widget::Step { label, state } => {
            // `horizontal_top`, and a label told to wrap: inside a plain
            // `horizontal` the available width is unbounded, so a long step —
            // a host that failed with a reason, a note about what could not be
            // read — ran off the right edge with no way to read the rest of it.
            ui.horizontal_top(|ui| {
                step_icon(ui, label, state);
                ui.add_space(8.0);
                let s = match state.as_str() {
                    "loading" => LabelStyle::Strong,
                    "done" => LabelStyle::Normal,
                    _ => LabelStyle::Weak,
                };
                ui.add(egui::Label::new(styled(label, s)).wrap());
            });
        }
        Widget::Button {
            text,
            action,
            style,
            enabled,
            args,
            open_in_tab,
            dismiss,
            confirm,
            icon,
            needs,
        } => {
            let running = busy == Some(action);
            let missing: Vec<String> =
                crate::unmet(ui.ctx(), needs).into_iter().cloned().collect();
            let offered = !missing.is_empty();
            // Module buttons use the shared animated widgets, so a module's UI
            // animates just like the host's chrome.
            let draw = |ui: &mut egui::Ui| {
                ui.add_enabled_ui(*enabled, |ui| {
                    if !icon.is_empty() {
                        // The label becomes the tooltip: an icon with no name
                        // is a guess, and this one deletes things.
                        let resp = icon_button(ui, icon, matches!(style, ButtonStyle::Danger));
                        if offered {
                            offer_halo(ui, resp.rect);
                        }
                        return resp.on_hover_text(text);
                    }
                    if offered {
                        return offer_button(ui, text, egui::Vec2::ZERO)
                            .on_hover_text(tr("optional.hint"));
                    }
                    match style {
                        ButtonStyle::Primary => primary_button(ui, text, egui::Vec2::ZERO),
                        ButtonStyle::Danger => danger_button(ui, text, egui::Vec2::ZERO),
                        ButtonStyle::Default => outline_button(ui, text, egui::Vec2::ZERO),
                    }
                })
                .inner
            };
            // Only a *running* button needs a strip of its own, to hold the
            // spinner beside it. Giving every button one defeated wrapping in
            // the row above: a nested horizontal layout does not wrap, so a
            // strip of them ran off the edge however much the parent wanted to
            // fold it onto a second line.
            let resp = if running {
                ui.horizontal(|ui| {
                    let resp = draw(ui);
                    ui.add_space(6.0);
                    ui.spinner(); // animates while this action is in flight
                    resp
                })
                .inner
            } else {
                draw(ui)
            };
            if resp.clicked() {
                *clicked = Some(Invoke {
                    action: action.clone(),
                    args: args.clone(),
                    open_in_tab: *open_in_tab,
                    dismiss: *dismiss,
                    confirm: confirm.clone(),
                    needs: missing,
                });
            }
        }
        Widget::Separator => {
            ui.separator();
        }
        // Only meaningful inside a Row, which handles it; on its own it is
        // nothing rather than an error.
        Widget::Spacer => {}
        Widget::DateField {
            id,
            label,
            placeholder,
            default,
            time,
        } => {
            if !label.is_empty() {
                ui.label(styled(label, LabelStyle::Weak));
            }
            let value = field_value(ui, id, default, inputs);
            let mut v = value.clone();
            if date_field(ui, id, &mut v, placeholder, *time) {
                *value = v;
            }
        }
        Widget::Chrome { children } => {
            render_widgets(ui, children, inputs, busy, clicked);
        }
        Widget::Sidebar { .. } => crate::sidebar::render(ui, widget, inputs, busy, clicked),
        Widget::Terminal { .. } => crate::terminal::render(ui, widget, inputs, clicked),
        Widget::Commander { .. } => crate::commander::render(ui, widget, clicked),
        Widget::Row { children } => {
            // A row of many things — a strip of category buttons, a long list of
            // actions — is wider than the window before anybody notices, and the
            // page scrolls only downwards: whatever overran the right edge could
            // not be reached at all, and it widened the page for everything
            // below it, pushing a table's last columns out of reach too. Rows
            // wrap onto a second line instead.
            //
            // Only a row that is all buttons. A field in a wrapped row takes
            // the width it is offered and pushes what follows off the end, and
            // a spacer means the author is placing things against the right
            // edge themselves — neither survives being wrapped, and a strip of
            // buttons is the case that actually overruns.
            let all_buttons = children.len() > 1
                && children
                    .iter()
                    .all(|c| matches!(c, Widget::Button { .. } | Widget::Label { .. }));
            if all_buttons {
                // Broken into lines here rather than by asking egui to wrap.
                // Each button draws inside a scope of its own, and a scope asks
                // for the whole of the line that is left — so egui never sees a
                // widget that does not fit and never wraps, however the layout
                // is configured. Measuring the buttons and deciding where the
                // lines end is the one way that actually holds.
                let room = ui.available_width();
                let gap = ui.spacing().item_spacing.x;
                let mut line: Vec<&Widget> = Vec::new();
                let mut used = 0.0;
                for c in children {
                    let w = button_width(ui, c);
                    if !line.is_empty() && used + gap + w > room {
                        let row: Vec<Widget> = line.iter().map(|c| (*c).clone()).collect();
                        ui.horizontal(|ui| {
                            render_row_flow(ui, &row, inputs, busy, clicked);
                        });
                        line.clear();
                        used = 0.0;
                    }
                    used += if line.is_empty() { w } else { gap + w };
                    line.push(c);
                }
                if !line.is_empty() {
                    let row: Vec<Widget> = line.iter().map(|c| (*c).clone()).collect();
                    ui.horizontal(|ui| {
                        render_row_flow(ui, &row, inputs, busy, clicked);
                    });
                }
                return;
            }
            // Top-align so a row of mixed-height widgets (e.g. buttons) lines up
            // by their tops instead of being vertically centered.
            ui.horizontal_top(|ui| {
                // Anything after a spacer hugs the right edge. Laid out
                // right-to-left, so the tail is rendered in reverse to come out
                // in the order it was written.
                if let Some(at) = children.iter().position(|c| matches!(c, Widget::Spacer)) {
                    let (head, tail) = children.split_at(at);
                    render_widgets(ui, head, inputs, busy, clicked);
                    // The rest of the width and none of the height. Asked for
                    // with `with_layout`, the tail was handed all the height
                    // left below the row and centred in it: in a pop-up, which
                    // has a screenful to spare, each such row came out a
                    // screen tall with its button halfway down.
                    ui.allocate_ui_with_layout(
                        egui::vec2(ui.available_width(), 0.0),
                        egui::Layout::right_to_left(egui::Align::Min),
                        |ui| {
                            for c in tail[1..].iter().rev() {
                                render_widget(ui, c, inputs, busy, clicked);
                            }
                        },
                    );
                    return;
                }
                // Path and text fields ask for all the width there is, so one
                // in a row takes the lot: three thresholds side by side came out
                // as one wide box and two stubs, and — worse — anything *after*
                // a field was pushed off the right edge of the window, where it
                // could not be reached at all. A search box followed by a button
                // is a button nobody can press.
                //
                // So a row with a field in it is shared out: every child gets an
                // equal slice, the fields are held to theirs, and the rest take
                // the width they need. A row with no field keeps its natural
                // layout, which is what a row of buttons wants.
                let greedy = children.iter().filter(|c| takes_the_width(c)).count();
                if greedy == 0 || children.len() < 2 {
                    render_row_flow(ui, children, inputs, busy, clicked);
                    return;
                }
                let gap = ui.spacing().item_spacing.x;
                // Divided by every child, not by the fields alone: the buttons
                // and labels beside them need room too, and their widths are
                // not known until they are drawn.
                let fixed: f32 = gap * (children.len().saturating_sub(1)) as f32;
                let share = ((ui.available_width() - fixed) / children.len() as f32).max(72.0);
                for c in children {
                    if takes_the_width(c) {
                        // A field's label sits *beside* its box here, so it is
                        // centred against it rather than left on its top edge.
                        // The zero desired height is what keeps that honest:
                        // centring inside a region that was given the pop-up's
                        // whole remaining height puts the pair in the middle of
                        // a band of empty space. The row itself stays
                        // top-aligned, which is what a row of buttons wants.
                        ui.allocate_ui_with_layout(
                            egui::vec2(share, 0.0),
                            egui::Layout::left_to_right(egui::Align::Center),
                            |ui| render_widget(ui, c, inputs, busy, clicked),
                        );
                    } else {
                        render_widget(ui, c, inputs, busy, clicked);
                    }
                }
            });
        }
        Widget::Table {
            columns,
            rows,
            row_ids,
            menu,
            row_menus,
            on_activate,
            row_levels,
        } => render_table(
            ui,
            columns,
            rows,
            row_ids,
            menu,
            row_menus,
            on_activate.as_ref(),
            row_levels,
            clicked,
        ),
        Widget::Chart { title, data } => render_chart(ui, title, data),
        Widget::Donut {
            title,
            data,
            centre,
        } => crate::donut::render_donut(ui, title, data, centre),
        Widget::Diagram {
            title,
            nodes,
            edges,
            fill,
            on_activate,
        } => crate::diagram::render_diagram_in(
            ui,
            title,
            nodes,
            edges,
            *fill,
            on_activate.as_ref(),
            clicked,
        ),
    }
}

/// The value a field shows: what the person typed, unless the module has since
/// said something different.
///
/// A field's value belongs to the person once they have touched it, so the
/// default cannot simply win every frame — that would wipe out what is being
/// typed. But a module *rewriting* a field is how several screens work: a
/// folder chosen with a button joining the list of places, a form restored from
/// what was saved, a value corrected after it was read back. Those were
/// impossible, because an input that existed was never written to again.
///
/// So the default wins exactly when it has changed since this field last saw
/// it, which is the module saying something new rather than repeating itself.
fn field_value<'a>(
    ui: &egui::Ui,
    id: &str,
    default: &str,
    inputs: &'a mut HashMap<String, String>,
) -> &'a mut String {
    let key = egui::Id::new(("limen_field_default", id));
    let last: Option<String> = ui.data(|d| d.get_temp(key));
    let said_something_new = last.as_deref().is_some_and(|l| l != default);
    if last.as_deref() != Some(default) {
        ui.data_mut(|d| d.insert_temp(key, default.to_string()));
    }
    let slot = inputs
        .entry(id.to_string())
        .or_insert_with(|| default.to_string());
    if said_something_new {
        *slot = default.to_string();
    }
    slot
}

/// Render a [`Widget::Chart`] as labelled horizontal bars scaled to the largest
/// value, with the value shown at the end of each row.
pub fn render_chart(ui: &mut egui::Ui, title: &str, data: &[ChartBar]) {
    if !title.is_empty() {
        ui.label(egui::RichText::new(title).strong());
        ui.add_space(2.0);
    }
    if data.is_empty() {
        return;
    }
    let max = data
        .iter()
        .map(|b| b.value)
        .fold(0.0_f64, f64::max)
        .max(f64::MIN_POSITIVE);
    let font = egui::TextStyle::Body.resolve(ui.style());
    let measure = |s: &str| {
        ui.fonts(|f| {
            f.layout_no_wrap(s.to_owned(), font.clone(), color::TEXT)
                .size()
                .x
        })
    };
    let label_w = data
        .iter()
        .map(|b| measure(&b.label))
        .fold(0.0_f32, f32::max)
        .clamp(24.0, 200.0);
    let gap = 8.0;
    let val_w = 52.0;
    let row_h = font.size + 8.0;

    for b in data {
        let (rect, _) = ui.allocate_exact_size(
            egui::vec2(ui.available_width(), row_h),
            egui::Sense::hover(),
        );
        // Label.
        ui.painter().text(
            egui::pos2(rect.left(), rect.center().y),
            egui::Align2::LEFT_CENTER,
            &b.label,
            font.clone(),
            color::TEXT,
        );
        // Bar track + filled portion.
        let bx = rect.left() + label_w + gap;
        let bar_area = (rect.right() - val_w - gap - bx).max(24.0);
        let bh = row_h * 0.58;
        let track = egui::Rect::from_min_size(
            egui::pos2(bx, rect.center().y - bh / 2.0),
            egui::vec2(bar_area, bh),
        );
        ui.painter().rect_filled(
            track,
            egui::Rounding::ZERO,
            with_alpha(color::BG_WIDGET, 0.55),
        );
        let frac = (b.value / max).clamp(0.0, 1.0) as f32;
        let fill = egui::Rect::from_min_size(track.min, egui::vec2(bar_area * frac, bh));
        ui.painter()
            .rect_filled(fill, egui::Rounding::ZERO, color::ACCENT);
        // Value.
        ui.painter().text(
            egui::pos2(rect.right(), rect.center().y),
            egui::Align2::RIGHT_CENTER,
            fmt_num(b.value),
            font.clone(),
            color::TEXT_MUTED,
        );
    }
}

/// Format a chart value: integers without a decimal, otherwise two places.
pub fn fmt_num(v: f64) -> String {
    if v.fract().abs() < 1e-9 {
        format!("{}", v as i64)
    } else {
        format!("{v:.2}")
    }
}

/// Where [`render_view`] parks the current entrance's start time, for widgets
/// that clock themselves rather than taking a stagger index from the top level.
pub fn view_reveal_id() -> egui::Id {
    egui::Id::new("limen_view_reveal")
}

pub fn styled(text: &str, style: LabelStyle) -> egui::RichText {
    let rt = egui::RichText::new(text);
    match style {
        LabelStyle::Normal => rt,
        LabelStyle::Heading => rt.heading(),
        LabelStyle::Strong => rt.strong(),
        LabelStyle::Weak => rt.color(color::TEXT_MUTED),
        LabelStyle::Mono => rt.monospace(),
    }
}

// --------------------------------------------------------------------------- //
// A tiny Markdown renderer — just enough for GitHub release notes (headings,
// bold, inline code, bullet lists, links). Not full CommonMark; anything it
// doesn't recognise degrades to readable text.
// --------------------------------------------------------------------------- //

/// [`collect_params`] for a view that may not be there yet — a tab still
/// loading has inputs but no screen to read them from.
pub fn collect_params_opt(view: Option<&View>, inputs: &HashMap<String, String>) -> Value {
    view.map_or_else(
        || Value::Object(Default::default()),
        |v| collect_params(v, inputs),
    )
}

/// Gather the current values of every input widget into a params object,
/// keyed by widget `id`.
pub fn collect_params(view: &View, inputs: &HashMap<String, String>) -> Value {
    let mut map = serde_json::Map::new();
    collect_ids(&view.widgets, inputs, &mut map);
    Value::Object(map)
}

/// Every input id a view declares.
///
/// A widget's `default` only seeds its entry the first time it is drawn, so a
/// pop-up whose fields are left behind when it closes would reopen showing what
/// was typed and abandoned — a Cancel that cancels nothing. The caller forgets
/// these when the pop-up goes, and the next open takes the module's values again.
pub fn widget_ids(view: &View) -> Vec<String> {
    fn walk(widgets: &[Widget], out: &mut Vec<String>) {
        for w in widgets {
            match w {
                Widget::Text { id, .. }
                | Widget::Select { id, .. }
                | Widget::File { id, .. }
                | Widget::DateField { id, .. }
                | Widget::Checkbox { id, .. } => out.push(id.clone()),
                Widget::Row { children } | Widget::Chrome { children } => walk(children, out),
                Widget::Sidebar { body, .. } => walk(body, out),
                _ => {}
            }
        }
    }
    let mut out = Vec::new();
    walk(&view.widgets, &mut out);
    out
}

pub fn collect_ids(
    widgets: &[Widget],
    inputs: &HashMap<String, String>,
    map: &mut serde_json::Map<String, Value>,
) {
    for w in widgets {
        match w {
            Widget::Text { id, .. }
            | Widget::Select { id, .. }
            | Widget::File { id, .. }
            | Widget::DateField { id, .. } => {
                if let Some(v) = inputs.get(id) {
                    map.insert(id.clone(), Value::String(v.clone()));
                }
            }
            Widget::Checkbox { id, default, .. } => {
                let on = inputs.get(id).map(|s| s == "true").unwrap_or(*default);
                map.insert(id.clone(), Value::Bool(on));
            }
            Widget::Row { children } | Widget::Chrome { children } => {
                collect_ids(children, inputs, map)
            }
            Widget::Sidebar { body, .. } => collect_ids(body, inputs, map),
            _ => {}
        }
    }
}

/// How wide a button will draw, for deciding where a row of them breaks.
///
/// The same measurement the button itself makes: its text uppercased in the
/// button font, plus the padding `filled_button` and `outline_button` add. An
/// icon button is square-ish and fixed, so it is given its height.
fn button_width(ui: &egui::Ui, w: &Widget) -> f32 {
    let Widget::Button { text, icon, .. } = w else {
        // Anything else in a button strip — a label between groups — measured
        // as its own text, which is close enough to break a line on.
        if let Widget::Label { text, .. } = w {
            let font = egui::TextStyle::Body.resolve(ui.style());
            return ui.fonts(|f| {
                f.layout_no_wrap(text.clone(), font, color::TEXT).size().x
            });
        }
        return 0.0;
    };
    if !icon.is_empty() {
        return 34.0;
    }
    let font = egui::TextStyle::Button.resolve(ui.style());
    let galley = ui.fonts(|f| f.layout_no_wrap(text.to_uppercase(), font, color::ON_ACCENT));
    galley.size().x + 40.0
}
