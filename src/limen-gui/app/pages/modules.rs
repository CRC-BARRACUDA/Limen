//! The Modules page: what is installed, and what could be.

use crate::app::*;

/// What the Modules page needs to narrow itself to a category.
///
/// Read-only apart from the filter, because categories are *made* on the
/// Categories page — this one only offers them as another way of narrowing the
/// same list, beside the All / Installed / Available chips.
pub(crate) struct Categories<'a> {
    /// Every category and its members.
    pub all: &'a BTreeMap<String, BTreeSet<String>>,
    /// The category the list is narrowed to, if any.
    pub filter: &'a mut Option<String>,
    /// Only what the Barracuda team publishes is shown: one more way of
    /// narrowing the list, beside those chips.
    pub official_only: &'a mut bool,
}

/// Whether an installed module is the team's as it was signed: what
/// "official only" keeps. An organization's, the user's own copy, and
/// one whose files were changed are not.
pub fn is_official(standing: Option<&(limen_registry::Standing, String)>) -> bool {
    matches!(standing, Some((limen_registry::Standing::Official, _)))
}

/// Whether a module on offer is the team's: it has no other publisher.
pub fn offered_by_the_team(module: &RemoteModule) -> bool {
    module.owner.is_none()
}

/// The Modules page — a Zed-Extensions-style list: installed modules plus the
/// ones available on the website (installable in a click).
#[allow(clippy::too_many_arguments)]
pub(crate) fn modules_page(
    ui: &mut egui::Ui,
    modules: &[ModuleSpec],
    inactive: &HashMap<String, Inactive>,
    git_installed: &HashSet<String>,
    git_meta: &HashMap<String, (String, String, String)>,
    standing: &HashMap<String, (limen_registry::Standing, String)>,
    marks: &HashMap<String, (String, String)>,
    // An organization's public module → its page on the website, where
    // it is reported.
    report: &HashMap<String, String>,
    available_updates: &HashMap<String, String>,
    remote: &[RemoteModule],
    remote_loading: bool,
    remote_error: &Option<crate::worker::NoAnswer>,
    // The list is the one the website gave last: shown, not installed from.
    remote_old: bool,
    // "Try again" was clicked: ask the website for the list once more.
    retry_list: &mut bool,
    installing: &Option<String>,
    installing_runtime: &Option<String>,
    filter: &mut ModuleFilter,
    search: &mut String,
    open: &mut Option<String>,
    check_panic: &mut Option<String>,
    remove: &mut Option<String>,
    add: &mut Option<String>,
    update: &mut Option<String>,
    reload: &mut bool,
    modules_revealed_at: &mut Option<f64>,
    shown_filter: &mut ModuleFilter,
    remote_arrivals: &HashMap<String, f64>,
    removing: &HashMap<String, f64>,
    favorites: &HashSet<String>,
    // The module whose star was clicked this frame, for the app to toggle and
    // persist. Reported rather than mutated here for the same reason as every
    // other action on this page: the page draws, the app decides.
    toggle_favorite: &mut Option<String>,
    cats: &mut Categories,
) {
    ui.add_space(4.0);
    ui.horizontal(|ui| {
        ui.heading(i18n::t("modules.title"));
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if ui::outline_button(ui, &i18n::t("modules.reload"), egui::Vec2::ZERO).clicked() {
                *reload = true;
            }
        });
    });
    ui.add_space(10.0);

    // One universal search across installed (local) and org (remote) modules.
    ui::text_field(
        ui,
        search,
        &i18n::t("modules.search_hint"),
        f32::INFINITY,
        false,
    );
    ui.add_space(8.0);

    // Installed / Available filter.
    ui.horizontal(|ui| {
        for (value, key) in [
            (ModuleFilter::All, "modules.filter.all"),
            (ModuleFilter::Favorites, "modules.filter.favorites"),
            (ModuleFilter::Installed, "modules.filter.installed"),
            (ModuleFilter::Available, "modules.filter.available"),
        ] {
            if ui::chip(ui, &i18n::t(key), *filter == value).clicked() {
                *filter = value;
            }
        }
        // Whose: only the Barracuda team's, or everybody's.
        ui.add_space(6.0);
        if ui::chip(ui, &i18n::t("modules.filter.official"), *cats.official_only)
            .on_hover_text(i18n::t("modules.filter.official_hint"))
            .clicked()
        {
            *cats.official_only = !*cats.official_only;
        }
        // The categories dropdown sits with the filters because that is what it
        // is: another way of narrowing the same list. Only shown once there is a
        // category to pick — an empty dropdown teaches nobody anything.
        //
        // `ui::dropdown` rather than `egui::ComboBox`: the house widget is the
        // same 28px tall as the chips beside it and is allocated the same way, so
        // the row lines up. A ComboBox places its own frame from the cursor and
        // sat five pixels low — and it animates like the rest of the app, which a
        // ComboBox does not.
        if !cats.all.is_empty() {
            ui.add_space(8.0);
            let any = i18n::t("modules.category.any");
            // The labels the user picks from, and the category each one means.
            // `None` is "all categories", which is why these are parallel rather
            // than one map: the first entry names no category at all.
            let mut labels = vec![any.clone()];
            let mut names: Vec<Option<String>> = vec![None];
            for (name, members) in cats.all {
                // Installed members only — the same rule the list below uses, so
                // the count cannot promise rows that never appear.
                let shown = members
                    .iter()
                    .filter(|n| modules.iter().any(|m| &m.name == *n))
                    .count();
                labels.push(format!("{name}  ({shown})"));
                names.push(Some(name.clone()));
            }
            let mut value = cats
                .filter
                .as_deref()
                .and_then(|c| names.iter().position(|n| n.as_deref() == Some(c)))
                .map_or_else(|| any.clone(), |i| labels[i].clone());
            ui::dropdown(ui, "modcats", &mut value, &labels);
            // A filter naming a category that has since been deleted finds no
            // label, falls back to "all categories", and is cleared here.
            *cats.filter = labels
                .iter()
                .position(|l| *l == value)
                .and_then(|i| names[i].clone());
        }
        if remote_loading {
            ui.add_space(8.0);
            ui.spinner();
        }
    });

    // The chips above may have just flipped the filter — reset the reveal timer
    // *this* frame so the new list animates in from opacity 0 rather than flashing
    // at full opacity for one frame before restarting.
    let now = ui.input(|i| i.time);
    if *filter != *shown_filter {
        *modules_revealed_at = Some(now);
        *shown_filter = *filter;
    }
    let reveal_at = modules_revealed_at.unwrap_or(now);

    ui.add_space(6.0);
    ui.separator();

    let terms = parse_query(search);
    let installed_names: HashSet<&str> = modules.iter().map(|m| m.name.as_str()).collect();
    // A tag or dependency clicked on any card; applied to the search box once the
    // list is done being drawn, since `search` is what the loop above filters on.
    let mut tag_click: Option<String> = None;
    // Which installed module provides each capability, so a dependency can be
    // shown as the module behind it rather than the raw capability string.
    let providers: HashMap<&str, &ModuleSpec> = modules
        .iter()
        .flat_map(|m| m.capabilities.iter().map(move |c| (c.as_str(), m)))
        .collect();

    // `auto_shrink` off is what makes the wheel work here, not just a layout
    // tweak: a shrunk scroll area is only as wide as its widest card, and the
    // wheel is ignored anywhere outside it — so scrolling did nothing over the
    // empty space beside the list. Filling the panel makes the whole page take
    // the wheel.
    egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
        ui.add_space(4.0);
        let mut shown = 0;
        let animate = ui::animations_enabled();

        // The website gave nothing: said first, where it is seen, with the
        // way to ask again. What is installed is below, as ever.
        if let Some(why) = remote_error {
            if no_answer_notice(ui, why, remote_old && !remote.is_empty(), remote_loading) {
                *retry_list = true;
            }
            ui.add_space(8.0);
        }

        for m in favorites_first(modules, favorites) {
            if *filter == ModuleFilter::Available || !module_matches(m, &terms) {
                continue;
            }
            if *filter == ModuleFilter::Favorites && !favorites.contains(&m.name) {
                continue;
            }
            if *cats.official_only && !is_official(standing.get(&m.name)) {
                continue;
            }
            if let Some(cat) = cats.filter.as_deref()
                && !cats.all.get(cat).is_some_and(|ms| ms.contains(&m.name))
            {
                continue;
            }
            let rt = match removing.get(m.name.as_str()) {
                Some(&s) if s < 0.0 => 1.0, // removal sent — stay faded out
                Some(&s) => (((now - s) / 0.34).clamp(0.0, 1.0)) as f32,
                None => 0.0,
            };
            let id = egui::Id::new(("modcard", m.name.as_str()));
            reveal_card(ui, id, shown, reveal_at, now, animate, rt, |ui| {
                module_card(
                    ui,
                    m,
                    inactive.get(&m.name),
                    git_installed.contains(&m.name),
                    git_meta.get(&m.name),
                    standing.get(&m.name),
                    marks.get(&m.name),
                    report.get(&m.name).map(String::as_str),
                    // Asked again against the version installed now. The list
                    // is filled by background checks that may land out of
                    // order: one begun before an update can answer after it,
                    // and name the version just installed as the newer one.
                    available_updates
                        .get(&m.name)
                        .map(String::as_str)
                        .filter(|latest| limen_core::is_newer(latest, &m.version)),
                    installing,
                    installing_runtime,
                    open,
                    check_panic,
                    remove,
                    update,
                    &mut tag_click,
                    &providers,
                    favorites.contains(&m.name),
                    toggle_favorite,
                );
            });
            shown += 1;
        }

        // Available on the website (not already installed). They arrive
        // after the page may have shown, so a card has two entrances and takes
        // whichever is newer: it either lands *after* the page revealed, and
        // pops in alone the moment it arrives, or it was already listed and
        // joins the page's cascade at its position. Keying only off arrival —
        // as this did — meant a card fetched minutes ago had a long-past start
        // time and snapped in without animating whenever the tab was reopened.
        for r in remote {
            // Nothing in the org list can be starred: a favourite is a module you
            // reach for, and one that is not installed is not reachable yet.
            if *filter == ModuleFilter::Installed
                || *filter == ModuleFilter::Favorites
                || cats.filter.is_some()
                || installed_names.contains(r.name.as_str())
                || !remote_matches(r, &terms)
                || (*cats.official_only && !offered_by_the_team(r))
            {
                continue;
            }
            let id = egui::Id::new(("availcard", r.name.as_str()));
            let (start, k) = match remote_arrivals.get(&r.name) {
                Some(&a) if a > reveal_at => (a, 0),
                _ => (reveal_at, shown),
            };
            reveal_card(ui, id, k, start, now, animate, 0.0, |ui| {
                available_card(ui, r, remote_old, installing, add, &mut tag_click);
            });
            shown += 1;
        }

        if shown == 0 && !remote_loading {
            ui.add_space(20.0);
            ui.vertical_centered(|ui| {
                // An empty Favourites tab is not "nothing matched" — it is a
                // feature nobody has used yet, and saying which explains where
                // the stars are for.
                let key = if *filter == ModuleFilter::Favorites && favorites.is_empty() {
                    "modules.none_favorite"
                } else {
                    "modules.none_match"
                };
                ui.label(egui::RichText::new(i18n::t(key)).color(ui::color::TEXT_MUTED));
            });
        }
    });

    // Clicking a tag filters by it: drop it into the search box, which every
    // card already matches against.
    if let Some(t) = tag_click {
        *search = t;
    }
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn module_card(
    ui: &mut egui::Ui,
    m: &ModuleSpec,
    // The module cannot be used, and why. Said on the card: finding out by
    // opening it means every module looks the same until you try one.
    inactive: Option<&Inactive>,
    from_git: bool,
    git_meta: Option<&(String, String, String)>,
    // What Limen says of it, and where it was installed from. None: it is
    // not in the lockfile — put in the modules directory by hand.
    standing: Option<&(limen_registry::Standing, String)>,
    // What is said of it beside its name, and why: the version that runs
    // here was revoked — it runs if the user said to keep it, and then
    // this is the only sign of it on the card — or it is not updated,
    // because the user's access to it ended.
    mark: Option<&(String, String)>,
    // Its page on the website, when it is an organization's public
    // module: where it is reported. Limen itself sends nothing.
    report: Option<&str>,
    latest: Option<&str>,
    installing: &Option<String>,
    installing_runtime: &Option<String>,
    open: &mut Option<String>,
    check_panic: &mut Option<String>,
    remove: &mut Option<String>,
    update: &mut Option<String>,
    tag_click: &mut Option<String>,
    providers: &HashMap<&str, &ModuleSpec>,
    is_favorite: bool,
    toggle_favorite: &mut Option<String>,
) {
    // This card is mid-update; another install/update is running somewhere.
    let this_busy = installing.as_deref() == Some(m.name.as_str());
    let any_busy = installing.is_some();
    // The scripted runtime this module needs is still downloading — every module
    // sharing that runtime (e.g. all Python modules) is not launchable yet, so
    // its Open button is disabled until the interpreter is bundled.
    let runtime_busy = Runtime::for_language(m.language)
        .is_some_and(|rt| installing_runtime.as_deref() == Some(rt.display()));
    egui::Frame::none()
        .fill(ui::color::BG_ELEVATED)
        .stroke(egui::Stroke::new(1.0_f32, ui::color::BORDER))
        .rounding(egui::Rounding::same(8.0))
        .inner_margin(egui::Margin::same(14.0))
        .show(ui, |ui| {
            // Stretch the box to the full available width.
            ui.set_min_width(ui.available_width());
            ui.horizontal_top(|ui| {
                // Resolve each label once so the width measurement and the
                // buttons use exactly the same (localized) text.
                let open_lbl = i18n::t("modules.open");
                let panic_lbl = i18n::t(inactive.map_or("module.show_panic", Inactive::show_key));
                // Its version here was revoked, and the user kept it or
                // left it off: the answer can be changed.
                let answer_lbl = crate::app::revocation::answerable(ui.ctx(), &m.name)
                    .then(|| i18n::t("revocation.change"));
                // Not what was installed, and so not loaded: fetched again.
                let repair_lbl = crate::app::revocation::repairable(ui.ctx(), &m.name)
                    .then(|| i18n::t("module.repair"));
                let remove_lbl = i18n::t("modules.remove");
                let github_lbl = i18n::t("modules.github");
                let report_lbl = i18n::t("modules.report");
                let update_lbl = (from_git && latest.is_some()).then(|| match latest {
                    Some(v) => format!("{} {v}", i18n::t("modules.update")),
                    None => i18n::t("modules.update"),
                });
                let mut labels: Vec<&str> = vec![if inactive.is_some() {
                    panic_lbl.as_str()
                } else {
                    open_lbl.as_str()
                }];
                if let Some(u) = &update_lbl {
                    labels.push(u);
                }
                if let Some(answer) = &answer_lbl {
                    labels.push(answer);
                }
                if let Some(repair) = &repair_lbl {
                    labels.push(repair);
                }
                labels.push(&remove_lbl);
                if from_git && m.repo.is_some() {
                    labels.push(&github_lbl);
                }
                // Every action button is as wide as the widest label on this
                // card, and the column is as wide as its buttons. The text
                // beside it gets what is left: measured the other way round, a
                // long label ("Update 0.2.0") grew the buttons over the text.
                let bw = button_size(ui, &labels);
                let right_w = bw.x.max(112.0);
                let spacing = ui.spacing().item_spacing.x;
                let left_w = (ui.available_width() - right_w - spacing).max(200.0);

                // Left column: name, badges, description, authors.
                ui.allocate_ui_with_layout(
                    egui::vec2(left_w, 0.0),
                    egui::Layout::top_down(egui::Align::Min),
                    |ui| {
                        // Force the region to fill left_w so the right column is
                        // pushed to the box's end (allocate_ui otherwise collapses
                        // to content width).
                        ui.set_min_width(left_w);
                        ui.horizontal_wrapped(|ui| {
                            ui.label(
                                egui::RichText::new(localized_name(ui.ctx(), m))
                                    .size(16.0)
                                    .strong(),
                            );
                            ui.label(
                                egui::RichText::new(format!("v{}", m.version))
                                    .monospace()
                                    .color(ui::color::TEXT_MUTED),
                            );
                            mark_badge(ui, standing.map(|(s, _)| *s).unwrap_or(limen_registry::Standing::Local));
                            for cap in &m.capabilities {
                                badge(ui, cap);
                            }
                            match (inactive, mark) {
                                (Some(reason), _) => warn_badge(ui, &i18n::t(reason.badge_key())),
                                // It runs, and is still what it is.
                                (None, Some((said, why))) => {
                                    ui.scope(|ui| warn_badge(ui, said))
                                        .response
                                        .on_hover_text(why);
                                }
                                (None, None) => {}
                            }
                            // The star sits with the name rather than among the
                            // action buttons: it says something about the module,
                            // not something to do with it, and it must not end up
                            // next to Remove.
                            if star(ui, is_favorite).clicked() {
                                *toggle_favorite = Some(m.name.clone());
                            }
                        });
                        if let Some(desc) = localized_desc(ui, m) {
                            ui.add_space(6.0);
                            ui.label(desc);
                        }
                        if !m.tags.is_empty() {
                            ui.add_space(6.0);
                            ui.horizontal_wrapped(|ui| {
                                for t in &m.tags {
                                    if tag_chip(ui, t).clicked() {
                                        *tag_click = Some(format!("tag:{t}"));
                                    }
                                }
                            });
                        }
                        // Host-privilege heads-up: some methods may need admin on
                        // this machine. Informational only — no listing, no prompt.
                        if m.permissions.may_require_admin {
                            ui.add_space(6.0);
                            ui.label(
                                egui::RichText::new(i18n::t("modules.may_require_admin"))
                                    .small()
                                    .color(egui::Color32::from_rgb(0xe6, 0x9a, 0x5c)),
                            );
                        }
                        if !m.authors.is_empty() {
                            ui.add_space(6.0);
                            ui.label(
                                egui::RichText::new(format!(
                                    "{} {}",
                                    i18n::t("modules.by"),
                                    m.authors.join(", ")
                                ))
                                .small()
                                .color(ui::color::TEXT_MUTED),
                            );
                        }
                        // Git revision this module was installed from — branch on
                        // top, commit below.
                        if let Some((branch, commit, signed_by)) = git_meta {
                            let mut lines: Vec<String> = Vec::new();
                            if !branch.is_empty() {
                                lines.push(format!("{} - {branch}", i18n::t("about.branch")));
                            }
                            if !commit.is_empty() {
                                lines.push(format!("{} - {commit}", i18n::t("about.commit")));
                            }
                            // Whose signature it was installed under, or that
                            // it had none of the team's.
                            use limen_registry::Standing;
                            match standing {
                                // The explanation, in place of the bare
                                // "signed by": what the mark claims.
                                Some((Standing::Official, _)) => lines.push(i18n::t("about.official")),
                                Some((Standing::Modified, _)) => lines.push(i18n::t("about.modified")),
                                // An older Limen's install: where from, and
                                // what becomes of it.
                                Some((Standing::Unchecked, from)) => {
                                    lines.push(format!("{} - {from}", i18n::t("about.not_checked")))
                                }
                                Some((Standing::FromGitHub, from)) => {
                                    lines.push(format!("{} - {from}", i18n::t("about.from_github")))
                                }
                                _ => {
                                    lines.push(if signed_by.is_empty() {
                                        i18n::t("about.unsigned")
                                    } else {
                                        format!("{} - {signed_by}", i18n::t("about.signed_by"))
                                    });
                                    // Not the team's: say whose, by where it
                                    // came from.
                                    if let Some((Standing::ThirdParty, from)) = standing {
                                        lines.push(format!("{} - {from}", i18n::t("about.third_party")));
                                    }
                                }
                            }
                            // Why it is marked, in words: not only
                            // under the pointer.
                            if let (None, Some((_, why))) = (inactive, mark) {
                                lines.push(why.clone());
                            }
                            if !lines.is_empty() {
                                ui.add_space(4.0);
                                for line in lines {
                                    ui.label(
                                        egui::RichText::new(line)
                                            .monospace()
                                            .small()
                                            .color(ui::color::TEXT_MUTED),
                                    );
                                }
                            }
                        }
                        // Hard dependencies (capabilities it needs) and optional
                        // integrations (extra features when a provider is loaded).
                        if !m.requires.is_empty() {
                            ui.add_space(6.0);
                            dep_row(
                                ui,
                                &i18n::t("modules.requires"),
                                ui::color::TEXT_MUTED,
                                m.requires.keys(),
                                providers,
                                tag_click,
                            );
                        }
                        if !m.optional.is_empty() {
                            ui.add_space(4.0);
                            dep_row(
                                ui,
                                &i18n::t("modules.optional"),
                                ui::color::ACCENT,
                                m.optional.keys(),
                                providers,
                                tag_click,
                            );
                        }
                    },
                );

                // Right column: Open / Remove / GitHub, stacked at the box end.
                ui.allocate_ui_with_layout(
                    egui::vec2(right_w, 0.0),
                    egui::Layout::top_down(egui::Align::Max),
                    |ui| {
                        if this_busy {
                            // Mid-update: spinner in place of the action buttons.
                            ui.allocate_ui_with_layout(
                                bw,
                                egui::Layout::left_to_right(egui::Align::Center),
                                |ui| {
                                    ui.spinner();
                                    ui.label(
                                        egui::RichText::new(i18n::t("modules.updating"))
                                            .small()
                                            .color(ui::color::TEXT_MUTED),
                                    );
                                },
                            );
                            return;
                        }
                        if inactive.is_some() {
                            // There is no screen behind Open — the module is not
                            // running. The one thing left to do is read why.
                            if ui::outline_button(ui, &panic_lbl, bw).clicked() {
                                *check_panic = Some(m.name.clone());
                            }
                        } else {
                            // Open is disabled while this module's runtime downloads.
                            let open_clicked = ui
                                .add_enabled_ui(!runtime_busy, |ui| {
                                    ui::outline_button(ui, &open_lbl, bw)
                                })
                                .inner
                                .clicked();
                            if open_clicked {
                                *open = Some(m.name.clone());
                            }
                        }
                        if let Some(answer_lbl) = &answer_lbl
                            && ui::outline_button(ui, answer_lbl, bw).clicked()
                        {
                            crate::app::revocation::ask_again(ui.ctx(), &m.name);
                        }
                        if runtime_busy {
                            ui.horizontal(|ui| {
                                ui.spinner();
                                ui.label(
                                    egui::RichText::new(i18n::t("modules.preparing_runtime"))
                                        .small()
                                        .color(ui::color::TEXT_MUTED),
                                );
                            });
                        }
                        if let Some(update_lbl) = &update_lbl {
                            // Update only shows when a newer release exists.
                            let clicked = ui
                                .add_enabled_ui(!any_busy, |ui| {
                                    ui::primary_button(ui, update_lbl, bw)
                                })
                                .inner
                                .clicked();
                            if clicked {
                                *update = Some(m.name.clone());
                            }
                        }
                        if let Some(repair_lbl) = &repair_lbl {
                            // The same version again, in place of the
                            // files that are there.
                            let clicked = ui
                                .add_enabled_ui(!any_busy, |ui| {
                                    ui::primary_button(ui, repair_lbl, bw)
                                })
                                .inner
                                .clicked();
                            if clicked {
                                *update = Some(m.name.clone());
                            }
                        }
                        // Red: this one deletes the module and everything under it.
                        if ui::danger_button(ui, &remove_lbl, bw).clicked() {
                            *remove = Some(m.name.clone());
                        }
                        // GitHub only for git-installed modules.
                        if from_git
                            && let Some(repo) = &m.repo
                            && ui::outline_button(ui, &github_lbl, bw).clicked()
                        {
                            ui.output_mut(|o| {
                                o.open_url = Some(egui::OpenUrl::new_tab(repo_url(repo)));
                            });
                        }
                        if let Some(page) = report {
                            report_button(ui, &report_lbl, bw, page);
                        }
                    },
                );
            });
        });
}

