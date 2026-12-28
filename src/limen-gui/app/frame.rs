//! The frame loop: everything drawn, and every intent collected, once per
//! frame.

use super::*;

/// How long a change of UI scale takes to travel, in seconds. Short: every
/// widget in the window moves at once, and a long zoom reads as the
/// application labouring rather than as a setting being applied.
const SCALE_SECS: f64 = 0.28;

/// The lattice the travelling scale is rounded onto, in percent.
///
/// egui keeps one font atlas per `pixels_per_point` and builds it the first
/// time it sees one, so every distinct value along the way costs an atlas
/// build and a texture upload. Rounding ties that cost to the distance
/// travelled instead of to the refresh rate: a 25% change rebuilds thirteen
/// atlases whether the screen runs at 60Hz or 240Hz. 2% of a 14px glyph is
/// sub-pixel, so the motion still reads as continuous.
const SCALE_STEP: f32 = 2.0;

/// How long an arriving page takes to fade in, in seconds, and how far it
/// rises on the way.
///
/// Short, and shorter than the item staggers inside the pages: the transition
/// is there to say *the screen changed*, and anything longer puts a wait
/// between a click on the nav and the page being readable.
const PAGE_SECS: f64 = 0.16;
const PAGE_RISE: f32 = 10.0;

/// The tab strip's margin above and below its row of tabs.
const STRIP_PAD_Y: f32 = 4.0;

/// The tab strip's height until it has been measured: a 26px row of tabs and
/// its margins.
const STRIP_H: f32 = 26.0 + 2.0 * STRIP_PAD_Y;

/// How long the tab strip takes to fold away when the last tab closes — the
/// workspace growing into its place — or to unfold when one opens.
const STRIP_SECS: f32 = 0.22;

/// How long the title bar takes to change between showing everything and its
/// compact form: what it held fades away as the menu button slides in.
const BAR_SECS: f32 = 0.2;

/// How wide the left panel is: what the title bar held, then the tabs.
const DRAWER_W: f32 = 248.0;

/// Limen's own pages, in the order the menu lists them.
fn nav_pages() -> Vec<(String, Tab)> {
    vec![
        (i18n::t("nav.about"), Tab::About),
        (i18n::t("nav.modules"), Tab::Modules),
        (i18n::t("nav.categories"), Tab::Categories),
        (i18n::t("nav.vault"), Tab::Vault),
        (i18n::t("nav.openpgp"), Tab::OpenPgp),
    ]
}

/// What the menu of pages says while it is shut: the page that is open.
///
/// The pages reached by their own buttons are named as well, so the bar says
/// where you are wherever that is. A module's tab is not one of Limen's pages
/// and is named by the tabs; over one of those the menu is just a menu.
fn nav_shown(pages: &[(String, Tab)], active: Option<&Tab>) -> String {
    match active {
        Some(Tab::Settings) => i18n::t("nav.settings"),
        Some(Tab::Developer) => i18n::t("nav.developer"),
        Some(Tab::Update) => i18n::t("nav.update_available"),
        Some(tab) => pages
            .iter()
            .find(|(_, page)| page == tab)
            .map(|(label, _)| label.clone())
            .unwrap_or_else(|| i18n::t("nav.menu")),
        None => i18n::t("nav.menu"),
    }
}

/// Whether the title bar goes compact: its row has `avail`, and showing
/// everything `needs` this much (0: not measured yet, so it is tried in
/// full). Once compact it takes a little more room to go back, so a window
/// held at the edge of fitting does not flip between the two.
fn bar_goes_compact(was: bool, avail: f32, needs: f32) -> bool {
    needs > 0.0 && avail < needs + if was { 24.0 } else { 0.0 }
}

impl eframe::App for LimenApp {
    /// Clear transparent during the startup splash so only the floating icons
    /// show over the desktop; opaque warm-black once the app takes over.
    fn clear_color(&self, _visuals: &egui::Visuals) -> [f32; 4] {
        if self.splash_done {
            let c = ui::color::BG;
            [
                c.r() as f32 / 255.0,
                c.g() as f32 / 255.0,
                c.b() as f32 / 255.0,
                1.0,
            ]
        } else {
            [0.0, 0.0, 0.0, 0.0]
        }
    }

    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        let now_t = ctx.input(|i| i.time);
        self.drain_events(now_t);
        self.drain_file_picks();
        self.account.poll();
        self.follow_sign_in();
        // A polling chain that asked for a pause between its steps: take the
        // next step when it is due, and ask to be drawn again when it is.
        // Without the pause the chain asks as fast as the module can answer,
        // and the application spends its frames parsing screens instead of
        // drawing them or noticing a click.
        if let Some(left) = self.due_now() {
            ctx.request_repaint_after(left);
        }
        // A language change retypes every string in the chrome; nothing else
        // asks for the frames that plays over.
        if i18n::switching() {
            ctx.request_repaint();
        }
        // Keep the screen→UI mapping current, so a file drag (during which the
        // window system stops reporting the pointer) can still be located.
        ui::cursor::calibrate(ctx);
        // A file drag produces exactly one event — `HoveredFile` — and then
        // silence: no cursor motion is reported for its duration. egui would go
        // idle on the very next frame, freezing the cursor sample taken as the
        // drag entered, so the drop zone would follow nothing. Keep asking for
        // frames while one is in flight, and only then.
        if ctx.input(|i| !i.raw.hovered_files.is_empty()) {
            ctx.request_repaint();
        }

        // Apply the global UI scale. `ui_scale` is the chosen one; the zoom
        // travels to it so the whole window grows into the new size instead of
        // snapping (set_zoom_factor no-ops if unchanged).
        if self.zoom.step(self.ui_scale, now_t, SCALE_SECS) {
            ctx.request_repaint();
        }
        ctx.set_zoom_factor(self.zoom.on_grid(SCALE_STEP) / 100.0);

        // The window is created hidden; on the first frame centre it on the
        // monitor and reveal it, so the splash appears cleanly mid-screen instead
        // of flashing a dark, unfocused window at the default position.
        if !self.window_shown {
            let size = egui::vec2(980.0, 640.0);
            if let Some(mon) = ctx.input(|i| i.viewport().monitor_size) {
                let pos = egui::pos2(
                    ((mon.x - size.x) * 0.5).max(0.0),
                    ((mon.y - size.y) * 0.5).max(0.0),
                );
                ctx.send_viewport_cmd(egui::ViewportCommand::OuterPosition(pos));
            }
            ctx.send_viewport_cmd(egui::ViewportCommand::Visible(true));
            ctx.send_viewport_cmd(egui::ViewportCommand::Focus);
            self.window_shown = true;
        }

        // Warm the font atlas over the first few frames while the window is still
        // a blank transparent canvas — *before* the splash starts. The glyph
        // rasterization hitches, but nothing is drawn yet (the window is
        // transparent, showing the desktop) and the splash clock hasn't started,
        // so it's invisible. Warming several frames lets the pixels-per-point /
        // zoom settle first, and returning early keeps the hitch off the splash
        // animation, which then plays smoothly against a settled atlas.
        const WARM_FRAMES: u32 = 6;
        if self.fonts_warm_frames < WARM_FRAMES {
            self.fonts_warm_frames += 1;
            prewarm_fonts(ctx);
            ctx.request_repaint();
            return;
        }

        // Startup splash in the centred window: the marks fade transparent→opaque,
        // hold opaque ~1s, then a 2s exit animation, after which the window
        // maximizes and the app takes over. Worker events keep draining above.
        // Skipped when animations are off.
        if !self.splash_done {
            let start = *self.splash_start.get_or_insert(now_t);
            let elapsed = (now_t - start) as f32;
            // With animations off, keep the transparent lead (so the clumsy opaque
            // startup frames stay hidden), then show the marks statically — no
            // fade/scanline motion.
            let dur = if self.animations {
                SPLASH_SECS
            } else {
                SPLASH_LEAD + SPLASH_HOLD
            };
            if elapsed < dur {
                ctx.request_repaint();
                splash_screen(ctx, elapsed, self.animations);
                return;
            }
            self.splash_done = true;
            // Grow into the app: fill the screen once the intro finishes.
            ctx.send_viewport_cmd(egui::ViewportCommand::Maximized(true));
        }

        // Reload is requested from the Modules page (set during the central panel).
        let mut reload = false;
        let mut retry_list = false;

