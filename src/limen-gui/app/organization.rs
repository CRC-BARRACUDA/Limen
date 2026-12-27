//! The question before an organization's module: whose it is, the keys to
//! compare, and a "no" that is the answer unless the user picks the other.
//!
//! It is not the routine "install this?" and must not read as one. A module
//! of the team's is the team's by a key built into Limen; an organization's
//! is that organization's by a key the website lists — and the only check
//! of that list that does not go through the website is the user's eyes on
//! the fingerprints. So the fingerprints are the middle of this window, and
//! agreeing is the button that has to be looked for.

use super::*;
use limen_registry::{Agreement, AskedKey, OrganizationQuestion};

/// One key as the window shows it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KeyShown {
    /// The fingerprint in groups of four: made to be compared by eye.
    pub fingerprint: String,
    /// The key's own user id, with what else there is to say of it.
    pub about: String,
}

/// The words of the question, in the user's language.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Asking {
    pub title: String,
    pub lead: String,
    pub keys_title: String,
    pub keys: Vec<KeyShown>,
    pub compare: String,
    pub ask: String,
    pub yes: String,
    pub no: String,
}

/// A fingerprint in groups of four hex digits.
pub fn grouped(fingerprint: &str) -> String {
    let digits: Vec<char> = fingerprint.chars().filter(|c| !c.is_whitespace()).collect();
    digits
        .chunks(4)
        .map(|four| four.iter().collect::<String>())
        .collect::<Vec<_>>()
        .join(" ")
}

fn shown(key: &AskedKey, signed_by: &str) -> KeyShown {
    let mut about = Vec::new();
    if !key.user_id.is_empty() {
        about.push(key.user_id.clone());
    }
    // The day, not the second.
    if let Some(day) = key.added_at.get(..10).filter(|day| !day.is_empty()) {
        about.push(i18n::t("organization.added").replace("{date}", day));
    }
    if key.state == "retired" {
        about.push(i18n::t("organization.retired"));
    }
    if key.fingerprint == signed_by {
        about.push(i18n::t("organization.signed_this"));
    }
    KeyShown {
        fingerprint: grouped(&key.fingerprint),
        about: about.join(" · "),
    }
}

/// What the window asks for `question`: the first module of an
/// organization, or a key of a known one that was not confirmed.
pub fn asking(question: &OrganizationQuestion) -> Asking {
    let kind = if question.first { "first" } else { "new" };
    let put = |key: &str| {
        i18n::t(&format!("organization.{kind}_{key}"))
            .replace("{name}", &question.name)
            .replace("{slug}", &question.slug)
            .replace("{module}", &question.module)
            .replace("{version}", &question.version)
    };
    Asking {
        title: put("title"),
        lead: put("lead"),
        keys_title: put("keys"),
        keys: question
            .keys
            .iter()
            .map(|key| shown(key, &question.signed_by))
            .collect(),
        compare: i18n::t("organization.compare").replace("{name}", &question.name),
        ask: put("ask"),
        yes: put("yes"),
        no: i18n::t("organization.no"),
    }
}

/// The user's "yes" to `question`: that organization, and every key that
/// was on the screen when they said it — no other.
pub fn agreement(question: &OrganizationQuestion) -> Agreement {
    Agreement {
        workspace_id: question.workspace_id.clone(),
        fingerprints: question
            .keys
            .iter()
            .map(|key| key.fingerprint.clone())
            .collect(),
    }
}

