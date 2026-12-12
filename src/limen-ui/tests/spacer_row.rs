//! A row whose tail is pushed to the right edge by a spacer.

use std::collections::HashMap;

use eframe::egui;
use limen_ui::*;
use serde_json::json;

fn row(name: &str) -> serde_json::Value {
    json!({"kind": "row", "children": [
        {"kind": "label", "text": name},
        {"kind": "spacer"},
        {"kind": "button", "text": format!("scan {name}"),
         "action": {"capability": "c", "method": "m"}}
    ]})
}

/// Where each text was painted, in a window with a great deal of height to
/// spare below the rows.
fn painted() -> HashMap<String, egui::Pos2> {
    let view: View =
        serde_json::from_value(json!({"title": "t", "widgets": [row("first"), row("second")]}))
            .expect("the view parses");
    let ctx = egui::Context::default();
    apply_theme(&ctx);
    let mut inputs = HashMap::new();
    let mut at = HashMap::new();
    for _ in 0..20 {
        let out = ctx.run(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(900.0, 2000.0))),
                ..Default::default()
            },
            |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| {
                    render_view(ui, &view, &mut inputs, None, 0.0);
                });
            },
        );
        at.clear();
        for c in &out.shapes {
            if let egui::Shape::Text(t) = &c.shape {
                at.insert(t.galley.text().to_string(), t.pos);
            }
        }
    }
    at
}

/// The row is as tall as what is in it. It used to take all the height below
/// it — a screenful in a pop-up — and centre its button in that.
#[test]
fn a_row_with_a_spacer_is_no_taller_than_its_contents() {
    let at = painted();
    let (first, second) = (at["first"], at["second"]);
    assert!(
        second.y - first.y < 60.0,
        "the second row starts {} below the first",
        second.y - first.y
    );
    let button = at["SCAN FIRST"];
    assert!((button.y - first.y).abs() < 20.0, "the button is on its row: {button:?} / {first:?}");
    assert!(button.x > 600.0, "and at the right edge: {button:?}");
}
