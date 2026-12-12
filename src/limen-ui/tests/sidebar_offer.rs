//! A sidebar entry that needs an optional capability.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use eframe::egui;
use limen_ui::*;
use serde_json::json;

fn view() -> View {
    serde_json::from_value(json!({
        "title": "WS-017",
        "widgets": [
            {"kind": "sidebar", "id": "panel.sections", "selected": "overview",
             "action": {"capability": "crowdstrike.panel", "method": "section"},
             "args": {"id": "aaa"},
             "items": [
                 {"key": "overview", "text": "Overview"},
                 {"key": "report", "text": "Report", "needs": ["report.build"]}
             ],
             "body": [{"kind": "label", "text": "body"}]}
        ]
    }))
    .expect("the screen parses")
}

/// Draw until settled, then press `text`: its colour at rest, and what the
/// press asked for.
fn pick(met: &[&str], text: &str) -> (egui::Color32, Invoke) {
    let ctx = egui::Context::default();
    apply_theme(&ctx);
    set_met_capabilities(&ctx, Some(Arc::new(met.iter().map(|s| s.to_string()).collect::<HashSet<_>>())));
    let view = view();
    let mut inputs = HashMap::new();
    let mut time = 0.0;
    let mut frame = |events: Vec<egui::Event>| {
        time += 1.0 / 60.0;
        let mut clicked = None;
        let out = ctx.run(
            egui::RawInput {
                time: Some(time),
                screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1000.0, 700.0))),
                events,
                ..Default::default()
            },
            |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| {
                    clicked = render_view(ui, &view, &mut inputs, None, 0.0);
                });
            },
        );
        let mut found = None;
        for c in &out.shapes {
            if let egui::Shape::Text(t) = &c.shape
                && t.galley.text() == text
            {
                let color =
                    t.galley.job.sections.first().map_or(t.fallback_color, |s| s.format.color);
                found = Some((t.pos, color));
            }
        }
        (found, clicked)
    };
    let mut seen = None;
    for _ in 0..60 {
        seen = frame(vec![]).0;
    }
    let (pos, color) = seen.expect("the entry is drawn");
    let at = pos + egui::vec2(4.0, 6.0);
    let mut asked = None;
    for pressed in [true, false] {
        let (_, invoke) = frame(vec![
            egui::Event::PointerMoved(at),
            egui::Event::PointerButton {
                pos: at,
                button: egui::PointerButton::Primary,
                pressed,
                modifiers: Default::default(),
            },
        ]);
        asked = asked.or(invoke);
    }
    (color, asked.expect("the press reached the entry"))
}

fn greenish(c: egui::Color32) -> bool {
    c.g() > c.r() && c.g() > c.b()
}

/// Without its module the entry is green, and picking it says what is missing
/// — which is what makes the host offer the module instead of calling.
#[test]
fn an_entry_without_its_module_is_an_offer() {
    let (color, invoke) = pick(&["crowdstrike.panel"], "Report");
    assert!(greenish(color), "marked: {color:?}");
    assert_eq!(invoke.args.get("key"), Some(&json!("report")));
    assert_eq!(invoke.needs, vec!["report.build".to_string()]);

    let (color, invoke) = pick(&["crowdstrike.panel"], "Overview");
    assert!(!greenish(color), "an entry that needs nothing is not: {color:?}");
    assert!(invoke.needs.is_empty());
}

/// With it, an entry like the others.
#[test]
fn an_entry_with_its_module_is_an_ordinary_one() {
    let (color, invoke) = pick(&["crowdstrike.panel", "report.build"], "Report");
    assert!(!greenish(color), "not marked: {color:?}");
    assert!(invoke.needs.is_empty());
}
