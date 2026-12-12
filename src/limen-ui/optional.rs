//! Which optional capabilities are there to be used.
//!
//! A button can say it needs a capability its module does not require — a
//! report builder, a lookup service. Whether one is loaded is the host's
//! knowledge, not the view's: the view is a description the module sent some
//! time ago, and the answer changes when the user installs a module. So the
//! host says what is met before it draws a view, and the button asks here.

use std::collections::HashSet;
use std::sync::Arc;

use eframe::egui;

fn met_id() -> egui::Id {
    egui::Id::new("limen-optional-met")
}

/// Say which capabilities the view about to be drawn may count on. `None`:
/// nothing is known, and no button is marked — a preview, a test.
pub fn set_met_capabilities(ctx: &egui::Context, met: Option<Arc<HashSet<String>>>) {
    ctx.data_mut(|d| match met {
        Some(met) => d.insert_temp(met_id(), met),
        None => d.remove::<Arc<HashSet<String>>>(met_id()),
    });
}

/// The capabilities among `needs` that are not there. Empty: the button works.
pub fn unmet<'a>(ctx: &egui::Context, needs: &'a [String]) -> Vec<&'a String> {
    if needs.is_empty() {
        return Vec::new();
    }
    let Some(met) = ctx.data(|d| d.get_temp::<Arc<HashSet<String>>>(met_id())) else {
        return Vec::new();
    };
    needs.iter().filter(|c| !met.contains(*c)).collect()
}
