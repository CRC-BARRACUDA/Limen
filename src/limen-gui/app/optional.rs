//! Optional functions: a button that needs a module the user does not have.
//!
//! A module used to hide such a button, which left the user no way to learn
//! the function existed. Now the button is always drawn. While what it needs
//! is missing it is drawn as an offer, and pressing it opens the window here:
//! what has to be installed, Install, Close. Once the install is through the
//! window closes and the button does what it was pressed for.

use std::sync::Arc;

use super::*;

/// One module the offer would install or update.
#[derive(Debug, Clone)]
pub struct OfferItem {
    pub name: String,
    /// What the manifest asks for: the versions of it that will do, or the
    /// path of the user's own.
    pub source: String,
    /// The version installed now, when one is: this is then an update.
    pub installed: Option<String>,
    pub dep: limen_proto::DepSpec,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum OfferStage {
    Asking,
    Installing,
    Failed(String),
}

/// A pressed button, held until what it needs is installed.
#[derive(Debug, Clone)]
pub struct OptionalOffer {
    /// What to run afterwards.
    pub invoke: ui::Invoke,
    /// The tab it was pressed in. What a button sends is read off the screen
    /// it is on, so it is run only if that is still the screen.
    pub asked_in: Option<Tab>,
    /// The module whose function this is: its name, title and directory.
    pub owner: String,
    pub owner_title: String,
    pub owner_dir: std::path::PathBuf,
    /// The capabilities that are missing.
    pub needs: Vec<String>,
    pub items: Vec<OfferItem>,
    /// Missing capabilities the owner's manifest names no module for.
    pub unknown: Vec<String>,
    pub stage: OfferStage,
}

/// What to install so that `needs` are met for `owner`: the entries of its
/// `[optional.dependencies]` that are for them, each once — and the needs no
/// entry is for.
pub fn offer_items(
    owner: &ModuleSpec,
    needs: &[String],
    installed: &[ModuleSpec],
) -> (Vec<OfferItem>, Vec<String>) {
    let mut items: Vec<OfferItem> = Vec::new();
    let mut unknown = Vec::new();
    for capability in needs {
        let deps = limen_proto::optional_deps_for(&owner.optional_deps, capability);
        if deps.is_empty() {
            unknown.push(capability.clone());
        }
        for (name, dep) in deps {
            if items.iter().any(|i| &i.name == name) {
                continue;
            }
            items.push(OfferItem {
                name: name.clone(),
                source: dep.source(),
                installed: installed.iter().find(|m| &m.name == name).map(|m| m.version.clone()),
                dep: dep.dep(),
            });
        }
    }
    (items, unknown)
}

impl LimenApp {
    /// The module a pressed button belongs to: the one it calls, or failing
    /// that the one whose tab it was pressed in.
    fn optional_owner(&self, invoke: &ui::Invoke) -> Option<&ModuleSpec> {
        let active = match self.active_tab() {
            Some(Tab::Module(name)) => self.modules.iter().find(|m| m.name == name),
            _ => None,
        };
        let called = self.module_of(&invoke.action.capability);
        // The one that declared what is needed, when only one of them did.
        let declares = |m: &&ModuleSpec| {
            invoke.needs.iter().any(|c| m.optional.contains_key(c)) || !m.optional_deps.is_empty()
        };
        called.filter(declares).or(active.filter(declares)).or(called).or(active)
    }

    /// The capabilities a view of `owner` may count on — what the buttons in
    /// it are checked against. Worked out once per set of modules.
    pub(crate) fn met_capabilities(&mut self, owner: Option<&str>) -> Arc<HashSet<String>> {
        let key = owner.unwrap_or_default().to_string();
        if let Some(met) = self.met_cache.get(&key) {
            return met.clone();
        }
        let spec = self.modules.iter().find(|m| m.name == key);
        let met: HashSet<String> = self
            .loaded
            .iter()
            .filter(|c| limen_core::optional_met(spec, c, &self.modules, &self.loaded))
            .cloned()
            .collect();
        let met = Arc::new(met);
        self.met_cache.insert(key, met.clone());
        met
    }