/// The size every action button on a card takes: the widest of its labels, as
/// the buttons draw them (upper case), plus the padding of the larger, primary,
/// button — so outline and primary buttons land at one width.
fn button_size(ui: &egui::Ui, labels: &[&str]) -> egui::Vec2 {
    let font = egui::TextStyle::Button.resolve(ui.style());
    let widest = labels
        .iter()
        .map(|l| {
            ui.fonts(|f| {
                f.layout_no_wrap(l.to_uppercase(), font.clone(), egui::Color32::WHITE)
                    .size()
                    .x
            })
        })
        .fold(0.0_f32, f32::max);
    egui::vec2(widest + 40.0, ui.spacing().interact_size.y)
}

/// "Report": the module's page on the website is opened in the browser,
/// and the report is made there. Limen sends nothing.
fn report_button(ui: &mut egui::Ui, label: &str, size: egui::Vec2, page: &str) {
    let hint = i18n::t("modules.report_hint").replace("{url}", page);
    if ui::outline_button(ui, label, size)
        .on_hover_text(hint)
        .clicked()
    {
        ui.output_mut(|o| o.open_url = Some(egui::OpenUrl::new_tab(page)));
    }
}

/// The page where a module on offer is reported: an organization's, and
/// one that anybody is shown. Not the team's, and not a private version.
pub fn report_page(module: &RemoteModule) -> Option<String> {
    let owner = module.owner.as_ref().filter(|_| !module.private)?;
    let name = module.name.rsplit('/').next()?;
    limen_registry::module_page(&owner.slug, name)
}