        // Intents collected while rendering, applied after.
        let mut open_tab: Option<Tab> = None;
        // The license is a pop-up, not a tab: it is something you glance at and
        // dismiss, and as a tab it stayed open behind you every time.
        let mut open_license = false;
        let mut open_changes = false;
        let mut switch_to: Option<usize> = None;
        let mut close_idx: Option<usize> = None;
        let mut scale_changed = false;
        let mut anim_changed = false;
        let mut alerts_changed = false;
        let mut lang_changed = false;
        let mut account_action: Option<account::AccountAction> = None;
        // A workspace picked in the switcher; the inner `None` is "no
        // workspace".
        let mut workspace_pick: Option<Option<limen_core::workspace::CurrentWorkspace>> = None;
        let mut dev_applied = false;

        // Custom-decoration resize grips along the window edges/corners.
        ui::window_resize_grips(ctx);

        // Title bar: brand + quick-open buttons + status.
        egui::TopBottomPanel::top("titlebar")
            .frame(
                egui::Frame::none()
                    .fill(ui::color::BG_ELEVATED)
                    .stroke(egui::Stroke::new(
                        1.0_f32,
                        ui::with_alpha(ui::color::ACCENT, 0.18),
                    ))
                    .inner_margin(egui::Margin::symmetric(12.0, 8.0)),
            )
            .show(ctx, |ui| {
                // Whole-bar drag to move the window + double-click to maximize.
                // Done before the row below so its buttons sit on top and keep
                // their own clicks. Constrain the drag zone to the row height —
                // `max_rect` here spans the whole window until content is measured,
                // so an unconstrained rect would hijack clicks on the pages below.
                let full = ui.max_rect();
                let bar_rect =
                    egui::Rect::from_min_max(full.min, egui::pos2(full.max.x, full.min.y + 28.0));
                let bar = ui.interact(
                    bar_rect,
                    egui::Id::new("titlebar_drag"),
                    egui::Sense::click_and_drag(),
                );
                if bar.double_clicked() {
                    let max = ui.input(|i| i.viewport().maximized.unwrap_or(false));
                    ui.ctx()
                        .send_viewport_cmd(egui::ViewportCommand::Maximized(!max));
                }
                if bar.drag_started_by(egui::PointerButton::Primary) {
                    ui.ctx().send_viewport_cmd(egui::ViewportCommand::StartDrag);
                    // The release goes to the window system, not to us.
                    ui::window_took_pointer(ui.ctx());
                }
                // Too narrow for all the bar holds: a menu button, the brand and
                // the window's own buttons stay; the rest is in the left panel.
                let compact = bar_goes_compact(self.bar_compact, ui.available_width(), self.bar_needs);
                self.bar_compact = compact;
                if !compact {
                    self.nav_drawer = false;
                }
                // 0 everything shown, 1 compact. On the way between, what the
                // bar held fades out (or in) while the menu button slides in
                // (or out) from the left and the brand makes room for it.
                let t = ui::smoothstep(ui::anim_bool_ctx(
                    ui.ctx(),
                    egui::Id::new("titlebar_compact"),
                    compact,
                    BAR_SECS,
                ));
                ui.horizontal(|ui| {
                    let row_left = ui.cursor().min.x;
                    let row_right = ui.max_rect().right();
                    if t > 0.0 {
                        const SLOT: f32 = 36.0;
                        let (slot, _) = ui.allocate_exact_size(egui::vec2(SLOT * t, 24.0), egui::Sense::hover());
                        let at = egui::Rect::from_min_size(
                            egui::pos2(slot.min.x - SLOT * (1.0 - t), slot.min.y),
                            egui::vec2(30.0, 24.0),
                        );
                        let mut button = ui.child_ui(at, egui::Layout::left_to_right(egui::Align::Center), None);
                        button.set_clip_rect(slot.intersect(ui.clip_rect()));
                        button.set_opacity(t);
                        if menu_button(&mut button, self.nav_drawer).on_hover_text(i18n::t("nav.menu")).clicked() {
                            self.nav_drawer = !self.nav_drawer;
                        }
                    }
                    // App icon (the ◈ brand mark) in place of the wordmark.
                    let (rect, _) =
                        ui.allocate_exact_size(egui::vec2(24.0, 24.0), egui::Sense::hover());
                    draw_brand(ui.painter(), rect, 1.0);
                    ui.add_space(12.0);
                    let active = self.active_tab();
                    if t < 1.0 {
                        ui.scope(|ui| {
                            ui.set_opacity(1.0 - t);
                            if t > 0.0 {
                                // Too narrow for it by now: cut where the right-hand
                                // group begins rather than fade across it.
                                let mut clip = ui.clip_rect();
                                clip.max.x = clip.max.x.min(row_right - self.bar_right_w - 8.0);
                                ui.set_clip_rect(clip);
                            }
                                // Limen's own pages, as one menu that says
                                // which of them is open — five words across the
                                // bar were most of what made it too wide.
                                let pages = nav_pages();
                                let shown = nav_shown(&pages, active.as_ref());
                                let options: Vec<String> = pages.iter().map(|(label, _)| label.clone()).collect();
                                let mut picked = shown.clone();
                                ui::dropdown_slim(ui, "nav_pages", &mut picked, &options);
                                if picked != shown
                                    && let Some((_, tab)) = pages.into_iter().find(|(label, _)| *label == picked)
                                {
                                    open_tab = Some(tab);
                                }
                                // "Update available" pill, next to Modules.
                                if self.update.is_some() {
                                    ui.add_space(6.0);
                                    if ui::pill(ui, &i18n::t("nav.update_available"), ui::color::ORANGE)
                                        .on_hover_text(i18n::t("nav.update_available_hint"))
                                        .clicked()
                                    {
                                        open_tab = Some(Tab::Update);
                                    }
                                }
                                // Portable-interpreter install indicator (spinner + label),
                                // shown while a runtime like Python is being bundled.
                                if let Some(rt) = &self.installing_runtime {
                                    ui.add_space(8.0);
                                    ui.spinner();
                                    ui.label(
                                        egui::RichText::new(format!("{} {rt}…", i18n::t("nav.installing")))
                                            .small()
                                            .color(ui::color::TEXT_MUTED),
                                    );
                                }
                        });
                    }
                    let left_w = ui.cursor().min.x - row_left;
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        // Window controls (rightmost). GNOME's default title bar
                        // shows only a close button, so on Linux that's all we
                        // draw (double-click still maximizes); Windows/macOS get
                        // the full close · maximize · minimize set.
                        if ui::window_button(ui, ui::WinBtn::Close)
                            .on_hover_text(i18n::t("win.close"))
                            .clicked()
                        {
                            ui.ctx().send_viewport_cmd(egui::ViewportCommand::Close);
                        }
                        if !cfg!(target_os = "linux") {
                            let maximized = ui.input(|i| i.viewport().maximized.unwrap_or(false));
                            let (mbtn, tip) = if maximized {
                                (ui::WinBtn::Restore, i18n::t("win.restore"))
                            } else {
                                (ui::WinBtn::Maximize, i18n::t("win.maximize"))
                            };
                            if ui::window_button(ui, mbtn).on_hover_text(tip).clicked() {
                                ui.ctx().send_viewport_cmd(egui::ViewportCommand::Maximized(
                                    !maximized,
                                ));
                            }
                            if ui::window_button(ui, ui::WinBtn::Minimize)
                                .on_hover_text(i18n::t("win.minimize"))
                                .clicked()
                            {
                                ui.ctx()
                                    .send_viewport_cmd(egui::ViewportCommand::Minimized(true));
                            }
                        }
                        if t < 1.0 {
                            ui.scope(|ui| {
                                ui.set_opacity(1.0 - t);
                                    ui.add_space(6.0);
                                    ui.separator();
                                    ui.add_space(6.0);
                                    if ui::chip(ui, "🛠", active == Some(Tab::Developer))
                                        .on_hover_text(i18n::t("nav.developer"))
                                        .clicked()
                                    {
                                        open_tab = Some(Tab::Developer);
                                    }
                                    if ui::chip(ui, "⚙", active == Some(Tab::Settings))
                                        .on_hover_text(i18n::t("nav.settings"))
                                        .clicked()
                                    {
                                        open_tab = Some(Tab::Settings);
                                    }
                                    // The vault's padlock, beside the gear: shut or open.
                                    self.vault.padlock(ui);
                                    // The account, left of the gear: as the website's header.
                                    if !matches!(
                                        self.account.state,
                                        account::AccountState::Off | account::AccountState::Restoring { who: None }
                                    ) {
                                        ui.add_space(6.0);
                                        ui.separator();
                                        ui.add_space(6.0);
                                        account::account_chip(ui, &self.account, &mut account_action);
                                    }
                                    // The workspace, left of the account.
                                    if self.has_workspaces() {
                                        ui.add_space(6.0);
                                        let pick = workspace_switcher(
                                            ui,
                                            &self.workspaces,
                                            &self.unlisted,
                                            self.workspace.as_ref(),
                                        );
                                        workspace_pick = workspace_pick.take().or(pick);
                                    }
                            });
                        }
                        if t <= 0.0 {
                            // What the row needs to show all of this: what is
                            // left of the gap, and what is right of it. Taken
                            // only while all of it is plainly shown.
                            self.bar_right_w = ui.min_rect().width();
                            self.bar_needs = left_w + self.bar_right_w + 16.0;
                        }
                    });
                });
            });

        // Tab strip: open tabs, each with a close button. A tab *is* the
        // module's session — closing it ends the session.
        //
        // With no tab open there is no strip: it folds away, and the workspace
        // grows into its place rather than jumping. On the way, the strip's
        // height follows the fold, its contents clipped to it, so an opening
        // tab is uncovered as the strip unfolds. Fully open, it is laid out as
        // ever, and that height is what the fold is a fraction of. Snaps when
        // animations are off.
        let strip_h_id = egui::Id::new("tabstrip_full_height");
        let unfolded = ui::smoothstep(ui::anim_bool_ctx(
            ctx,
            egui::Id::new("tabstrip_unfolded"),
            !self.tabs.is_empty() && !self.bar_compact,
            STRIP_SECS,
        ));
        let mut strip = egui::TopBottomPanel::top("tabstrip");
        // On the way: the height the contents may show (None: all of it).
        let mut fold = None;
        if unfolded < 1.0 {
            let full = ctx.data(|d| d.get_temp::<f32>(strip_h_id)).unwrap_or(STRIP_H);
            strip = strip.exact_height(full * unfolded);
            let row = (full - 2.0 * STRIP_PAD_Y).max(0.0);
            fold = Some((row * unfolded, row));
        }
        let strip_shown = strip
            .frame(
                egui::Frame::none()
                    .fill(ui::color::BG)
                    .inner_margin(egui::Margin::symmetric(8.0, STRIP_PAD_Y * unfolded)),
            )
            .show(ctx, |ui| folded(ui, fold, |ui| {
                ui.horizontal(|ui| {
                    // A single-row, horizontally-scrollable tab strip. When the
                    // tabs overflow, nav arrows (« ‹ › ») appear and the mouse
                    // wheel scrolls it.
                    let arrow = |ui: &mut egui::Ui, glyph: &str, enabled: bool| -> bool {
                        let (rect, resp) =
                            ui.allocate_exact_size(egui::vec2(20.0, 26.0), egui::Sense::click());
                        let col = if !enabled {
                            ui::with_alpha(ui::color::TEXT_MUTED, 0.3)
                        } else if resp.hovered() {
                            ui::color::ACCENT
                        } else {
                            ui::color::TEXT_MUTED
                        };
                        ui.painter().text(
                            rect.center(),
                            egui::Align2::CENTER_CENTER,
                            glyph,
                            egui::FontId::proportional(15.0),
                            col,
                        );
                        enabled && resp.clicked()
                    };
                    const STEP: f32 = 220.0;
                    let max_off = (self.tab_content_w - self.tab_view_w).max(0.0);
                    let overflow = max_off > 1.0;
                    let can_left = self.tab_scroll > 0.5;
                    let can_right = self.tab_scroll + 0.5 < max_off;
                    if overflow {
                        if arrow(ui, "«", can_left) {
                            self.tab_scroll_to = Some(0.0);
                        }
                        if arrow(ui, "‹", can_left) {
                            self.tab_scroll_to = Some((self.tab_scroll - STEP).max(0.0));
                        }
                    }
                    let right_reserve = if overflow { 40.0 } else { 0.0 };
                    let sa_width = (ui.available_width() - right_reserve).max(80.0);
                    let mut area = egui::ScrollArea::horizontal()
                        .id_source("tabstrip_scroll")
                        .auto_shrink([false, false])
                        .max_width(sa_width)
                        .scroll_bar_visibility(
                            egui::scroll_area::ScrollBarVisibility::AlwaysHidden,
                        );
                    if let Some(x) = self.tab_scroll_to.take() {
                        area = area.scroll_offset(egui::vec2(x, 0.0));
                    }
                    let out = area.show(ui, |ui| {
                        ui.horizontal(|ui| {
                            ui.spacing_mut().item_spacing.x = 0.0;
                            let font_id = egui::TextStyle::Button.resolve(ui.style());
                            for (i, tab) in self.tabs.iter().enumerate() {
                                let selected = !self.showing_chrome && i == self.active;
                                let text = self.tab_text(ui.ctx(), tab);

                                // Zed-style tab: stable width (the close slot is always
                                // reserved), the × only shows on hover or when active.
                                let pad = 10.0;
                                let close_w = 16.0;
                                let gap = 6.0;
                                let galley = ui.painter().layout_no_wrap(
                                    text,
                                    font_id.clone(),
                                    ui::color::TEXT,
                                );
                                let w = pad + galley.size().x + gap + close_w + pad;
                                let (rect, resp) = ui
                                    .allocate_exact_size(egui::vec2(w, 26.0), egui::Sense::click());
                                // Use the pointer position, not `resp.hovered()`: the close
                                // button below is drawn on top and would otherwise steal the
                                // hover, making the tab flicker as the × shows/hides.
                                let hovered = ui.rect_contains_pointer(rect);

                                // Smoothly fade the hover fill in, and grow the active
                                // underline out from the tab's centre toward its edges.
                                let hover_t = ui::anim_bool(
                                    ui,
                                    resp.id.with("hover"),
                                    hovered && !selected,
                                    0.14,
                                );
                                let active_t =
                                    ui::anim_bool(ui, resp.id.with("active"), selected, 0.05);

                                // Active tab adopts the panel colour; hover fades in.
                                let fill = if selected {
                                    ui::color::BG
                                } else {
                                    let e = ui::color::BG_ELEVATED;
                                    egui::Color32::from_rgba_unmultiplied(
                                        e.r(),
                                        e.g(),
                                        e.b(),
                                        (255.0 * hover_t) as u8,
                                    )
                                };
                                ui.painter().rect_filled(
                                    rect,
                                    egui::Rounding {
                                        nw: 5.0,
                                        ne: 5.0,
                                        sw: 0.0,
                                        se: 0.0,
                                    },
                                    fill,
                                );
                                if active_t > 0.0 {
                                    let half = rect.width() / 2.0 * active_t;
                                    let cx = rect.center().x;
                                    ui.painter().hline(
                                        (cx - half)..=(cx + half),
                                        rect.bottom() - 1.0,
                                        egui::Stroke::new(2.0_f32, ui::color::ACCENT),
                                    );
                                }

                                let text_t = if selected { 1.0 } else { hover_t };
                                let tcol =
                                    ui::lerp_color(ui::color::TEXT_MUTED, ui::color::TEXT, text_t);
                                let tpos = egui::pos2(
                                    rect.left() + pad,
                                    rect.center().y - galley.size().y / 2.0,
                                );
                                ui.painter().galley(tpos, galley, tcol);

                                // Close affordance — only when active or hovered.
                                let mut close_clicked = false;
                                if selected || hovered {
                                    let cc = egui::pos2(
                                        rect.right() - pad - close_w / 2.0,
                                        rect.center().y,
                                    );
                                    let crect = egui::Rect::from_center_size(
                                        cc,
                                        egui::vec2(close_w, close_w),
                                    );
                                    let cresp = ui.interact(
                                        crect,
                                        resp.id.with("close"),
                                        egui::Sense::click(),
                                    );
                                    if cresp.hovered() {
                                        ui.painter().rect_filled(
                                            crect,
                                            egui::Rounding::same(3.0),
                                            ui::color::BG_HOVER,
                                        );
                                    }
                                    ui.painter().text(
                                        cc,
                                        egui::Align2::CENTER_CENTER,
                                        "×",
                                        egui::FontId::proportional(15.0),
                                        if cresp.hovered() {
                                            ui::color::TEXT
                                        } else {
                                            ui::color::TEXT_MUTED
                                        },
                                    );
                                    if cresp.clicked() {
                                        close_idx = Some(i);
                                        close_clicked = true;
                                    }
                                }
                                if resp.clicked() && !close_clicked {
                                    switch_to = Some(i);
                                }
                            }
                        })
                    });
                    self.tab_scroll = out.state.offset.x;
                    self.tab_content_w = out.content_size.x;
                    self.tab_view_w = out.inner_rect.width();
                    if overflow {
                        if arrow(ui, "›", can_right) {
                            self.tab_scroll_to = Some((self.tab_scroll + STEP).min(max_off));
                        }
                        if arrow(ui, "»", can_right) {
                            self.tab_scroll_to = Some(max_off);
                        }
                    }
                });
            }));
        if unfolded >= 1.0 {
            let h = strip_shown.response.rect.height();
            ctx.data_mut(|d| d.insert_temp(strip_h_id, h));
        }

        // The left panel of a compact title bar: what the bar held, then the
        // tabs. Picking a page or a tab closes it; closing a tab does not.
        let drawer = egui::SidePanel::left("nav_drawer")
            .resizable(false)
            .exact_width(DRAWER_W)
            .frame(
                egui::Frame::none()
                    .fill(ui::color::BG_ELEVATED)
                    .inner_margin(egui::Margin::symmetric(8.0, 10.0)),
            );
        drawer.show_animated(ctx, self.bar_compact && self.nav_drawer, |ui| {
            egui::ScrollArea::vertical().id_source("nav_drawer_scroll").auto_shrink([false, false]).show(ui, |ui| {
                ui.spacing_mut().item_spacing.y = 2.0;
                let active = self.active_tab();
                let mut pages = vec![
                    (i18n::t("nav.about"), Tab::About),
                    (i18n::t("nav.modules"), Tab::Modules),
                    (i18n::t("nav.categories"), Tab::Categories),
                    (i18n::t("nav.vault"), Tab::Vault),
                    (i18n::t("nav.openpgp"), Tab::OpenPgp),
                ];
                if self.update.is_some() {
                    pages.push((i18n::t("nav.update_available"), Tab::Update));
                }
                pages.push((i18n::t("nav.settings"), Tab::Settings));
                pages.push((i18n::t("nav.developer"), Tab::Developer));
                for (text, tab) in pages {
                    if drawer_row(ui, &text, active.as_ref() == Some(&tab), false).0 {
                        open_tab = Some(tab);
                        self.nav_drawer = false;
                    }
                }
                if let Some(rt) = &self.installing_runtime {
                    ui.horizontal(|ui| {
                        ui.add_space(12.0);
                        ui.spinner();
                        ui.label(
                            egui::RichText::new(format!("{} {rt}…", i18n::t("nav.installing")))
                                .small()
                                .color(ui::color::TEXT_MUTED),
                        );
                    });
                }
                ui.add_space(6.0);
                ui.horizontal(|ui| {
                    ui.add_space(8.0);
                    self.vault.padlock(ui);
                    if !matches!(
                        self.account.state,
                        account::AccountState::Off | account::AccountState::Restoring { who: None }
                    ) {
                        account::account_chip(ui, &self.account, &mut account_action);
                    }
                });
                if self.has_workspaces() {
                    ui.horizontal(|ui| {
                        ui.add_space(8.0);
                        let pick = workspace_switcher(
                            ui,
                            &self.workspaces,
                            &self.unlisted,
                            self.workspace.as_ref(),
                        );
                        workspace_pick = workspace_pick.take().or(pick);
                    });
                }
                ui.add_space(8.0);
                ui.separator();
                ui.add_space(6.0);
                ui.horizontal(|ui| {
                    ui.add_space(12.0);
                    ui.label(egui::RichText::new(i18n::t("nav.tabs")).small().color(ui::color::TEXT_MUTED));
                });
                if self.tabs.is_empty() {
                    ui.horizontal(|ui| {
                        ui.add_space(12.0);
                        ui.label(egui::RichText::new(i18n::t("nav.no_tabs")).weak());
                    });
                }
                for (i, tab) in self.tabs.iter().enumerate() {
                    let text = self.tab_text(ui.ctx(), tab);
                    let selected = !self.showing_chrome && i == self.active;
                    let (picked, closed) = drawer_row(ui, &text, selected, true);
                    if closed {
                        close_idx = Some(i);
                    } else if picked {
                        switch_to = Some(i);
                        self.nav_drawer = false;
                    }
                }
            });
        });

        // Central content for the active tab (split-borrow to mutate inputs etc).
        let mut action: Option<ui::Invoke> = None;
        // Which optional capabilities the view about to be drawn may count on:
        // what its buttons are marked by.
        let owner = match self.active_tab() {
            Some(Tab::Module(name)) => Some(name),
            _ => None,
        };
        let met = self.met_capabilities(owner.as_deref());
        ui::set_met_capabilities(ctx, Some(met));
        let mut open_module: Option<String> = None;
        let mut remove_module: Option<String> = None;
        // Set by the one button an inactive module has — on its tab, or on its
        // card in the manager, which names the module.
        let mut show_panic = false;
        let mut check_panic: Option<String> = None;
        let inactive_modules = self.inactive_modules();
        let card_marks = self.card_marks();
        let mut add_module: Option<String> = None;
        let mut update_module: Option<String> = None;
        // The star clicked this frame; applied after the borrow of `self` the
        // page drawing holds is released.
        let mut toggle_favorite: Option<String> = None;
        // The same, for the category menu on a card.
        let mut toggle_category: Option<(String, String)> = None;
        let mut create_category: Option<String> = None;
        let mut delete_category: Option<String> = None;
        let mut do_update = false;
        let update_unsigned = self.update_unsigned.clone();
        let active_tab = self.active_tab();
        let update_info = self.update.clone();
        let updating = self.updating;
        // Arm the reveal on first show of the Modules tab; the filter-change replay
        // is handled inside `modules_page` so it lands on the same frame as the
        // click (avoiding a one-frame flash).
        if active_tab == Some(Tab::Modules) {
            self.modules_revealed_at.get_or_insert(now_t);
        } else {
            self.modules_revealed_at = None;
        }
        if active_tab == Some(Tab::About) {
            self.about_revealed_at.get_or_insert(now_t);
        } else {
            self.about_revealed_at = None;
        }
        if active_tab == Some(Tab::Categories) {
            self.categories_revealed_at.get_or_insert(now_t);
        } else {
            self.categories_revealed_at = None;
        }
        if active_tab == Some(Tab::Vault) {
            self.vault_revealed_at.get_or_insert(now_t);
        } else {
            self.vault_revealed_at = None;
        }
        if active_tab == Some(Tab::Settings) {
            self.settings_revealed_at.get_or_insert(now_t);
        } else {
            self.settings_revealed_at = None;
        }
        if active_tab == Some(Tab::Developer) {
            self.developer_revealed_at.get_or_insert(now_t);
        } else {
            self.developer_revealed_at = None;
        }
        let module_reveal = match &active_tab {
            Some(Tab::Module(n)) => {
                if self.module_reveal.as_ref().map(|(m, _)| m.as_str()) != Some(n.as_str()) {
                    self.module_reveal = Some((n.clone(), now_t));
                }
                self.module_reveal.as_ref().map_or(now_t, |&(_, t)| t)
            }
            _ => {
                self.module_reveal = None;
                now_t
            }
        };
        // A page swap is a change of place, not of contents. Without a
        // transition the nav swaps one screenful for another between two
        // frames, which reads as a teleport however well the items inside the
        // new page animate — and the items of a page that is mostly chrome (a
        // heading, a separator, a form) have little to animate at all.
        let page_since = page_arrived(&mut self.page_at, active_tab.clone(), now_t);
        let about_reveal = self.about_revealed_at.unwrap_or(now_t);
        let settings_reveal = self.settings_revealed_at.unwrap_or(now_t);
        // An agreement with an organization the Settings page was asked
        // to take back, by workspace id.
        let mut take_back = None;
        {
            let LimenApp {
                modules,
                git_installed,
                git_meta,
                standing,
                report_pages,
                available_updates,
                view,
                view_error,
                inactive,
                inputs,
                output,
                busy_action,
                fatal,
                search,
                filter,
                remote,
                remote_error,
                remote_old,
                remote_loading,
                installing,
                installing_runtime,
                dev_tab,
                logs,
                log_autoscroll,
                vault,
                openpgp,
                ui_scale,
                animations,
                alerts,
                language,
                dev_mode_on,
                dev_limen_path,
                dev_modules_path,
                removing,
                favorites,
                categories,
                categories_revealed_at,
                vault_revealed_at,
                category_filter,
                official_only,
                new_category,
                modules_revealed_at,
                shown_filter,
                remote_arrivals,
                developer_revealed_at,
                shown_dev_tab,
                detail_tabs,
                organizations,
                ..
            } = self;
            let content_margin = 16.0_f32;
            let content_frame = egui::Frame::none()
                .fill(ui::color::BG)
                .inner_margin(egui::Margin::same(content_margin));
            let content = egui::CentralPanel::default()
                .frame(content_frame)
                .show(ctx, |ui| {
                    // Framed HUD corner brackets, evenly inset from the window edge;
                    // the panel margin keeps page content padded inside them.
                    let outer = ui.max_rect().expand(content_margin);
                    ui::corner_brackets(ui.painter(), outer, 18.0, 8.0, 0.55);
                    if let Some(err) = fatal {
                        ui.colored_label(egui::Color32::LIGHT_RED, i18n::t("app.engine_failed"));
                        ui.add_space(4.0);
                        ui.monospace(err.as_str());
                        return;
                    }
                    // The arriving page fades in and rises the last few
                    // pixels into place. Set on the `Ui` rather than wrapped
                    // around the pages in a scope, so every page gets it
                    // without being touched, and so the brackets painted above
                    // stay solid — they belong to the window, not the page.
                    //
                    // The per-page item staggers play inside this: a card at
                    // half opacity inside a page at half opacity is a quarter
                    // of the way in, which is where it should be.
                    let arriving = ui::reveal_t(ui, 0, page_since, now_t, 0.0, PAGE_SECS);
                    ui.set_opacity(arriving);
                    ui.add_space((1.0 - arriving) * PAGE_RISE);
                    match active_tab {
                        None => {
                            ui.add_space(24.0);
                            ui.vertical_centered(|ui| {
                                ui.label(egui::RichText::new(i18n::t("app.no_tabs")).weak());
                            });
                        }
                        Some(Tab::About) => {
                            if about_view(ui, about_reveal) {
                                open_license = true;
                            }
                        }
                        Some(Tab::Modules) => modules_page(
                            ui,
                            modules,
                            &inactive_modules,
                            git_installed,
                            git_meta,
                            standing,
                            &card_marks,
                            report_pages,
                            available_updates,
                            remote,
                            *remote_loading,
                            remote_error,
                            *remote_old,
                            &mut retry_list,
                            installing,
                            installing_runtime,
                            filter,
                            search,
                            &mut open_module,
                            &mut check_panic,
                            &mut remove_module,
                            &mut add_module,
                            &mut update_module,
                            &mut reload,
                            modules_revealed_at,
                            shown_filter,
                            remote_arrivals,
                            removing,
                            favorites,
                            &mut toggle_favorite,
                            &mut Categories {
                                all: categories,
                                filter: category_filter,
                                official_only,
                            },
                        ),
                        Some(Tab::OpenPgp) => openpgp_page(ui, openpgp),
                        Some(Tab::Vault) => vault_page(
                            ui,
                            vault,
                            &modules.iter().map(|m| m.name.clone()).collect::<Vec<_>>(),
                            vault_revealed_at.unwrap_or(now_t),
                        ),
                        Some(Tab::Categories) => categories_page(
                            ui,
                            &mut CategoriesPage {
                                all: categories,
                                modules,
                                new_name: new_category,
                                create: &mut create_category,
                                toggle: &mut toggle_category,
                                delete: &mut delete_category,
                                reveal_at: categories_revealed_at.unwrap_or(now_t),
                                now: now_t,
                                animate: ui::animations_enabled(),
                            },
                        ),
                        Some(Tab::Module(name)) => module_view(
                            ui,
                            &name,
                            module_reveal,
                            view,
                            view_error,
                            inactive,
                            inputs,
                            output,
                            busy_action.as_ref(),
                            &mut action,
                            &mut show_panic,
                        ),
                        Some(Tab::Detail { id }) => detail_view(ui, id, detail_tabs, &mut action),
                        // Scrolls, as every page that can outgrow the window
                        // does: its last sections fall below the fold on a
                        // short window, or at a large UI scale.
                        Some(Tab::Settings) => {
                            egui::ScrollArea::vertical()
                                .id_source("settings_scroll")
                                .auto_shrink([false, false])
                                .show(ui, |ui| {
                                    settings_view(
                                        ui,
                                        ui_scale,
                                        &mut scale_changed,
                                        animations,
                                        &mut anim_changed,
                                        alerts,
                                        &mut alerts_changed,
                                        language,
                                        &mut lang_changed,
                                        settings_reveal,
                                    );
                                    ui.add_space(16.0);
                                    take_back = organizations_section(ui, organizations);
                                });
                        }
                        Some(Tab::Developer) => developer_view(
                            ui,
                            dev_tab,
                            inputs,
                            logs,
                            log_autoscroll,
                            dev_mode_on,
                            dev_limen_path,
                            dev_modules_path,
                            &mut dev_applied,
                            developer_revealed_at,
                            shown_dev_tab,
                        ),
                        Some(Tab::Update) => {
                            update_view(
                                ui,
                                update_info.as_ref(),
                                updating,
                                update_unsigned.as_ref(),
                                &mut do_update,
                                &mut open_changes,
                            )
                        }
                    }
                });
            // Pop-ups belong to the tab that raised them, so this is what they
            // dim and block — the title bar and the tab strip stay live.
            self.content_rect = Some(content.response.rect);
        }

        if do_update && let Some(info) = self.update.clone() {
            self.updating = true;
            self.update_unsigned = None;
            self.worker.send(Command::ApplyUpdate { info });
        }

        // Apply tab intents.
        if let Some(i) = switch_to {
            // Every tab change goes through one door, which puts the old tab's
            // state away and gives the new one its own back.
            self.activate(i);
            // A module tab that has never been shown still needs its first view.
            if let Some(Tab::Module(name)) = self.active_tab() {
                self.select_module(name);
            }
        }
        if let Some(i) = close_idx {
            self.close_tab(i);
        }
        if open_license {
            self.license_open = true;
        }
        if open_changes {
            self.changes_open = true;
        }
        if let Some(tab) = open_tab {
            match tab {
                Tab::Module(name) => self.select_module(name),
                other => self.open_tab(other),
            }
        }
        if scale_changed {
            self.save_ui_scale();
        }
        if anim_changed {
            ui::set_animations(self.animations);
            self.save_animations();
        }
        if alerts_changed {
            ui::toast::set_enabled(self.alerts);
            self.save_alerts();
        }
        if let Some(a) = account_action {
            self.account.act(a);
        }
        // Asked about first, when a module the move changes is working.
        if let Some(to) = workspace_pick {
            self.pick_workspace(to);
        }
        self.switch_frame(ctx);
        if lang_changed {
            self.save_language();
            // Re-play the current page's staggered entrance so it animates into
            // the new language (clearing the timers re-arms them on the next
            // frame; only the active page is non-None, so only it re-reveals).
            self.about_revealed_at = None;
            self.settings_revealed_at = None;
            self.developer_revealed_at = None;
            self.modules_revealed_at = None;
            self.vault_revealed_at = None;
            // Installed cards re-resolve their description in-place (localized_desc
            // reads the module's locales/ folder, cached per language) — no engine
            // reload. The org list, though, resolved its descriptions over the
            // network at fetch time, so re-fetch it (async; cards stream back in).
            self.remote_fetched = false;
            self.remote.clear();
            self.remote_arrivals.clear();
        }
        if dev_applied {
            // Re-run both update checks now so the change is reflected without a
            // restart: the app check is otherwise startup-only, and Refresh
            // re-runs the module check against the (possibly new) source.
            self.worker.send(Command::CheckUpdate);
            self.worker.send(Command::Refresh);
        }

        if let Some(name) = open_module {
            self.select_module(name);
        }
        // Ask before removing. The confirmed name is applied further down, so
        // both paths run exactly the same removal.
        if let Some(name) = remove_module {
            self.pending_remove = Some(name);
        }
        if show_panic {
            self.panic_shown = self.inactive.clone();
            self.panic_for = match self.active_tab() {
                Some(Tab::Module(name)) => Some(name),
                _ => None,
            };
            self.panic_open = true;
        }
        // From the manager, where the module is named rather than open.
        if let Some(name) = check_panic {
            self.panic_shown = inactive_modules.get(&name).cloned();
            self.panic_for = Some(name);
            self.panic_open = true;
        }
        // Why the module is out of service. A pop-up rather than the screen: a
        // panic payload is a wall of Rust and a start failure is a stack of
        // loader context, and the tab behind it should still say plainly, in
        // one line, that there is nothing here to use.
        if self.panic_open || self.panic_alive {
            let reason = self.panic_shown.clone();
            // Put aside for another module that provides the same
            // capability: the user may choose this one.
            let aside = match (&reason, &self.panic_for) {
                (Some(Inactive::FailedStart(_)), Some(module)) => {
                    put_aside_for(&self.contested, module)
                }
                _ => Vec::new(),
            };
            let (out, chosen) =
                panic_dialog(ctx, self.panic_open, reason.as_ref(), !aside.is_empty());
            if chosen && let Some(module) = self.panic_for.clone() {
                self.prefer_module(&module, &aside);
                self.panic_open = false;
            }
            if out.close || out.back {
                self.panic_open = false;
            }
            self.panic_alive = !out.closed;
        }
        // The changelog pop-up.
        if self.changes_open || self.changes_alive {
            let notes = self
                .update
                .as_ref()
                .map(|u| (u.latest.clone(), u.notes.clone()));
            let out = changes_dialog(ctx, self.changes_open, notes.as_ref());
            if out.close || out.back {
                self.changes_open = false;
            }
            self.changes_alive = !out.closed;
        }

        // The license pop-up. Drawn over everything, like the other dialogs.
        if self.license_open || self.license_alive {
            let out = license_dialog(ctx, self.license_open);
            if out.close || out.back {
                self.license_open = false;
            }
            self.license_alive = !out.closed;
        }

        if let Some((level, text)) = self.pending_notice.take() {
            ui::toast::notify(ctx, level, text);
        }
        // Notices last, and above everything: one is usually about whatever the
        // pop-up in front of it is doing.
        ui::toast::draw(ctx);

        // Removing a module to make way for another of its name is the same
        // removal: it was already asked about, in the refusal.
        let removal = self.confirmed_removal(ctx);
        let making_way = self.confirmed_taken(ctx);
        if self.confirmed_migration(ctx) {
            self.status = i18n::t("migration.retrying");
            self.worker.send(Command::RetryMigration);
        }
        if let Some(name) = removal.or(making_way) {
            self.status = format!("removing {name}…");
            if self.animations {
                // Play the exit animation first; the actual removal fires when it
                // finishes (see the removal processing below).
                self.removing.insert(name, now_t);
            } else {
                self.busy = true;
                self.vault.forget_module(&name);
                self.worker.send(Command::RemoveModule(name));
            }
        }
        // Drive in-flight removals: once a card's exit animation has run for its
        // duration, send the real removal (once); keep the entry so the card stays
        // invisible until the reload drops it, then clean it up.
        {
            let present: HashSet<&String> = self.modules.iter().map(|m| &m.name).collect();
            self.removing.retain(|name, _| present.contains(name));
            let mut fire: Vec<String> = Vec::new();
            for (name, start) in self.removing.iter_mut() {
                if *start >= 0.0 && now_t - *start >= 0.34 {
                    fire.push(name.clone());
                    *start = -1.0; // mark sent; card stays faded out
                }
            }
            for name in fire {
                self.busy = true;
                // Its secrets go with it (if the vault is open; if not, the
                // Vault page shows them as a removed module's, to delete).
                self.vault.forget_module(&name);
                self.worker.send(Command::RemoveModule(name));
            }
            if !self.removing.is_empty() {
                ctx.request_repaint();
            }
        }
        // A star was clicked: flip it and write settings. Done here, after the
        // page has finished drawing, because the draw holds a borrow of `self`
        // and this needs `&mut self` to persist.
        if let Some(name) = toggle_favorite {
            self.toggle_favorite(&name);
        }
        if let Some((module, category)) = toggle_category {
            self.toggle_category(&module, &category);
        }
        if let Some(name) = create_category {
            self.create_category(&name);
            self.new_category.clear();
        }
        if let Some(name) = delete_category {
            self.delete_category(&name);
        }
        // Modules the team did not sign were refused: said, not asked.
        self.unsigned_frame(ctx);
        // An agreement to take back: asked about, then done.
        if let Some(id) = take_back {
            self.ask_withdrawal(id);
        }
        self.withdrawal_frame(ctx);
        // A revoked version: off already, and asked about.
        self.revocation_frame(ctx);
        // An organization's module: asked about, and installed on a yes.
        if let Some((name, agreed)) = self.agreed_organization(ctx) {
            self.busy = true;
            self.installing = Some(name.clone());
            self.status = format!("installing {name}…");
            self.worker.send(Command::AddAgreed { name, agreed });
        }
        if let Some(name) = add_module {
            // A module is its name: installed by it, from the website.
            self.busy = true;
            self.installing = Some(name.clone());
            self.status = format!("installing {name}…");
            self.worker.send(Command::AddModule { name });
        }
        if let Some(name) = update_module {
            // Close its tab first — its loaded UI is about to be replaced.
            if let Some(i) = self
                .tabs
                .iter()
                .position(|t| *t == Tab::Module(name.clone()))
            {
                self.close_tab(i);
            }
            self.busy = true;
            self.installing = Some(name.clone());
            self.status = format!("updating {name}…");
            self.worker.send(Command::UpdateModule { name });
        }
        if retry_list {
            // Ask the website again. What is on the screen stays until it
            // answers: the list it gave last is better than an empty page.
            self.remote_loading = true;
            self.worker.send(Command::ListRemote);
        }
        if reload {
            // Re-scan the module directories from disk: pick up newly-added
            // modules and drop any whose folder is gone (not just re-list what's
            // already loaded).
            self.worker.send(Command::Reload);
            self.remote_fetched = false;
            // A reload restarts the modules, so a stored screen describes a
            // connection that no longer exists — and a stored pop-up would sit
            // over a module that has forgotten it was ever open.
            self.module_pages.clear();
        }
        // A button that needs an optional module which is not there is not
        // run: the module is offered, and the button runs when it is in.
        let action = match action {
            Some(a) => match self.optional_offer_for(&a) {
                Some(offer) => {
                    self.optional_offer = Some(offer);
                    None
                }
                None => Some(a),
            },
            // Nothing pressed: the function an install was made for, if one
            // has just finished.
            None => self.optional_resume.take(),
        };
        self.optional_frame(ctx);
        if let Some(a) = action {
            // Elevated methods prompt for consent (once) before running.
            if self.action_needs_consent(&a.action) {
                self.pending_action = Some(a);
            } else {
                self.dispatch(a);
            }
        }
        // A Browse button was pressed somewhere in the view just drawn.
        self.serve_browse_request(ctx);

        // Consent dialog for a pending elevated action.
        //
        // Kept alive for a moment after it is answered so it can animate away —
        // the pending action is cleared immediately, so the *last* one is what
        // the closing frames draw.
        {
            let open = self.pending_action.is_some();
            if open {
                self.consent_showing = self.pending_action.clone();
            }
            let mut decision: Option<bool> = None;
            if let Some(pending) = self.consent_showing.clone() {
                let module = self.module_of(&pending.action.capability).cloned();
                // Whose module is asking: said beside its name.
                let mark = module.as_ref().map(|m| {
                    self.standing.get(&m.name).map(|(s, _)| *s).unwrap_or(limen_registry::Standing::Local)
                });
                let gone = ui::consent_dialog(ctx, open, self.content_rect, |ui| {
                    let fallback = i18n::t("perm.this_module");
                    let name = module
                        .as_ref()
                        .map(|m| m.name.as_str())
                        .unwrap_or(&fallback);
                    ui.label(
                        egui::RichText::new(
                            i18n::t("perm.wants_to_run")
                                .replace("{name}", name)
                                .replace("{method}", &pending.action.method),
                        )
                        .size(15.0),
                    );
                    if let Some(mark) = mark {
                        ui.add_space(6.0);
                        mark_badge(ui, mark);
                    }
                    if let Some(m) = &module {
                        let perms = m.permissions.summary();
                        if !perms.is_empty() {
                            ui.add_space(8.0);
                            for p in perms {
                                let admin = p.contains("administrator");
                                let col = if admin {
                                    egui::Color32::from_rgb(0xe6, 0x9a, 0x5c)
                                } else {
                                    ui::color::TEXT_MUTED
                                };
                                ui.label(egui::RichText::new(format!("•  {p}")).color(col));
                            }
                        }
                    }
                    ui.add_space(14.0);
                    ui.horizontal(|ui| {
                        if ui::primary_button(ui, &i18n::t("perm.grant_run"), egui::Vec2::ZERO)
                            .clicked()
                        {
                            decision = Some(true);
                        }
                        if ui::outline_button(ui, &i18n::t("perm.deny"), egui::Vec2::ZERO).clicked()
                        {
                            decision = Some(false);
                        }
                        ui.label(
                            egui::RichText::new(i18n::t("perm.remembered"))
                                .small()
                                .color(ui::color::TEXT_MUTED),
                        );
                    });
                });
                if gone {
                    self.consent_showing = None;
                }
                // Only a live dialog can be answered; a closing one is an
                // animation and its buttons are on their way out.
                if open {
                    match decision {
                        Some(true) => {
                            if let Some(m) = &module {
                                self.grant_trust(&m.name);
                            }
                            self.pending_action = None;
                            self.dispatch(pending); // now allowed
                        }
                        Some(false) => {
                            self.pending_action = None;
                            self.status = i18n::t("perm.denied");
                        }
                        None => {}
                    }
                }
            }
        }

        // Prefetch the org's module list once at startup (not lazily on first
        // Modules open) — the fetch is async on the worker, so it runs in the
        // background during/after the splash and the manager is already populated
        // by the time the user opens it. Also re-fires after a reload or a
        // language change (both reset `remote_fetched`).
        if !self.remote_fetched {
            self.remote_fetched = true;
            self.remote_loading = true;
            self.remote.clear();
            self.remote_arrivals.clear();
            self.remote_error = None;
            self.remote_old = false;
            self.worker.send(Command::ListRemote);
        }

        // A module action's own confirmation, drawn with the host's dialog so it
        // matches the one the module manager uses to remove a module.
        //
        // Driven every frame rather than only while one is being asked — the
        // same reason the pop-up layer below is. The dialog fades in from how
        // shut it was last frame, and a dialog whose first frame already says
        // "open" has no shut frame to come from: it arrives at full strength,
        // having asked for none of the repaints that would have carried it in.
        {
            self.account.sign_out_dialog(ctx, self.content_rect);
            if self.vault.frame(ctx, self.content_rect) {
                self.forget_github_token();
            }
            let open = self.pending_confirm.is_some();
            if open {
                self.confirm_showing = self.pending_confirm.clone();
            }
            let inv = self.confirm_showing.clone();
            let c = inv
                .as_ref()
                .and_then(|i| i.confirm.clone())
                .unwrap_or_default();
            let subject = (!c.subject.is_empty()).then_some(c.subject.as_str());
            let (yes, no) = confirm_words(&c.confirm_label, &c.cancel_label);
            match ui::confirm_dialog(
                ctx,
                "module",
                open,
                &c.title,
                subject,
                &yes,
                &no,
                self.content_rect,
            ) {
                Some(true) => {
                    self.pending_confirm = None;
                    // Run it now that it has been answered; the question is
                    // dropped so it is not asked a second time.
                    if let Some(mut go) = inv {
                        go.confirm = None;
                        self.dispatch(go);
                    }
                }
                Some(false) => self.pending_confirm = None,
                None => {
                    if !open {
                        self.confirm_showing = None;
                    }
                }
            }
        }

        // Module pop-ups, over everything the panels drew. Driven every frame
        // rather than only while one is open, so a closing pop-up has something
        // to animate away with.
        {
            let busy_action = self.busy_action.clone();
            let depth = self.modal_stack.len();
            let top = self
                .modal_stack
                .last()
                .or(self.modal_closing.as_ref())
                .cloned();
            let out = ui::modal_layer(
                ctx,
                top.as_ref(),
                !self.modal_stack.is_empty(),
                depth,
                self.content_rect,
                &mut self.inputs,
                busy_action.as_ref(),
            );
            if out.closed {
                self.modal_closing = None;
            }
            if out.close_all {
                self.close_modals();
            } else if out.dismissed {
                self.dismiss_modal();
            } else if let Some(inv) = out.invoke {
                // A `dismiss` button is answered here — it has nothing to ask the
                // module, so a round trip would only add a flicker.
                if inv.dismiss {
                    self.dismiss_modal();
                } else {
                    self.dispatch(inv);
                }
            }
        }

        // Closing asks first. Deliberately the *whole* window rather than a
        // tab's content: quitting is not one tab's business, and everything
        // behind the question should be inert until it is answered.
        if ctx.input(|i| i.viewport().close_requested()) && !self.quit_confirmed {
            ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
            self.quit_asking = true;
        }
        if self.quit_asking {
            match ui::confirm_dialog(
                ctx,
                "quit",
                true,
                &i18n::t("confirm.quit_title"),
                None,
                &i18n::t("confirm.quit_yes"),
                &i18n::t("confirm.cancel"),
                // No bounds: this one covers the app, not a tab.
                None,
            ) {
                Some(true) => {
                    self.quit_asking = false;
                    self.quit_confirmed = true;
                    ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                }
                Some(false) => self.quit_asking = false,
                None => {}
            }
        } else {
            // Keep driving it so it animates away after an answer.
            let _ = ui::confirm_dialog(
                ctx,
                "quit",
                false,
                &i18n::t("confirm.quit_title"),
                None,
                &i18n::t("confirm.quit_yes"),
                &i18n::t("confirm.cancel"),
                None,
            );
        }

        ctx.request_repaint_after(Duration::from_millis(150));
    }
}