    /// The offer to make for a pressed button, if it needs something that is
    /// not there. `None`: run it.
    pub(crate) fn optional_offer_for(&self, invoke: &ui::Invoke) -> Option<OptionalOffer> {
        if invoke.needs.is_empty() {
            return None;
        }
        let owner = self.optional_owner(invoke);
        // Asked again here rather than taken from the button: the view it was
        // drawn from may be older than the last install.
        let needs: Vec<String> = invoke
            .needs
            .iter()
            .filter(|c| !limen_core::optional_met(owner, c, &self.modules, &self.loaded))
            .cloned()
            .collect();
        if needs.is_empty() {
            return None;
        }
        let (items, unknown) = match owner {
            Some(owner) => offer_items(owner, &needs, &self.modules),
            None => (Vec::new(), needs.clone()),
        };
        Some(OptionalOffer {
            invoke: invoke.clone(),
            asked_in: self.active_tab(),
            owner: owner.map(|o| o.name.clone()).unwrap_or_default(),
            owner_title: owner
                .map(|o| o.display_name.clone().unwrap_or_else(|| o.name.clone()))
                .unwrap_or_default(),
            owner_dir: owner.map(|o| o.cwd.clone()).unwrap_or_default(),
            needs,
            items,
            unknown,
            stage: OfferStage::Asking,
        })
    }

    /// Send the install of the open offer.
    pub(crate) fn optional_install(&mut self, accept_unsigned: bool) {
        let Some(offer) = self.optional_offer.as_mut() else {
            return;
        };
        offer.stage = OfferStage::Installing;
        let names: Vec<&str> = offer.items.iter().map(|i| i.name.as_str()).collect();
        self.status = format!("installing {}…", names.join(", "));
        self.worker.send(Command::AddOptional {
            owner_dir: offer.owner_dir.clone(),
            deps: offer.items.iter().map(|i| (i.name.clone(), i.dep.clone())).collect(),
            accept_unsigned,
        });
    }

    /// The install is over. Returns what to run, when it brought what was
    /// needed.
    pub(crate) fn optional_done(
        &mut self,
        restarted: &[String],
        error: Option<String>,
    ) -> Option<ui::Invoke> {
        // A module started again has forgotten the screen it had been showing.
        for name in restarted {
            if self.active_tab() != Some(Tab::Module(name.clone())) {
                self.module_pages.remove(name);
            }
        }
        let offer = self.optional_offer.as_mut()?;
        if offer.stage != OfferStage::Installing {
            return None;
        }
        // Held back as unsigned: the user is being asked, and the answer
        // sends it again.
        if self.pending_unsigned == Some(crate::worker::HeldInstall::Optional) {
            offer.stage = OfferStage::Asking;
            return None;
        }
        if let Some(e) = error {
            offer.stage = OfferStage::Failed(e);
            return None;
        }
        let owner = self.modules.iter().find(|m| m.name == offer.owner);
        let still: Vec<&String> = offer
            .needs
            .iter()
            .filter(|c| !limen_core::optional_met(owner, c, &self.modules, &self.loaded))
            .collect();
        if !still.is_empty() {
            // Installed, and it did not help: the module failed to start, or
            // is still older than what was asked for. Its own tab says why.
            let why = offer
                .items
                .iter()
                .find_map(|i| self.failed.get(&i.name).map(|e| format!("{}: {e}", i.name)))
                .unwrap_or_else(|| {
                    let list: Vec<&str> = still.iter().map(|s| s.as_str()).collect();
                    i18n::t("optional.still_missing").replace("{capabilities}", &list.join(", "))
                });
            offer.stage = OfferStage::Failed(why);
            return None;
        }
        let offer = self.optional_offer.take()?;
        // The user went elsewhere while it installed. The function is there
        // now and the button says so; pressing it is theirs to do.
        if self.active_tab() != offer.asked_in {
            self.status = i18n::t("optional.ready");
            return None;
        }
        let mut go = offer.invoke;
        go.needs.clear();
        Some(go)
    }