/// Whose a module in the list is, when it is an organization's: its name.
fn owner_badge(ui: &mut egui::Ui, owner: &limen_registry::RemoteOwner) {
    let text = i18n::t("modules.by_organization").replace("{name}", &owner.name);
    let hint = if owner.gone {
        i18n::t("modules.organization_gone")
    } else {
        i18n::t("modules.organization_hint")
            .replace("{name}", &owner.name)
            .replace("{slug}", &owner.slug)
    };
    ui.label(
        egui::RichText::new(text)
            .size(11.0)
            .color(ui::color::ACCENT),
    )
    .on_hover_text(hint);
}

/// The mark of a private version, with the workspace it is shown through.
fn private_badge(ui: &mut egui::Ui, through: Option<&str>) {
    let text = i18n::t("modules.mark_private");
    let hint = match through {
        Some(workspace) => i18n::t("modules.private_hint").replace("{workspace}", workspace),
        None => i18n::t("modules.private_hint_plain"),
    };
    ui.label(
        egui::RichText::new(text)
            .size(11.0)
            .color(ui::color::WARNING),
    )
    .on_hover_text(hint);
}

/// An "available in the org, not installed" card, with an Install action.
pub(crate) fn available_card(
    ui: &mut egui::Ui,
    r: &RemoteModule,
    old: bool,
    installing: &Option<String>,
    add: &mut Option<String>,
    tag_click: &mut Option<String>,
) {
    // While any install runs, every Install button is disabled; the one being
    // installed shows a spinner in place of the button.
    let this_installing = installing.as_deref() == Some(r.name.as_str());
    let any_installing = installing.is_some();
    egui::Frame::none()
        .fill(ui::color::BG_ELEVATED)
        .stroke(egui::Stroke::new(1.0_f32, ui::color::BORDER))
        .rounding(egui::Rounding::same(8.0))
        .inner_margin(egui::Margin::same(14.0))
        .show(ui, |ui| {
            ui.set_min_width(ui.available_width());
            ui.horizontal_top(|ui| {
                // The column is as wide as its buttons (Install / GitHub); the
                // text beside it gets what is left.
                let install_lbl = i18n::t("modules.install");
                let github_lbl = i18n::t("modules.github");
                let report_lbl = i18n::t("modules.report");
                let report = report_page(r);
                let bw = button_size(ui, &[&install_lbl, &github_lbl, &report_lbl]);
                let right_w = bw.x.max(112.0);
                let spacing = ui.spacing().item_spacing.x;
                let left_w = (ui.available_width() - right_w - spacing).max(200.0);

                ui.allocate_ui_with_layout(
                    egui::vec2(left_w, 0.0),
                    egui::Layout::top_down(egui::Align::Min),
                    |ui| {
                        ui.set_min_width(left_w);
                        ui.horizontal_wrapped(|ui| {
                            ui.label(
                                egui::RichText::new(r.title.as_deref().unwrap_or(&r.name))
                                    .size(16.0)
                                    .strong(),
                            );
                            if let Some(v) = &r.version {
                                ui.label(
                                    egui::RichText::new(format!("v{v}"))
                                        .monospace()
                                        .color(ui::color::TEXT_MUTED),
                                );
                            }
                            // The team's, or the organization it is
                            // published by, named.
                            match &r.owner {
                                None => mark_badge_pending(ui, true),
                                Some(owner) => owner_badge(ui, owner),
                            }
                            // Its publisher is gone: said on the card,
                            // not only under the pointer.
                            if r.owner.as_ref().is_some_and(|owner| owner.gone) {
                                ui.scope(|ui| warn_badge(ui, &i18n::t("module.publisher_gone")))
                                    .response
                                    .on_hover_text(i18n::t("modules.organization_gone"));
                            }
                            // Private: shown to this workspace's members.
                            if r.private {
                                private_badge(ui, r.through.as_deref());
                            }
                            for cap in &r.capabilities {
                                badge(ui, cap);
                            }
                            badge(ui, "not installed");
                            if old {
                                badge(ui, &i18n::t("modules.mark_old"));
                            }
                        });
                        // For another Limen than this one: said, and there
                        // is no button to install it by.
                        if let Some(why) = &r.needs_limen {
                            ui.add_space(6.0);
                            ui.label(
                                egui::RichText::new(
                                    i18n::t("modules.needs_limen").replace("{why}", why),
                                )
                                .color(ui::color::WARNING),
                            );
                        }
                        if let Some(desc) = &r.description {
                            ui.add_space(6.0);
                            ui.label(desc);
                        }
                        if !r.tags.is_empty() {
                            ui.add_space(6.0);
                            ui.horizontal_wrapped(|ui| {
                                for t in &r.tags {
                                    if tag_chip(ui, t).clicked() {
                                        *tag_click = Some(format!("tag:{t}"));
                                    }
                                }
                            });
                        }
                        if !r.repo.is_empty() {
                            ui.add_space(6.0);
                            ui.label(
                                egui::RichText::new(&r.repo)
                                    .small()
                                    .color(ui::color::TEXT_MUTED),
                            );
                        }
                    },
                );

                ui.allocate_ui_with_layout(
                    egui::vec2(right_w, 0.0),
                    egui::Layout::top_down(egui::Align::Max),
                    |ui| {
                        if old || r.needs_limen.is_some() {
                            // As the website last listed it: there is no
                            // saying it is still there, or at this version.
                            // Or it is for another Limen than this.
                        } else if this_installing {
                            // This module is downloading — spinner + label.
                            ui.allocate_ui_with_layout(
                                bw,
                                egui::Layout::left_to_right(egui::Align::Center),
                                |ui| {
                                    ui.spinner();
                                    ui.label(
                                        egui::RichText::new(i18n::t("modules.installing"))
                                            .small()
                                            .color(ui::color::TEXT_MUTED),
                                    );
                                },
                            );
                        } else {
                            // Disable while another install is in flight.
                            let clicked = ui
                                .add_enabled_ui(!any_installing, |ui| {
                                    ui::primary_button(ui, &install_lbl, bw)
                                })
                                .inner
                                .clicked();
                            if clicked {
                                *add = Some(r.name.clone());
                            }
                        }
                        // A link to the sources, for a module that has any.
                        if !r.url.is_empty() && ui::outline_button(ui, &github_lbl, bw).clicked() {
                            let url = r.url.clone();
                            ui.output_mut(|o| o.open_url = Some(egui::OpenUrl::new_tab(url)));
                        }
                        if let Some(page) = &report {
                            report_button(ui, &report_lbl, bw, page);
                        }
                    },
                );
            });
        });
}