/// Draw the question. `Some(true)`: the user agreed; `Some(false)`: they
/// said no, closed it or pressed Esc; `None` while it is open and
/// unanswered. "No" is the filled button, and the one Enter presses.
#[doc(hidden)]
pub fn organization_dialog(
    ctx: &egui::Context,
    open: bool,
    asking: Option<&Asking>,
    bounds: Option<egui::Rect>,
) -> Option<bool> {
    let mut answer = None;
    let opts = ui::OverlayOpts {
        width: 560.0,
        max_height: 520.0,
        title: asking.map(|a| a.title.clone()),
        close: true,
        bounds,
        ..Default::default()
    };
    let out = ui::overlay(
        ctx,
        egui::Id::new("limen_organization"),
        open,
        &opts,
        |ui| {
            let Some(asking) = asking else {
                return;
            };
            ui.label(egui::RichText::new(&asking.lead).strong());
            ui.add_space(12.0);
            ui.label(&asking.keys_title);
            ui.add_space(6.0);
            egui::ScrollArea::vertical()
                .max_height(220.0)
                .show(ui, |ui| {
                    for key in &asking.keys {
                        egui::Frame::none()
                            .fill(ui::color::BG_WIDGET)
                            .stroke(egui::Stroke::new(1.0_f32, ui::color::BORDER))
                            .inner_margin(egui::Margin::symmetric(12.0, 8.0))
                            .show(ui, |ui| {
                                ui.set_width(ui.available_width());
                                // Selectable: to be copied beside what the
                                // administrator sent.
                                let mut fingerprint = key.fingerprint.as_str();
                                ui.add(
                                    egui::TextEdit::singleline(&mut fingerprint)
                                        .font(egui::FontId::monospace(13.0))
                                        .frame(false)
                                        .desired_width(f32::INFINITY),
                                );
                                if !key.about.is_empty() {
                                    ui.label(
                                        egui::RichText::new(&key.about)
                                            .small()
                                            .color(ui::color::TEXT_MUTED),
                                    );
                                }
                            });
                        ui.add_space(4.0);
                    }
                });
            ui.add_space(8.0);
            ui.label(egui::RichText::new(&asking.compare).color(ui::color::TEXT_MUTED));
            ui.add_space(12.0);
            ui.label(&asking.ask);
            ui.add_space(14.0);
            ui.horizontal(|ui| {
                // "No" first, filled, and wide; agreeing is the plain one.
                if ui::primary_button(ui, &asking.no, egui::vec2(170.0, 0.0)).clicked() {
                    answer = Some(false);
                }
                if ui::outline_button(ui, &asking.yes, egui::vec2(170.0, 0.0)).clicked() {
                    answer = Some(true);
                }
            });
            if answer.is_none() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                answer = Some(false);
            }
        },
    );
    if out.back || out.close {
        answer = Some(false);
    }
    // Only a live window can be answered; a closing one is an animation.
    open.then_some(answer).flatten()
}

/// The Settings page's part on organizations: those the user agreed to
/// receive modules from — each with the keys confirmed and what is
/// installed of it — and the button that takes an agreement back. What
/// comes back is the workspace id of the one whose button was pressed.
#[doc(hidden)]
pub fn organizations_section(
    ui: &mut egui::Ui,
    shown: &limen_registry::OrganizationsShown,
) -> Option<String> {
    let mut take_back = None;
    let muted = |ui: &mut egui::Ui, text: String| {
        ui.label(
            egui::RichText::new(text)
                .small()
                .color(ui::color::TEXT_MUTED),
        );
    };
    ui.separator();
    ui.add_space(6.0);
    ui.label(egui::RichText::new(i18n::t("settings.organizations")).strong());
    muted(ui, i18n::t("settings.organizations_hint"));
    ui.add_space(6.0);
    if shown.agreed.is_empty() {
        ui.label(i18n::t("settings.organizations_none"));
    }
    for org in &shown.agreed {
        let o = &org.organization;
        egui::Frame::none()
            .fill(ui::color::BG_WIDGET)
            .stroke(egui::Stroke::new(1.0_f32, ui::color::BORDER))
            .inner_margin(egui::Margin::symmetric(12.0, 9.0))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.horizontal(|ui| {
                    ui.label(egui::RichText::new(&o.name).strong());
                    ui.label(egui::RichText::new(&o.slug).color(ui::color::TEXT_MUTED));
                });
                muted(
                    ui,
                    i18n::t("settings.organizations_agreed").replace("{date}", &o.agreed),
                );
                ui.add_space(4.0);
                for (fingerprint, key) in &o.keys {
                    ui.label(egui::RichText::new(grouped(fingerprint)).monospace());
                    let mut about = vec![key.user_id.clone()];
                    about.push(
                        i18n::t("settings.organizations_confirmed")
                            .replace("{date}", &key.confirmed),
                    );
                    about.retain(|word| !word.is_empty());
                    muted(ui, about.join(" · "));
                }
                if !org.modules.is_empty() {
                    ui.add_space(4.0);
                    ui.label(
                        i18n::t("settings.organizations_modules")
                            .replace("{modules}", &org.modules.join(", ")),
                    );
                }
                ui.add_space(6.0);
                let button = i18n::t("settings.organizations_take_back");
                if ui::outline_button(ui, &button, egui::Vec2::ZERO).clicked() {
                    take_back = Some(org.id.clone());
                }
            });
        ui.add_space(6.0);
    }
    if !shown.taken_back.is_empty() {
        ui.add_space(4.0);
        ui.label(
            egui::RichText::new(
                i18n::t("settings.organizations_left")
                    .replace("{modules}", &shown.taken_back.join(", ")),
            )
            .color(ui::color::WARNING),
        );
    }
    take_back
}