    /// Draw the window. Called every frame, so that it can animate shut.
    pub(crate) fn optional_frame(&mut self, ctx: &egui::Context) {
        // Out of the way while the unsigned question is being asked over it.
        let open = self.optional_offer.is_some()
            && self.pending_unsigned != Some(crate::worker::HeldInstall::Optional);
        if self.optional_offer.is_some() {
            self.optional_showing = self.optional_offer.clone();
        }
        let Some(offer) = self.optional_showing.clone() else {
            return;
        };
        let (mut install, mut close) = (false, false);
        let opts = ui::OverlayOpts { width: 520.0, bounds: self.content_rect, ..Default::default() };
        let out = ui::overlay(ctx, egui::Id::new("limen_optional"), open, &opts, |ui| {
            offer_window(ui, &offer, &mut install, &mut close);
        });
        if out.closed && !open {
            self.optional_showing = None;
        }
        if !open {
            return;
        }
        if install {
            self.optional_install(false);
        } else if close || out.back || out.close {
            // Closing while it installs lets the install finish and drops
            // the rest: a function nobody is waiting for is not run.
            self.optional_offer = None;
        }
    }
}

fn offer_window(ui: &mut egui::Ui, offer: &OptionalOffer, install: &mut bool, close: &mut bool) {
    let installing = offer.stage == OfferStage::Installing;
    let updates_only = !offer.items.is_empty() && offer.items.iter().all(|i| i.installed.is_some());
    ui.vertical_centered(|ui| {
        ui.label(egui::RichText::new(i18n::t("optional.title")).size(17.0).strong());
        ui.add_space(10.0);
        if !offer.items.is_empty() {
            let body = if updates_only { "optional.body_update" } else { "optional.body" };
            ui.label(
                egui::RichText::new(i18n::t(body).replace("{module}", &offer.owner_title))
                    .color(ui::color::TEXT_MUTED),
            );
            ui.add_space(12.0);
            egui::Frame::none()
                .fill(ui::color::BG_WIDGET)
                .stroke(egui::Stroke::new(1.0_f32, ui::color::BORDER))
                .inner_margin(egui::Margin::symmetric(16.0, 10.0))
                .show(ui, |ui| {
                    for item in &offer.items {
                        ui.horizontal(|ui| {
                            ui.label(egui::RichText::new(&item.name).strong());
                            ui.label(
                                egui::RichText::new(&item.source)
                                    .small()
                                    .color(ui::color::TEXT_MUTED),
                            );
                            ui.with_layout(
                                egui::Layout::right_to_left(egui::Align::Center),
                                |ui| {
                                    let (text, tint) = match &item.installed {
                                        Some(v) => (
                                            i18n::t("optional.update").replace("{version}", v),
                                            ui::color::WARNING,
                                        ),
                                        None => (i18n::t("optional.install"), ui::color::SUCCESS),
                                    };
                                    ui.label(egui::RichText::new(text).small().color(tint));
                                },
                            );
                        });
                    }
                });
        }
        for capability in &offer.unknown {
            ui.add_space(8.0);
            ui.label(
                egui::RichText::new(
                    i18n::t("optional.unknown").replace("{capability}", capability),
                )
                .color(ui::color::WARNING),
            );
        }
        match &offer.stage {
            OfferStage::Installing => {
                ui.add_space(12.0);
                // Centred by hand: a horizontal strip takes the full width and
                // starts at its left.
                let text = i18n::t("optional.installing");
                let w = 22.0 + ui.painter().layout_no_wrap(
                    text.clone(),
                    egui::TextStyle::Body.resolve(ui.style()),
                    ui::color::TEXT,
                ).size().x;
                ui.horizontal(|ui| {
                    ui.add_space(((ui.available_width() - w) / 2.0).max(0.0));
                    ui.spinner();
                    ui.label(text);
                });
            }
            OfferStage::Failed(why) => {
                ui.add_space(12.0);
                ui.label(egui::RichText::new(why).color(ui::color::ERROR));
            }
            OfferStage::Asking => {}
        }
        ui.add_space(18.0);

        const BW: f32 = 150.0;
        let can_install = !offer.items.is_empty();
        let gap = ui.spacing().item_spacing.x;
        let pair = if can_install { BW * 2.0 + gap } else { BW };
        ui.horizontal(|ui| {
            ui.add_space(((ui.available_width() - pair) / 2.0).max(0.0));
            if can_install {
                let label = match (&offer.stage, updates_only) {
                    (OfferStage::Failed(_), _) => "optional.retry",
                    (_, true) => "optional.update_yes",
                    _ => "optional.install_yes",
                };
                ui.add_enabled_ui(!installing, |ui| {
                    if ui::primary_button(ui, &i18n::t(label), egui::vec2(BW, 0.0)).clicked() {
                        *install = true;
                    }
                });
            }
            if ui::outline_button(ui, &i18n::t("optional.close"), egui::vec2(BW, 0.0)).clicked() {
                *close = true;
            }
        });
    });
}