/// The website gave no list, or no module: why, in the user's language, and
/// a button to ask again. `old`: the list below is the one it gave last.
/// Whether the button was clicked.
fn no_answer_notice(
    ui: &mut egui::Ui,
    why: &crate::worker::NoAnswer,
    old: bool,
    asking: bool,
) -> bool {
    use crate::worker::NoAnswer;
    let mut retry = false;
    egui::Frame::none()
        .fill(ui::color::BG_ELEVATED)
        .stroke(egui::Stroke::new(1.0_f32, ui::color::WARNING))
        .rounding(egui::Rounding::same(8.0))
        .inner_margin(egui::Margin::same(14.0))
        .show(ui, |ui| {
            ui.set_min_width(ui.available_width());
            let (title, detail) = match why {
                NoAnswer::Unavailable(detail) => ("modules.website_down", Some(detail)),
                NoAnswer::Busy => ("modules.website_busy", None),
                NoAnswer::Refused(detail) => ("modules.list_refused", Some(detail)),
            };
            ui.label(egui::RichText::new(i18n::t(title)).strong());
            ui.add_space(2.0);
            ui.label(i18n::t("modules.website_down_hint"));
            if old {
                ui.add_space(2.0);
                ui.label(i18n::t("modules.old_list"));
            }
            // The reason as it came, for whoever has to find out why.
            if let Some(detail) = detail {
                ui.add_space(4.0);
                ui.label(
                    egui::RichText::new(detail)
                        .small()
                        .color(ui::color::TEXT_MUTED),
                );
            }
            ui.add_space(8.0);
            ui.add_enabled_ui(!asking, |ui| {
                let label = i18n::t("modules.retry");
                retry = ui::outline_button(ui, &label, egui::Vec2::ZERO).clicked();
            });
        });
    retry
}

