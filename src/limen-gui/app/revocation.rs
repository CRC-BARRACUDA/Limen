//! The question about a revoked version, and what the window says of one.
//!
//! A version that was published can be taken back — by the platform, with
//! its reason, or because the key that signed it was compromised. Limen
//! turns it off the moment it learns of it, before anybody answers, and
//! then asks: keep it, remove it, roll back, or leave it off until a newer
//! version comes. Nothing is removed without that answer, and closing the
//! question is not one: the module stays off, and the question comes back.
//!
//! There is one question for a revoked version, wherever it runs, and it
//! names every workspace that runs it. Where rolling back had nothing to
//! go back to, it is offered again when Limen works there: the rest of
//! the same answer, not the question a second time.

use super::*;
use limen_registry::{Answer, Choice, KEY_COMPROMISED, Place, RevokedShown};

/// What a revoked version needs of the user where Limen works now.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RevocationNeeds {
    /// The question: it was not answered yet.
    Answer,
    /// Rolling back was the answer, and is still to be done here.
    RollBackHere,
    /// It is no longer revoked, and the user had it turned off: offered
    /// again where it is off, not turned on by itself.
    TurnOn,
}

/// The mark of a module that runs and is not updated, and why, in the
/// user's language: which of the three ways their access to it ended.
pub fn not_updated_said(why: limen_registry::NotUpdated) -> (String, String) {
    use limen_registry::NotUpdated;
    let key = match why {
        NotUpdated::SignedOut => "module.not_updated_signed_out",
        NotUpdated::KeyRefused => "module.not_updated_key_refused",
        NotUpdated::NoAccess => "module.not_updated_no_access",
        NotUpdated::Withdrawn => "module.not_updated_withdrawn",
        // Not of the user's access: said by its own name.
        NotUpdated::PublisherGone => {
            return (
                i18n::t("module.publisher_gone"),
                i18n::t("module.publisher_gone_why"),
            );
        }
    };
    (i18n::t("module.not_updated"), i18n::t(key))
}

/// Which of the two, if either.
pub fn revocation_needs(shown: &RevokedShown) -> Option<RevocationNeeds> {
    // One that is only kept beside the version that runs — it runs
    // nowhere — is nothing to ask about: it is not rolled back to.
    if shown.runs_in.is_empty() {
        return None;
    }
    if shown.revoked.undone {
        return shown.here.then_some(RevocationNeeds::TurnOn);
    }
    if shown.revoked.unanswered() {
        return Some(RevocationNeeds::Answer);
    }
    (shown.revoked.choice == Some(Choice::RollBack) && shown.here && shown.roll_back.is_some())
        .then_some(RevocationNeeds::RollBackHere)
}

/// Whether the answer about this version can be given anew where Limen
/// works now: it was "keep" or "leave it off", and it is still revoked.
/// A later answer replaces an earlier one, and all four are open.
pub fn revocation_reopens(shown: &RevokedShown) -> bool {
    shown.here
        && !shown.runs_in.is_empty()
        && !shown.revoked.undone
        && matches!(shown.revoked.choice, Some(Choice::Keep | Choice::Wait))
}

fn answerable_id() -> egui::Id {
    egui::Id::new("limen_revocation_answerable")
}

fn ask_again_id() -> egui::Id {
    egui::Id::new("limen_revocation_ask_again")
}

/// The modules whose card offers to change the answer, for this frame.
pub(crate) fn set_answerable(ctx: &egui::Context, modules: HashSet<String>) {
    ctx.data_mut(|d| d.insert_temp(answerable_id(), std::sync::Arc::new(modules)));
}

/// Whether the card of `module` offers to change the answer.
pub(crate) fn answerable(ctx: &egui::Context, module: &str) -> bool {
    ctx.data(|d| d.get_temp::<std::sync::Arc<HashSet<String>>>(answerable_id()))
        .is_some_and(|modules| modules.contains(module))
}

fn repairable_id() -> egui::Id {
    egui::Id::new("limen_modules_repairable")
}

/// The modules whose card offers to fetch them again: installed from the
/// website, and not what was installed. For this frame.
pub(crate) fn set_repairable(ctx: &egui::Context, modules: HashSet<String>) {
    ctx.data_mut(|d| d.insert_temp(repairable_id(), std::sync::Arc::new(modules)));
}

/// Whether the card of `module` offers to fetch it again.
pub(crate) fn repairable(ctx: &egui::Context, module: &str) -> bool {
    ctx.data(|d| d.get_temp::<std::sync::Arc<HashSet<String>>>(repairable_id()))
        .is_some_and(|modules| modules.contains(module))
}