// --------------------------------------------------------------------------- //

impl LimenApp {
    /// What a tab is called: a detail view's own title, a module's localized
    /// name rather than its identifier, a page's name.
    fn tab_text(&self, ctx: &egui::Context, tab: &Tab) -> String {
        match tab {
            Tab::Detail { id } => self
                .detail_tabs
                .get(id)
                .map(|d| d.title.clone())
                .filter(|t| !t.is_empty())
                .unwrap_or_else(|| i18n::t("tab.details")),
            Tab::Module(name) => self
                .modules
                .iter()
                .find(|m| &m.name == name)
                .map(|m| localized_name(ctx, m))
                .unwrap_or_else(|| name.clone()),
            _ => tab.title(),
        }
    }
}

/// The button of a compact title bar: three lines, which open the left panel.
/// Painted rather than a glyph — the app ships one font.
fn menu_button(ui: &mut egui::Ui, open: bool) -> egui::Response {
    let (rect, resp) = ui.allocate_exact_size(egui::vec2(30.0, 24.0), egui::Sense::click());
    let a = ui::interact(ui, &resp);
    let on = ui::anim_bool(ui, resp.id.with("open"), open, 0.14);
    let painter = ui.painter();
    painter.rect_filled(rect, egui::Rounding::same(3.0), ui::with_alpha(ui::color::BG_WIDGET, a.hover.max(on * 0.6)));
    let ink = ui::lerp_color(ui::color::TEXT_MUTED, ui::color::ACCENT_BRIGHT, a.hover.max(on));
    let c = rect.center();
    for dy in [-5.0, 0.0, 5.0] {
        painter.hline((c.x - 7.0)..=(c.x + 7.0), c.y + dy, egui::Stroke::new(1.6_f32, ink));
    }
    resp.on_hover_cursor(egui::CursorIcon::PointingHand)
}