#[cfg(test)]
mod entrance {
    use super::*;

    /// One installed module, as the engine would hand it over.
    fn spec(name: &str) -> ModuleSpec {
        ModuleSpec {
            name: name.into(),
            owner: None,
            display_name: None,
            version: "1".into(),
            description: Some("a module".into()),
            authors: vec![],
            tags: vec![],
            repo: None,
            os: vec![],
            capabilities: vec![],
            requires: Default::default(),
            optional: Default::default(),
            optional_deps: Default::default(),
            permissions: Default::default(),
            language: limen_proto::manifest::Language::Native,
            launch: limen_core::Launch::Native("x".into()),
            cwd: std::path::PathBuf::from("."),
        }
    }

    /// Draw the page at `time`, with the reveal armed at `armed`, and report
    /// how many pieces of text were painted and the faintest of them.
    ///
    /// Both halves matter: egui drops a shape whose opacity is exactly zero, so
    /// a card that has not started arriving yet is *absent* rather than
    /// transparent — the count catches those, the alpha catches the ones
    /// part-way in.
    fn painted(ctx: &egui::Context, armed: f64, time: f64) -> (usize, u8) {
        let shapes = shapes(ctx, armed, time);
        let mut faintest = 255;
        let mut texts = 0;
        for clipped in &shapes {
            if let egui::Shape::Text(t) = &clipped.shape {
                texts += 1;
                faintest = faintest.min(t.fallback_color.a());
            }
        }
        (texts, faintest)
    }