/// The card's button was pressed: the question about `module` is asked
/// again, at the end of this frame.
pub(crate) fn ask_again(ctx: &egui::Context, module: &str) {
    ctx.data_mut(|d| d.insert_temp(ask_again_id(), module.to_string()));
}

fn take_ask_again(ctx: &egui::Context) -> Option<String> {
    ctx.data_mut(|d| d.remove_temp::<String>(ask_again_id()))
}

/// The words of the question, in the user's language.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RevocationAsking {
    pub title: String,
    /// Who took it back, and what.
    pub lead: String,
    /// The platform's reason, when it gave one.
    pub reason: Option<String>,
    /// The answer there is already, when the question is asked again.
    pub was: Option<String>,
    /// That it is off already, and nothing was removed — or, kept, that
    /// it runs.
    pub stopped: String,
    /// Every workspace that runs it.
    pub runs_in: String,
    /// The modules that need it.
    pub needed_by: Option<String>,
    pub keep: String,
    pub remove: String,
    pub wait: String,
    /// The roll back button; `None` when there is nothing to go back to.
    pub roll_back: Option<String>,
    /// That an older version may not read what the newer one saved.
    pub caveat: Option<String>,
}

/// The places as the question names them: each workspace by its name
/// (`names`: from its id), and the version that is the same everywhere as
/// what it is.
pub fn places_named(places: &[Place], names: &dyn Fn(&str) -> String) -> String {
    let shared_only = places.iter().all(|place| place.is_none());
    let named: Vec<String> = places
        .iter()
        .map(|place| match place {
            Some(id) => names(id),
            None if shared_only => i18n::t("revocation.place_everywhere"),
            None => i18n::t("revocation.place_shared"),
        })
        .collect();
    named.join(", ")
}

pub fn revocation_asking(shown: &RevokedShown, names: &dyn Fn(&str) -> String) -> RevocationAsking {
    let revoked = &shown.revoked;
    let fill = |key: &str| {
        i18n::t(key)
            .replace("{module}", &revoked.module)
            .replace("{version}", &revoked.version)
    };
    let by_key = revoked.reason == KEY_COMPROMISED;
    RevocationAsking {
        title: fill("revocation.title"),
        lead: fill(match by_key {
            true => "revocation.lead_key",
            false => "revocation.lead_platform",
        }),
        reason: match revoked.note.trim() {
            "" => None,
            note => Some(i18n::t("revocation.reason").replace("{note}", note)),
        },
        was: match (revoked.undone, revoked.choice) {
            (false, Some(Choice::Keep)) => Some("revocation.was_keep"),
            (false, Some(Choice::Wait)) => Some("revocation.was_wait"),
            _ => None,
        }
        .map(|answer| i18n::t("revocation.was").replace("{answer}", &i18n::t(answer))),
        stopped: i18n::t(match (revoked.undone, revoked.choice) {
            (false, Some(Choice::Keep)) => "revocation.kept",
            _ => "revocation.stopped",
        }),
        runs_in: i18n::t("revocation.runs_in")
            .replace("{places}", &places_named(&shown.runs_in, names)),
        needed_by: (!shown.needed_by.is_empty()).then(|| {
            i18n::t("revocation.needed_by").replace("{modules}", &shown.needed_by.join(", "))
        }),
        keep: i18n::t("revocation.keep"),
        remove: i18n::t("revocation.remove"),
        wait: i18n::t("revocation.wait"),
        roll_back: shown
            .roll_back
            .as_ref()
            .map(|to| i18n::t("revocation.roll_back").replace("{to}", &to.version)),
        caveat: shown
            .roll_back
            .as_ref()
            .map(|_| i18n::t("revocation.caveat")),
    }
}

