//! A button that needs an optional capability.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use eframe::egui;
use limen_ui::*;
use serde_json::json;

fn view() -> View {
    serde_json::from_value(json!({
        "title": "Scan",
        "widgets": [
            {"kind": "button", "text": "Make Report",
             "action": {"capability": "sysinfo.local", "method": "report"},
             "needs": ["report.build"]},
            {"kind": "button", "text": "Scan",
             "action": {"capability": "sysinfo.local", "method": "scan"}}
        ]
    }))
    .expect("the view parses")
}

struct Screen {
    ctx: egui::Context,
    time: f64,
}

impl Screen {
    /// `met`: what the host says is loaded; `None`, that it said nothing.
    fn new(met: Option<&[&str]>) -> Self {
        let ctx = egui::Context::default();
        apply_theme(&ctx);
        let met = met.map(|m| Arc::new(m.iter().map(|s| s.to_string()).collect::<HashSet<_>>()));
        set_met_capabilities(&ctx, met);
        Self { ctx, time: 0.0 }
    }

    /// One frame: where each text was painted and in what colour, and what
    /// was pressed.
    fn frame(&mut self, events: Vec<egui::Event>) -> (Vec<(String, egui::Pos2, egui::Color32)>, Option<Invoke>) {
        self.time += 1.0 / 60.0;
        let view = view();
        let mut inputs = HashMap::new();
        let mut clicked = None;
        let out = self.ctx.run(
            egui::RawInput {
                time: Some(self.time),
                screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(800.0, 600.0))),
                events,
                ..Default::default()
            },
            |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| {
                    clicked = render_view(ui, &view, &mut inputs, None, 0.0);
                });
            },
        );
        let mut drawn = Vec::new();
        for c in &out.shapes {
            if let egui::Shape::Text(t) = &c.shape {
                let color =
                    t.galley.job.sections.first().map_or(t.fallback_color, |s| s.format.color);
                drawn.push((t.galley.text().to_string(), t.pos, color));
            }
        }
        (drawn, clicked)
    }

    fn settle(&mut self) -> Vec<(String, egui::Pos2, egui::Color32)> {
        let mut last = Vec::new();
        for _ in 0..30 {
            last = self.frame(vec![]).0;
        }
        last
    }

    fn click(&mut self, text: &str) -> Invoke {
        let drawn = self.settle();
        let at = drawn.iter().find(|d| d.0 == text).expect("the button is drawn").1
            + egui::vec2(4.0, 6.0);
        let mut asked = None;
        for pressed in [true, false] {
            let (_, invoke) = self.frame(vec![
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
        asked.expect("the press reached the button")
    }
}

/// How green a colour is: the offer's tint, against the amber of the rest.
fn greenish(c: egui::Color32) -> bool {
    c.g() > c.r() && c.g() > c.b()
}

/// The field is new. A button written before it existed needs nothing.
#[test]
fn a_button_without_needs_needs_nothing() {
    match &view().widgets[1] {
        Widget::Button { needs, .. } => assert!(needs.is_empty()),
        other => panic!("expected a button, got {other:?}"),
    }
}

/// The button stays on screen without its module, drawn as an offer — and a
/// press says what was missing, so the host can offer it instead of calling.
#[test]
fn without_its_module_the_button_is_an_offer_and_a_press_says_what_is_missing() {
    let mut s = Screen::new(Some(&["sysinfo.local"]));
    let drawn = s.settle();
    let report = drawn.iter().find(|d| d.0 == "MAKE REPORT").expect("still drawn");
    let scan = drawn.iter().find(|d| d.0 == "SCAN").expect("drawn");
    assert!(greenish(report.2), "marked: {:?}", report.2);
    assert!(!greenish(scan.2), "the button beside it is not: {:?}", scan.2);

    let invoke = s.click("MAKE REPORT");
    assert_eq!(invoke.action.method, "report");
    assert_eq!(invoke.needs, vec!["report.build".to_string()]);
    assert!(s.click("SCAN").needs.is_empty());
}

/// With the module loaded it is a button like any other.
#[test]
fn with_its_module_the_button_is_an_ordinary_one() {
    let mut s = Screen::new(Some(&["sysinfo.local", "report.build"]));
    let drawn = s.settle();
    let report = drawn.iter().find(|d| d.0 == "MAKE REPORT").expect("drawn");
    assert!(!greenish(report.2), "not marked: {:?}", report.2);
    assert!(s.click("MAKE REPORT").needs.is_empty());
}

/// Nothing said about what is loaded — a preview, a test — marks nothing:
/// a button is not called unusable on no information.
#[test]
fn a_host_that_said_nothing_marks_nothing() {
    let mut s = Screen::new(None);
    assert!(s.click("MAKE REPORT").needs.is_empty());
}