    /// The page with three installed modules, as it is painted.
    fn shapes(ctx: &egui::Context, armed: f64, time: f64) -> Vec<egui::epaint::ClippedShape> {
        let mods = [spec("alpha"), spec("beta"), spec("gamma")];
        let mut revealed = Some(armed);
        let out = ctx.run(
            egui::RawInput {
                time: Some(time),
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(980.0, 640.0),
                )),
                ..Default::default()
            },
            |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| {
                    modules_page(
                        ui,
                        &mods,
                        &HashMap::new(),
                        &HashSet::new(),
                        &HashMap::new(),
                        &HashMap::new(),
                        &HashMap::new(),
                        &HashMap::new(),
                        &HashMap::new(),
                        &[],
                        false,
                        &None,
                        false,
                        &mut false,
                        &None,
                        &None,
                        &mut ModuleFilter::All,
                        &mut String::new(),
                        &mut None,
                        &mut None,
                        &mut None,
                        &mut None,
                        &mut None,
                        &mut false,
                        &mut revealed,
                        &mut ModuleFilter::All,
                        &HashMap::new(),
                        &HashMap::new(),
                        &HashSet::new(),
                        &mut None,
                        &mut Categories {
                            all: &std::collections::BTreeMap::new(),
                            filter: &mut None,
                            official_only: &mut false,
                        },
                    );
                });
            },
        );
        out.shapes
    }

    /// A module whose revoked version was kept, or left off, has the
    /// button that asks about it again on its card — and no other has.
    #[test]
    fn the_card_of_an_answered_revoked_module_offers_to_change_the_answer() {
        let ctx = egui::Context::default();
        ui::apply_theme(&ctx);
        // Long after the page was arrived at: every card is there.
        let label = i18n::t("revocation.change").to_uppercase();
        let buttons = |ctx: &egui::Context| {
            let _ = shapes(ctx, 0.0, 5.0);
            shapes(ctx, 0.0, 6.0)
                .iter()
                .filter(|clipped| match &clipped.shape {
                    egui::Shape::Text(t) => t.galley.text().to_uppercase() == label,
                    _ => false,
                })
                .count()
        };
        assert_eq!(buttons(&ctx), 0);
        crate::app::revocation::set_answerable(&ctx, ["beta".to_string()].into());
        assert_eq!(buttons(&ctx), 1);
        crate::app::revocation::set_answerable(&ctx, HashSet::new());
        assert_eq!(buttons(&ctx), 0);
    }

    /// A module that is not what was installed has the button that
    /// fetches it again on its card — and no other has.
    #[test]
    fn the_card_of_a_module_that_is_not_as_installed_offers_to_fetch_it_again() {
        let ctx = egui::Context::default();
        ui::apply_theme(&ctx);
        let label = i18n::t("module.repair").to_uppercase();
        assert_ne!(label, "MODULE.REPAIR");
        let buttons = |ctx: &egui::Context| {
            let _ = shapes(ctx, 0.0, 5.0);
            shapes(ctx, 0.0, 6.0)
                .iter()
                .filter(|clipped| match &clipped.shape {
                    egui::Shape::Text(t) => t.galley.text().to_uppercase() == label,
                    _ => false,
                })
                .count()
        };
        assert_eq!(buttons(&ctx), 0);
        crate::app::revocation::set_repairable(&ctx, ["gamma".to_string()].into());
        assert_eq!(buttons(&ctx), 1);
        crate::app::revocation::set_repairable(&ctx, HashSet::new());
        assert_eq!(buttons(&ctx), 0);
    }

    /// The card list has a staggered entrance: the cards are not all there at
    /// once, and the ones on their way are part-way faded. If arriving on the
    /// page paints the finished list straight away, the entrance is not
    /// running — which is what "it just shows" looks like.
    #[test]
    fn the_card_list_fades_in_when_the_page_is_arrived_at() {
        let ctx = egui::Context::default();
        ui::apply_theme(&ctx);
        ui::set_animations(true);
        // A frame to let egui settle its fonts and layout.
        let _ = painted(&ctx, 0.0, 0.0);

        let (arriving, _) = painted(&ctx, 10.0, 10.0);
        let (early, faint) = painted(&ctx, 10.0, 10.06);
        let (settled, opaque) = painted(&ctx, 10.0, 11.0);

        assert_eq!(opaque, 255, "a second later everything is fully opaque");
        assert!(
            arriving < settled,
            "on arrival the cards are not all painted yet: {arriving} of {settled}"
        );
        assert!(
            early < settled || faint < 255,
            "part-way through, the list is still arriving: {early} of {settled}, faintest {faint}"
        );
    }
}