/// Draw the question. `Some(Some(answer))`: the user chose; `Some(None)`:
/// they closed it without choosing — the module stays off, and they are
/// asked again later; `None` while it is open. Leaving it off is the
/// filled button, and the one Enter presses.
#[doc(hidden)]
pub fn revocation_dialog(
    ctx: &egui::Context,
    open: bool,
    asking: Option<&RevocationAsking>,
    bounds: Option<egui::Rect>,
) -> Option<Option<Answer>> {
    let mut answer = None;
    let opts = ui::OverlayOpts {
        width: 560.0,
        max_height: 520.0,
        title: asking.map(|a| a.title.clone()),
        close: true,
        bounds,
        ..Default::default()
    };
    let out = ui::overlay(ctx, egui::Id::new("limen_revocation"), open, &opts, |ui| {
        let Some(asking) = asking else {
            return;
        };
        ui.label(egui::RichText::new(&asking.lead).strong());
        if let Some(reason) = &asking.reason {
            ui.add_space(10.0);
            egui::Frame::none()
                .fill(ui::color::BG_WIDGET)
                .stroke(egui::Stroke::new(1.0_f32, ui::color::BORDER))
                .inner_margin(egui::Margin::symmetric(12.0, 8.0))
                .show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.label(reason);
                });
        }
        ui.add_space(10.0);
        ui.label(&asking.stopped);
        if let Some(was) = &asking.was {
            ui.add_space(6.0);
            ui.label(egui::RichText::new(was).strong());
        }
        ui.add_space(6.0);
        ui.label(egui::RichText::new(&asking.runs_in).color(ui::color::TEXT_MUTED));
        if let Some(needed_by) = &asking.needed_by {
            ui.add_space(6.0);
            ui.label(egui::RichText::new(needed_by).color(ui::color::WARNING));
        }
        if let Some(caveat) = &asking.caveat {
            ui.add_space(6.0);
            ui.label(egui::RichText::new(caveat).color(ui::color::TEXT_MUTED));
        }
        ui.add_space(14.0);
        let wide = egui::vec2(ui.available_width(), 0.0);
        // Leaving it off first, filled: what it is already.
        if ui::primary_button(ui, &asking.wait, wide).clicked() {
            answer = Some(Answer::Wait);
        }
        ui.add_space(4.0);
        if let Some(roll_back) = &asking.roll_back
            && ui::outline_button(ui, roll_back, wide).clicked()
        {
            answer = Some(Answer::RollBack);
        }
        ui.add_space(4.0);
        if ui::outline_button(ui, &asking.remove, wide).clicked() {
            answer = Some(Answer::Remove);
        }
        ui.add_space(4.0);
        if ui::outline_button(ui, &asking.keep, wide).clicked() {
            answer = Some(Answer::Keep);
        }
        if answer.is_none() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
            answer = Some(Answer::Wait);
        }
    });
    // Only a live window can be answered; a closing one is an animation.
    if !open {
        return None;
    }
    match answer {
        Some(answer) => Some(Some(answer)),
        None if out.back || out.close => Some(None),
        None => None,
    }
}

impl LimenApp {
    /// A workspace as the user knows it: by the name the website last
    /// gave, else as the settings have the current one, else by its id.
    fn workspace_name(&self, id: &str) -> String {
        if let Some(listed) = self.workspaces.iter().find(|w| w.id == id) {
            return listed.name.clone();
        }
        match &self.workspace {
            Some(current) if current.id == id => current.name.clone(),
            _ => id.to_string(),
        }
    }

    /// The worker told what is revoked: kept, to be asked about.
    pub(crate) fn revoked_now(&mut self, shown: Vec<RevokedShown>) {
        // What was put off is asked again when it is told anew.
        self.revocation_later.clear();
        self.revoked = shown;
    }

    /// What a module's card says of it beside its name, by what each
    /// goes by: the mark, and why. A version that was revoked, kept or
    /// not; else one that runs and is not updated, because the user's
    /// access to it ended.
    pub(crate) fn card_marks(&self) -> HashMap<String, (String, String)> {
        let mut marks: HashMap<String, (String, String)> = self
            .not_updated
            .iter()
            .map(|(module, why)| (module.clone(), not_updated_said(*why)))
            .collect();
        let revoked = self.revoked.iter().filter(|shown| shown.here);
        marks.extend(revoked.map(|shown| {
            (
                shown.revoked.module.clone(),
                (i18n::t("module.revoked"), shown.revoked.why()),
            )
        }));
        marks
    }

    /// Ask about the revoked version of `module` again: it was kept, or
    /// left off, and the user wants another answer. Whether there was
    /// such a version to ask about.
    pub(crate) fn answer_again(&mut self, module: &str) -> bool {
        let Some(shown) = self
            .revoked
            .iter()
            .find(|shown| shown.revoked.module == module && revocation_reopens(shown))
            .cloned()
        else {
            return false;
        };
        let names = |id: &str| self.workspace_name(id);
        let asking = revocation_asking(&shown, &names);
        self.revocation = Some((shown, asking));
        self.revocation_open = true;
        true
    }

    fn answer_revoked(&mut self, shown: &RevokedShown, answer: Answer) {
        let revoked = &shown.revoked;
        self.revocation_later
            .insert((revoked.module.clone(), revoked.version.clone()));
        self.push_log(format!(
            "[modules] {} {}, revoked: {answer:?}",
            revoked.module, revoked.version
        ));
        self.worker.send(Command::AnswerRevoked {
            module: revoked.module.clone(),
            version: revoked.version.clone(),
            answer,
        });
    }