/// One row of the left panel, the panel's width: a page or a tab. `closable`
/// rows have a × at the end. (picked, closed).
fn drawer_row(ui: &mut egui::Ui, text: &str, selected: bool, closable: bool) -> (bool, bool) {
    let (rect, resp) = ui.allocate_exact_size(egui::vec2(ui.available_width(), 30.0), egui::Sense::click());
    let hovered = ui.rect_contains_pointer(rect);
    let hover = ui::anim_bool(ui, resp.id.with("hover"), hovered, 0.12);
    let sel = ui::anim_bool(ui, resp.id.with("sel"), selected, 0.14);
    let painter = ui.painter();
    painter.rect_filled(rect, egui::Rounding::ZERO, ui::with_alpha(ui::color::BG_WIDGET, hover.max(sel * 0.6)));
    painter.rect_filled(
        egui::Rect::from_min_size(rect.min, egui::vec2(2.0, rect.height())),
        egui::Rounding::ZERO,
        ui::with_alpha(ui::color::ACCENT, sel),
    );
    let close_w = if closable { 22.0 } else { 0.0 };
    let mut job = egui::text::LayoutJob::simple_singleline(
        text.to_owned(),
        egui::TextStyle::Body.resolve(ui.style()),
        ui::lerp_color(ui::color::TEXT, ui::color::ACCENT, sel),
    );
    job.wrap = egui::text::TextWrapping {
        max_width: (rect.width() - 24.0 - close_w).max(20.0),
        max_rows: 1,
        break_anywhere: true,
        overflow_character: Some('…'),
    };
    let galley = ui.fonts(|f| f.layout_job(job));
    painter.galley(egui::pos2(rect.min.x + 12.0, rect.center().y - galley.size().y * 0.5), galley, ui::color::TEXT);
    let mut closed = false;
    if closable {
        let cc = egui::pos2(rect.right() - 14.0, rect.center().y);
        let crect = egui::Rect::from_center_size(cc, egui::vec2(18.0, 18.0));
        let cresp = ui.interact(crect, resp.id.with("close"), egui::Sense::click());
        if cresp.hovered() {
            ui.painter().rect_filled(crect, egui::Rounding::same(3.0), ui::color::BG_HOVER);
        }
        ui.painter().text(
            cc,
            egui::Align2::CENTER_CENTER,
            "×",
            egui::FontId::proportional(15.0),
            if cresp.hovered() { ui::color::TEXT } else { ui::color::TEXT_MUTED },
        );
        closed = cresp.clicked();
    }
    (resp.clicked() && !closed, closed)
}