#[cfg(test)]
mod no_answer {
    use super::*;
    use crate::worker::NoAnswer;

    fn listed(name: &str) -> RemoteModule {
        RemoteModule {
            name: name.into(),
            title: None,
            repo: String::new(),
            description: Some("a module of the website's".into()),
            url: String::new(),
            version: Some("1.0.0".into()),
            capabilities: vec![],
            tags: vec![],
            needs_limen: None,
            ..Default::default()
        }
    }

    /// What one frame of the page painted, and whether "Try again" was
    /// clicked in it: every piece of text, with where it is.
    struct Frame {
        texts: Vec<(String, egui::Pos2)>,
        retry: bool,
    }

    impl Frame {
        /// Whatever the case: a button's label is painted in capitals.
        fn find(&self, text: &str) -> Option<egui::Pos2> {
            let wanted = text.to_uppercase();
            let found = self
                .texts
                .iter()
                .find(|(painted, _)| painted.to_uppercase() == wanted);
            found.map(|(_, at)| *at)
        }

        fn says(&self, text: &str) -> bool {
            self.find(text).is_some()
        }

        fn at(&self, text: &str) -> egui::Pos2 {
            self.find(text)
                .unwrap_or_else(|| panic!("{text:?} is not on the page: {:?}", self.texts))
        }
    }

    thread_local! {
        /// "Official only", as the page drawn by [`frame`] has it: a test
        /// sets it for its own thread.
        static OFFICIAL_ONLY: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    }