    /// Draw the question about a revoked version, one at a time, and the
    /// offer to finish a roll back where Limen works now. Called every
    /// frame, so that they can fade out.
    pub(crate) fn revocation_frame(&mut self, ctx: &egui::Context) {
        // The cards that offer to change an answer, for the next frame;
        // and the one whose button was pressed in this one.
        set_answerable(
            ctx,
            self.revoked
                .iter()
                .filter(|shown| revocation_reopens(shown))
                .map(|shown| shown.revoked.module.clone())
                .collect(),
        );
        // And the cards that offer to fetch a module again.
        set_repairable(ctx, self.altered.clone());
        if let Some(module) = take_ask_again(ctx)
            && !self.revocation_open
        {
            self.answer_again(&module);
        }
        let put_off = |this: &Self, shown: &RevokedShown| {
            this.revocation_later
                .contains(&(shown.revoked.module.clone(), shown.revoked.version.clone()))
        };
        // The next thing to say, when nothing is being said.
        if !self.revocation_open
            && self.pending_roll_back.is_none()
            && self.pending_turn_on.is_none()
        {
            let next = self
                .revoked
                .iter()
                .filter(|shown| !put_off(self, shown))
                .find_map(|shown| Some((revocation_needs(shown)?, shown.clone())));
            match next {
                Some((RevocationNeeds::Answer, shown)) => {
                    let names = |id: &str| self.workspace_name(id);
                    let asking = revocation_asking(&shown, &names);
                    self.revocation = Some((shown, asking));
                    self.revocation_open = true;
                }
                Some((RevocationNeeds::RollBackHere, shown)) => {
                    let to = shown.roll_back.as_ref().map(|to| to.version.clone());
                    let fill = |key: &str| {
                        i18n::t(key)
                            .replace("{module}", &shown.revoked.module)
                            .replace("{version}", &shown.revoked.version)
                            .replace("{to}", to.as_deref().unwrap_or_default())
                    };
                    self.roll_back_asked = (
                        fill("revocation.offer_title"),
                        format!(
                            "{} {}",
                            fill("revocation.offer_text"),
                            i18n::t("revocation.caveat")
                        ),
                        fill("revocation.roll_back"),
                    );
                    self.pending_roll_back = Some(shown);
                }
                Some((RevocationNeeds::TurnOn, shown)) => {
                    let fill = |key: &str| {
                        i18n::t(key)
                            .replace("{module}", &shown.revoked.module)
                            .replace("{version}", &shown.revoked.version)
                    };
                    self.turn_on_asked = (
                        fill("revocation.undone_title"),
                        fill("revocation.undone_text"),
                    );
                    self.pending_turn_on = Some(shown);
                }
                None => {}
            }
        }
        let asking = self.revocation.as_ref().map(|(_, asking)| asking);
        let answer = revocation_dialog(ctx, self.revocation_open, asking, self.content_rect);
        if let Some(answer) = answer {
            self.revocation_open = false;
            if let Some((shown, _)) = self.revocation.clone() {
                match answer {
                    Some(answer) => self.answer_revoked(&shown, answer),
                    // Closed: it stays off, and is asked about again.
                    None => {
                        self.revocation_later
                            .insert((shown.revoked.module.clone(), shown.revoked.version.clone()));
                    }
                }
            }
        }
        let answer = ui::confirm_dialog(
            ctx,
            "roll_back_here",
            self.pending_roll_back.is_some(),
            &self.roll_back_asked.0,
            Some(&self.roll_back_asked.1),
            &self.roll_back_asked.2,
            &i18n::t("confirm.cancel"),
            self.content_rect,
        );
        if let Some(yes) = answer
            && let Some(shown) = self.pending_roll_back.take()
        {
            match yes {
                true => self.answer_revoked(&shown, Answer::RollBack),
                false => {
                    self.revocation_later
                        .insert((shown.revoked.module.clone(), shown.revoked.version.clone()));
                }
            }
        }
        // No longer revoked, and turned off by the user: offered again.
        let answer = ui::confirm_dialog(
            ctx,
            "turn_on_again",
            self.pending_turn_on.is_some(),
            &self.turn_on_asked.0,
            Some(&self.turn_on_asked.1),
            &i18n::t("revocation.undone_yes"),
            &i18n::t("confirm.cancel"),
            self.content_rect,
        );
        if let Some(yes) = answer
            && let Some(shown) = self.pending_turn_on.take()
        {
            match yes {
                // "Keep" of one that is no longer revoked turns it on.
                true => self.answer_revoked(&shown, Answer::Keep),
                false => {
                    self.revocation_later
                        .insert((shown.revoked.module.clone(), shown.revoked.version.clone()));
                }
            }
        }
    }
}
