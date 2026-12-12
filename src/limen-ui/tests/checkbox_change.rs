//! A checkbox that tells the module when it is toggled.

use std::collections::HashMap;

use eframe::egui;
use limen_ui::*;
use serde_json::json;

fn view(on_change: bool) -> View {
    let mut boxed = json!({"kind": "checkbox", "id": "include.network", "label": "Network"});
    if on_change {
        boxed["on_change"] = json!({"capability": "panel", "method": "tick", "args": {"id": "h1"}});
    }
    serde_json::from_value(json!({"title": "t", "widgets": [boxed]})).expect("the view parses")
}

/// Press and release on the box; what was asked of the module, and the
/// field's value afterwards.
fn toggle_it(view: &View) -> (Option<Invoke>, String) {
    let ctx = egui::Context::default();
    apply_theme(&ctx);
    let mut inputs = HashMap::new();
    let mut time = 0.0;
    let mut frame = |events: Vec<egui::Event>, inputs: &mut HashMap<String, String>| {
        time += 1.0 / 60.0;
        let mut clicked = None;
        let mut at = None;
        let out = ctx.run(
            egui::RawInput {
                time: Some(time),
                screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(800.0, 600.0))),
                events,
                ..Default::default()
            },
            |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| {
                    clicked = render_view(ui, view, inputs, None, 0.0);
                });
            },
        );
        for c in &out.shapes {
            if let egui::Shape::Text(t) = &c.shape
                && t.galley.text() == "Network"
            {
                at = Some(t.pos);
            }
        }
        (clicked, at)
    };
    let mut label = None;
    for _ in 0..20 {
        label = frame(vec![], &mut inputs).1;
    }
    // The switch is what takes the click, and it sits to the left of its label.
    let at = label.expect("the box is drawn") + egui::vec2(-20.0, 6.0);
    let mut asked = None;
    for pressed in [true, false] {
        let (invoke, _) = frame(
            vec![
                egui::Event::PointerMoved(at),
                egui::Event::PointerButton {
                    pos: at,
                    button: egui::PointerButton::Primary,
                    pressed,
                    modifiers: Default::default(),
                },
            ],
            &mut inputs,
        );
        asked = asked.or(invoke);
    }
    (asked, inputs.get("include.network").cloned().unwrap_or_default())
}

/// The module is called the moment the box changes, and told what it now is —
/// under the box's id, beside the args the box carries.
#[test]
fn a_toggled_box_calls_the_module_with_its_new_state() {
    let (asked, value) = toggle_it(&view(true));
    assert_eq!(value, "true", "the click toggled it");
    let invoke = asked.expect("the module is told");
    assert_eq!(invoke.action.method, "tick");
    assert_eq!(invoke.args.get("include.network"), Some(&json!(true)));
    assert_eq!(invoke.args.get("id"), Some(&json!("h1")));
}

/// Every box written before this says nothing when toggled, as before.
#[test]
fn a_box_without_on_change_calls_nothing() {
    let (asked, value) = toggle_it(&view(false));
    assert_eq!(value, "true");
    assert!(asked.is_none());
}