    /// The page long after it was arrived at, so that everything is there.
    fn frame(
        ctx: &egui::Context,
        remote: &[RemoteModule],
        problem: &Option<NoAnswer>,
        old: bool,
        asking: bool,
        events: Vec<egui::Event>,
    ) -> Frame {
        let mut revealed = Some(0.0);
        let mut retry = false;
        let input = egui::RawInput {
            time: Some(100.0),
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(980.0, 640.0),
            )),
            events,
            ..Default::default()
        };
        let out = ctx.run(input, |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                modules_page(
                    ui,
                    &[],
                    &HashMap::new(),
                    &HashSet::new(),
                    &HashMap::new(),
                    &HashMap::new(),
                    &HashMap::new(),
                    &HashMap::new(),
                    &HashMap::new(),
                    remote,
                    asking,
                    problem,
                    old,
                    &mut retry,
                    &None,
                    &None,
                    &mut ModuleFilter::All,
                    &mut String::new(),
                    &mut None,
                    &mut None,
                    &mut None,
                    &mut None,
                    &mut None,
                    &mut false,
                    &mut revealed,
                    &mut ModuleFilter::All,
                    &HashMap::new(),
                    &HashMap::new(),
                    &HashSet::new(),
                    &mut None,
                    &mut Categories {
                        all: &std::collections::BTreeMap::new(),
                        filter: &mut None,
                        official_only: &mut OFFICIAL_ONLY.get(),
                    },
                );
            });
        });
        let texts = out
            .shapes
            .iter()
            .filter_map(|clipped| match &clipped.shape {
                egui::Shape::Text(t) => Some((t.galley.text().to_string(), t.pos)),
                _ => None,
            })
            .collect();
        Frame { texts, retry }
    }

    /// The website away: said in the user's words, with the reason as it
    /// came, the list it gave last marked as old — and nothing in it to
    /// install.
    #[test]
    fn a_website_that_is_away_is_said_so_and_its_old_list_installs_nothing() {
        let ctx = egui::Context::default();
        ui::apply_theme(&ctx);
        let remote = [listed("alpha")];
        let install = i18n::t("modules.install");
        let _ = frame(&ctx, &remote, &None, false, false, vec![]);

        // It answers: the card, with its button, and no notice.
        let page = frame(&ctx, &remote, &None, false, false, vec![]);
        assert!(
            page.says("alpha") && page.says(&install),
            "{:?}",
            page.texts
        );
        assert!(!page.says(&i18n::t("modules.retry")));

        // Away, with the list it gave last.
        let away = Some(NoAnswer::Unavailable("no answer from the website".into()));
        let page = frame(&ctx, &remote, &away, true, false, vec![]);
        for said in [
            i18n::t("modules.website_down"),
            i18n::t("modules.website_down_hint"),
            i18n::t("modules.old_list"),
            i18n::t("modules.retry"),
            i18n::t("modules.mark_old"),
            "no answer from the website".to_string(),
            "alpha".to_string(),
        ] {
            assert!(page.says(&said), "{said:?} is not said: {:?}", page.texts);
        }
        assert!(
            !page.says(&install),
            "nothing is installed from an old list"
        );

        // Away, and it never gave a list: no word of an old one.
        let page = frame(&ctx, &[], &away, false, false, vec![]);
        assert!(page.says(&i18n::t("modules.website_down")));
        assert!(!page.says(&i18n::t("modules.old_list")));

        // "Too many requests" is said as that, not as being away.
        let page = frame(&ctx, &remote, &Some(NoAnswer::Busy), true, false, vec![]);
        assert!(page.says(&i18n::t("modules.website_busy")));
        assert!(!page.says(&i18n::t("modules.website_down")));
    }

    /// A card says whose the module is — the organization, by its name,
    /// in place of "official" — and marks a private version.
    #[test]
    fn a_card_names_the_organization_and_marks_a_private_version() {
        let ctx = egui::Context::default();
        ui::apply_theme(&ctx);
        let theirs = RemoteModule {
            name: "org1/probe".into(),
            owner: Some(limen_registry::RemoteOwner {
                slug: "org1".into(),
                name: "Org One".into(),
                gone: false,
            }),
            private: true,
            through: Some("Development".into()),
            ..listed("org1/probe")
        };
        let remote = [listed("alpha"), theirs];
        let _ = frame(&ctx, &remote, &None, false, false, vec![]);
        let page = frame(&ctx, &remote, &None, false, false, vec![]);
        let official = i18n::t("modules.mark_official");
        let by = i18n::t("modules.by_organization").replace("{name}", "Org One");
        let private = i18n::t("modules.mark_private");
        assert!(
            page.says("org1/probe") && page.says(&by) && page.says(&private),
            "{:?}",
            page.texts
        );
        // One of each: the team's is official and not private, the
        // organization's is neither called official.
        let count = |text: &str| page.texts.iter().filter(|(t, _)| t == text).count();
        assert_eq!(
            (count(&official), count(&by), count(&private)),
            (1, 1, 1),
            "{:?}",
            page.texts
        );
    }

    /// With no sign-in the list has the organizations' public modules
    /// beside the team's, each with whose it is; "official only" leaves
    /// the team's. It is a chip of the page, and is said in words.
    #[test]
    fn official_only_leaves_the_teams_modules() {
        let ctx = egui::Context::default();
        ui::apply_theme(&ctx);
        let theirs = RemoteModule {
            name: "org1/probe".into(),
            owner: Some(limen_registry::RemoteOwner {
                slug: "org1".into(),
                name: "Org One".into(),
                gone: false,
            }),
            ..listed("org1/probe")
        };
        let remote = [listed("alpha"), theirs];
        let by = i18n::t("modules.by_organization").replace("{name}", "Org One");
        let chip = i18n::t("modules.filter.official");
        assert_ne!(chip, "modules.filter.official");
        let _ = frame(&ctx, &remote, &None, false, false, vec![]);
        let page = frame(&ctx, &remote, &None, false, false, vec![]);
        assert!(page.says(&chip), "{:?}", page.texts);
        assert!(page.says("alpha") && page.says("org1/probe") && page.says(&by));
        // Not private: nobody is signed in, and it is anybody's.
        assert!(!page.says(&i18n::t("modules.mark_private")));

        OFFICIAL_ONLY.set(true);
        let _ = frame(&ctx, &remote, &None, false, false, vec![]);
        let page = frame(&ctx, &remote, &None, false, false, vec![]);
        OFFICIAL_ONLY.set(false);
        assert!(page.says("alpha"), "{:?}", page.texts);
        assert!(
            !page.says("org1/probe") && !page.says(&by),
            "{:?}",
            page.texts
        );

        // What it keeps: the team's on offer, and of what is installed
        // the team's as it was signed — not an organization's, not the
        // user's own copy, not one whose files were changed.
        use limen_registry::Standing;
        assert!(offered_by_the_team(&remote[0]) && !offered_by_the_team(&remote[1]));
        let of = |standing: Standing| (standing, String::new());
        assert!(is_official(Some(&of(Standing::Official))));
        for other in [Standing::ThirdParty, Standing::Local, Standing::Modified] {
            assert!(!is_official(Some(&of(other))));
        }
        assert!(!is_official(None));
    }

    /// A module whose publisher is gone is marked as that on its card;
    /// an organization's public module has "Report", which leads to its
    /// page on the website — the team's has none, nor a private version.
    #[test]
    fn a_gone_publisher_is_marked_and_a_public_module_is_reported_on_its_page() {
        let ctx = egui::Context::default();
        ui::apply_theme(&ctx);
        limen_registry::set_website(Some("https://limen.example/api/v1/".into()));
        let of = |name: &str, gone: bool, private: bool| RemoteModule {
            name: name.into(),
            owner: Some(limen_registry::RemoteOwner {
                slug: "org1".into(),
                name: "Org One".into(),
                gone,
            }),
            private,
            ..listed(name)
        };
        let (open, gone, private) = (
            of("org1/open", false, false),
            of("org1/left", true, false),
            of("org1/inner", false, true),
        );
        assert_eq!(
            report_page(&open).as_deref(),
            Some("https://limen.example/modules/org1/open")
        );
        assert_eq!(
            report_page(&gone).as_deref(),
            Some("https://limen.example/modules/org1/left")
        );
        assert_eq!(report_page(&private), None);
        assert_eq!(report_page(&listed("alpha")), None);

        let mark = i18n::t("module.publisher_gone");
        let report = i18n::t("modules.report");
        for key in [&mark, &report, &i18n::t("modules.report_hint")] {
            assert!(!key.starts_with("module"), "{key}");
        }
        let count = |remote: &[RemoteModule], text: &str| {
            let _ = frame(&ctx, remote, &None, false, false, vec![]);
            let page = frame(&ctx, remote, &None, false, false, vec![]);
            let wanted = text.to_uppercase();
            let found = page
                .texts
                .iter()
                .filter(|(t, _)| t.to_uppercase() == wanted);
            found.count()
        };
        // The team's: neither. The organization's that anybody is shown:
        // reported, and marked when its publisher is gone. A private
        // version: not reported.
        let team = [listed("alpha")];
        assert_eq!((count(&team, &mark), count(&team, &report)), (0, 0));
        let theirs = [listed("alpha"), open, gone, private];
        assert_eq!((count(&theirs, &mark), count(&theirs, &report)), (1, 2));
    }

    /// "Try again" asks again — once, and not while the answer is awaited.
    #[test]
    fn try_again_is_a_button_that_asks_again() {
        let ctx = egui::Context::default();
        ui::apply_theme(&ctx);
        let away = Some(NoAnswer::Unavailable("no answer".into()));
        let draw =
            |asking: bool, events: Vec<egui::Event>| frame(&ctx, &[], &away, false, asking, events);
        let _ = draw(false, vec![]);
        let at = draw(false, vec![]).at(&i18n::t("modules.retry")) + egui::vec2(4.0, 4.0);
        let press = |pressed: bool| egui::Event::PointerButton {
            pos: at,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: Default::default(),
        };
        let click = |asking: bool| {
            let moved = draw(asking, vec![egui::Event::PointerMoved(at)]).retry;
            let down = draw(asking, vec![press(true)]).retry;
            let up = draw(asking, vec![press(false)]).retry;
            let after = draw(asking, vec![]).retry;
            [moved, down, up, after].iter().filter(|c| **c).count()
        };
        assert_eq!(click(true), 0, "not while the website is being asked");
        assert_eq!(click(false), 1);
    }
}