/// Lay out `add` at its full height, but take only the visible part of it —
/// `fold` is (visible, full); None: all of it — the rest clipped. How the tab
/// strip folds. A panel sizes itself to its contents, so its own height cannot
/// fold them: an area that neither scrolls nor shows a bar, as tall as the
/// fold, does. Inside it the contents get their full height, as they would
/// have, rather than the unbounded one a scroll area offers.
fn folded<R>(ui: &mut egui::Ui, fold: Option<(f32, f32)>, add: impl FnOnce(&mut egui::Ui) -> R) -> R {
    match fold {
        None => add(ui),
        Some((visible, full)) => {
            egui::ScrollArea::vertical()
                .id_source("tabstrip_fold")
                .max_height(visible)
                // Or it keeps 64px however far it has folded.
                .min_scrolled_height(visible)
                .auto_shrink([false, true])
                .enable_scrolling(false)
                .scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::AlwaysHidden)
                .show(ui, |ui| {
                    ui.set_height(full);
                    add(ui)
                })
                .inner
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// One frame of a window with a strip shaped like the tab strip — a row
    /// that fills its height, holding 26px tabs — folded to `unfolded`, and the
    /// workspace below it. Where the strip ends and the workspace starts.
    fn strip_at(unfolded: f32, full: f32) -> (f32, f32) {
        let ctx = egui::Context::default();
        let mut out = (0.0, 0.0);
        for _ in 0..3 {
            let _ = ctx.run(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(800.0, 600.0))),
                    ..Default::default()
                },
                |ctx| {
                    let mut strip = egui::TopBottomPanel::top("strip");
                    let mut fold = None;
                    if unfolded < 1.0 {
                        strip = strip.exact_height(full * unfolded);
                        let row = full - 2.0 * STRIP_PAD_Y;
                        fold = Some((row * unfolded, row));
                    }
                    let shown = strip
                        .frame(egui::Frame::none().inner_margin(egui::Margin::symmetric(8.0, STRIP_PAD_Y * unfolded)))
                        .show(ctx, |ui| folded(ui, fold, |ui| {
                            ui.horizontal(|ui| {
                                egui::ScrollArea::horizontal()
                                    .id_source("tabs")
                                    .auto_shrink([false, false])
                                    .show(ui, |ui| {
                                        ui.horizontal(|ui| {
                                            for _ in 0..3 {
                                                ui.allocate_exact_size(egui::vec2(120.0, 26.0), egui::Sense::click());
                                            }
                                        });
                                    });
                            });
                        }));
                    let work = egui::CentralPanel::default().show(ctx, |_| {});
                    out = (shown.response.rect.height(), work.response.rect.top());
                },
            );
        }
        out
    }

    #[test]
    fn the_bar_goes_compact_when_it_does_not_fit_and_back_with_room_to_spare() {
        assert!(!bar_goes_compact(false, 500.0, 0.0), "not measured yet: tried in full");
        assert!(!bar_goes_compact(false, 900.0, 880.0), "it fits");
        assert!(bar_goes_compact(false, 870.0, 880.0), "it does not");
        assert!(bar_goes_compact(true, 890.0, 880.0), "compact, and only just fitting: stays");
        assert!(!bar_goes_compact(true, 910.0, 880.0), "room to spare: back in full");
    }

    #[test]
    fn the_menu_of_pages_says_where_you_are() {
        let pages = nav_pages();
        assert_eq!(pages.len(), 5);
        for (label, tab) in &pages {
            assert_eq!(&nav_shown(&pages, Some(tab)), label);
        }
        // The pages reached by their own buttons are named too.
        assert_eq!(nav_shown(&pages, Some(&Tab::Settings)), i18n::t("nav.settings"));
        assert_eq!(nav_shown(&pages, Some(&Tab::Developer)), i18n::t("nav.developer"));
        assert_eq!(nav_shown(&pages, Some(&Tab::Update)), i18n::t("nav.update_available"));
        // A module's tab is none of Limen's pages, and the menu does not
        // pretend it is one.
        let menu = i18n::t("nav.menu");
        assert_eq!(nav_shown(&pages, Some(&Tab::Module("loki".into()))), menu);
        assert_eq!(nav_shown(&pages, None), menu);
        assert!(pages.iter().all(|(label, _)| *label != menu));
    }

    /// The measure the title bar takes of itself — what is left of the gap,
    /// and what the right-to-left group used — is what its row needs, however
    /// wide the window is.
    #[test]
    fn what_the_bar_needs_is_measured_the_same_at_any_width() {
        let needs_at = |width: f32| {
            let ctx = egui::Context::default();
            let mut needs = 0.0;
            for _ in 0..2 {
                let _ = ctx.run(
                    egui::RawInput {
                        screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(width, 300.0))),
                        ..Default::default()
                    },
                    |ctx| {
                        egui::TopBottomPanel::top("bar").frame(egui::Frame::none()).show(ctx, |ui| {
                            ui.horizontal(|ui| {
                                ui.spacing_mut().item_spacing.x = 0.0;
                                let row_left = ui.cursor().min.x;
                                ui.allocate_exact_size(egui::vec2(300.0, 24.0), egui::Sense::hover());
                                let left_w = ui.cursor().min.x - row_left;
                                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                    ui.allocate_exact_size(egui::vec2(34.0, 24.0), egui::Sense::hover());
                                    ui.allocate_exact_size(egui::vec2(166.0, 24.0), egui::Sense::hover());
                                    needs = left_w + ui.min_rect().width() + 16.0;
                                });
                            });
                        });
                    },
                );
            }
            needs
        };
        for width in [1200.0, 800.0, 520.0, 400.0] {
            let needs = needs_at(width);
            assert!((needs - 516.0).abs() < 1.0, "at {width}: {needs}");
        }
        assert!(bar_goes_compact(false, 400.0, needs_at(400.0)));
        assert!(!bar_goes_compact(false, 800.0, needs_at(800.0)));
    }

    #[test]
    fn the_strip_folds_and_the_workspace_follows_it() {
        let (open, top) = strip_at(1.0, STRIP_H);
        assert!((open - STRIP_H).abs() < 0.5, "open, the strip is its own height: {open}");
        assert!((top - open).abs() < 0.5, "and the workspace starts under it: {top}");
        let (half, top) = strip_at(0.5, open);
        assert!((half - open / 2.0).abs() < 0.5, "half folded, half as tall: {half}");
        assert!((top - half).abs() < 0.5, "the workspace has grown into the rest: {top}");
        let (gone, top) = strip_at(0.0, open);
        assert!(gone < 0.5 && top < 0.5, "folded away, the workspace takes it all: {gone}, {top}");
    }
}
