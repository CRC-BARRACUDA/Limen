//! A long table is drawn through a window — only the rows in sight — and must
//! be, to the eye, the table it would have been drawn whole.

use std::collections::HashMap;

use eframe::egui;
use limen_ui as ui;

fn view(widgets: &str) -> ui::View {
    serde_json::from_str(&format!(r#"{{"title":"T","widgets":[{widgets}]}}"#)).expect("a view")
}

fn plain(rows: usize) -> ui::View {
    let body: Vec<String> = (0..rows)
        .map(|i| format!(r#"["host-{i:05}","Windows 11 Pro","SN{i:08}"]"#))
        .collect();
    view(&format!(
        r#"{{"kind":"table","columns":["Host","OS","Serial"],"rows":[{}]}}"#,
        body.join(",")
    ))
}

fn clickable(rows: usize) -> ui::View {
    let body: Vec<String> = (0..rows)
        .map(|i| format!(r#"["host-{i:05}","Windows 11 Pro","SN{i:08}"]"#))
        .collect();
    let ids: Vec<String> = (0..rows).map(|i| format!(r#""r{i}""#)).collect();
    view(&format!(
        r#"{{"kind":"table","columns":["Host","OS","Serial"],"rows":[{}],"row_ids":[{}],"on_activate":{{"action":{{"capability":"c","method":"m"}},"open_in_tab":true}}}}"#,
        body.join(","),
        ids.join(",")
    ))
}

/// What one settled frame came to.
struct Seen {
    /// How tall everything in the scroll area is.
    height: f32,
    /// How wide.
    width: f32,
    /// Where each piece of text was painted, measured from the top of the
    /// content rather than of the screen, and whether a stripe lay behind it.
    text: HashMap<String, (egui::Pos2, bool)>,
}

fn walk(shape: &egui::Shape, text: &mut Vec<(String, egui::Pos2)>, bands: &mut Vec<egui::Rect>) {
    match shape {
        egui::Shape::Vec(all) => all.iter().for_each(|s| walk(s, text, bands)),
        egui::Shape::Text(t) => text.push((t.galley.text().to_string(), t.pos)),
        egui::Shape::Rect(r) if r.fill != egui::Color32::TRANSPARENT && r.rect.height() < 40.0 => {
            bands.push(r.rect)
        }
        _ => {}
    }
}

/// Draw `v` on a screen `screen_h` tall, scrolled down by `offset`, until it
/// has settled.
fn see(v: &ui::View, screen_h: f32, offset: f32) -> Seen {
    let ctx = egui::Context::default();
    ui::apply_theme(&ctx);
    let mut inputs = HashMap::new();
    let mut seen = None;
    for i in 0..40 {
        let input = egui::RawInput {
            time: Some(i as f64 / 10.0),
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(900.0, screen_h),
            )),
            ..Default::default()
        };
        let mut frame = None;
        let out = ctx.run(input, |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                let area = egui::ScrollArea::vertical()
                    .scroll_offset(egui::vec2(0.0, offset))
                    .show(ui, |ui| {
                        ui::render_view(ui, v, &mut inputs, None, 0.0);
                    });
                frame = Some((area.content_size, area.inner_rect.min, area.state.offset));
            });
        });
        let (size, origin, at) = frame.expect("a frame");
        let (mut text, mut bands) = (Vec::new(), Vec::new());
        for clipped in &out.shapes {
            walk(&clipped.shape, &mut text, &mut bands);
        }
        seen = Some(Seen {
            height: size.y,
            width: size.x,
            text: text
                .into_iter()
                .map(|(s, pos)| {
                    let striped = bands.iter().any(|b| b.contains(pos + egui::vec2(1.0, 4.0)));
                    (s, (egui::pos2(pos.x - origin.x + at.x, pos.y - origin.y + at.y), striped))
                })
                .collect(),
        });
    }
    seen.expect("frames")
}

fn same_table(make: fn(usize) -> ui::View, rows: usize, row_h: f32) {
    let v = make(rows);
    // Whole: a screen tall enough that every row is in sight.
    let whole = see(&v, rows as f32 * 40.0 + 400.0, 0.0);
    assert!(whole.text.len() >= rows * 2, "the whole table is drawn on a screen that shows it all");

    for at in [0usize, 1, 2, 3, 250, 251, rows / 2, rows - 30] {
        let offset = at as f32 * row_h;
        let part = see(&v, 600.0, offset);
        assert!(
            part.text.len() < 400,
            "only the rows in sight are drawn, not {} pieces of text",
            part.text.len()
        );
        assert!((part.height - whole.height).abs() < 0.5, "as tall as the whole: {} and {}", part.height, whole.height);
        assert!((part.width - whole.width).abs() < 0.5, "as wide as the whole: {} and {}", part.width, whole.width);
        let mut compared = 0;
        // The cells every row repeats say nothing about where a row is.
        for (words, (pos, striped)) in part.text.iter().filter(|(w, _)| w.starts_with("host-") || w.starts_with("SN")) {
            let (was, was_striped) = whole.text.get(words).unwrap_or_else(|| panic!("{words} is in the whole table"));
            assert!(
                (pos.x - was.x).abs() < 0.5 && (pos.y - was.y).abs() < 0.5,
                "{words} is where it would have been: {pos:?} and {was:?}"
            );
            assert_eq!(striped, was_striped, "{words} is striped as it would have been");
            compared += 1;
        }
        assert!(compared > 30, "a screenful was compared at row {at}, not {compared}");
        // And what is in sight is what belongs there.
        let middle = at + 5;
        assert!(part.text.contains_key(&format!("host-{middle:05}")), "row {middle} is in sight when scrolled to row {at}");
    }
}

#[test]
fn a_long_read_only_table_is_the_same_table_through_a_window() {
    let whole = see(&plain(1_000), 41_000.0, 0.0);
    let row_h = whole.text["host-00011"].0.y - whole.text["host-00010"].0.y;
    same_table(plain, 1_000, row_h);
    // Odd and even numbers of rows above the window stripe the same.
    same_table(plain, 777, row_h);
}

#[test]
fn a_long_clickable_table_is_the_same_table_through_a_window() {
    let whole = see(&clickable(1_000), 41_000.0, 0.0);
    let row_h = whole.text["host-00011"].0.y - whole.text["host-00010"].0.y;
    same_table(clickable, 1_000, row_h);
}

#[test]
fn a_short_table_is_drawn_whole() {
    for make in [plain as fn(usize) -> ui::View, clickable] {
        let seen = see(&make(40), 2_000.0, 0.0);
        for r in 0..40 {
            assert!(seen.text.contains_key(&format!("host-{r:05}")));
        }
    }
}

#[test]
fn a_cell_of_two_lines_keeps_a_long_table_whole() {
    // Rows of different heights cannot be placed by arithmetic, so the table
    // is laid out as it always was — every row, taller where it has to be.
    let mut body: Vec<String> = (0..200)
        .map(|i| format!(r#"["host-{i:05}","one line"]"#))
        .collect();
    body[150] = r#"["host-00150","two\nlines"]"#.to_string();
    let v = view(&format!(r#"{{"kind":"table","columns":["Host","Note"],"rows":[{}]}}"#, body.join(",")));
    let seen = see(&v, 9_000.0, 0.0);
    let step = |r: usize| seen.text[&format!("host-{:05}", r + 1)].0.y - seen.text[&format!("host-{r:05}")].0.y;
    assert!(step(150) > step(10) + 5.0, "the row of two lines is taller: {} and {}", step(150), step(10));
    assert!((step(160) - step(10)).abs() < 0.5);
}

#[test]
fn a_row_far_down_a_long_table_can_still_be_double_clicked() {
    let v = clickable(1_000);
    let whole = see(&v, 41_000.0, 0.0);
    let row_h = whole.text["host-00011"].0.y - whole.text["host-00010"].0.y;
    let offset = 600.0 * row_h;

    let ctx = egui::Context::default();
    ui::apply_theme(&ctx);
    let mut inputs = HashMap::new();
    let mut got = None;
    let mut target = None;
    let press = |pos: egui::Pos2, pressed: bool| egui::Event::PointerButton {
        pos,
        button: egui::PointerButton::Primary,
        pressed,
        modifiers: Default::default(),
    };
    for i in 0..60 {
        let events = match (i, target) {
            (40, Some(p)) => vec![egui::Event::PointerMoved(p)],
            (42, Some(p)) => vec![press(p, true)],
            (43, Some(p)) => vec![press(p, false)],
            (44, Some(p)) => vec![press(p, true)],
            (45, Some(p)) => vec![press(p, false)],
            _ => vec![],
        };
        let input = egui::RawInput {
            time: Some(4.0 + i as f64 / 50.0),
            screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(900.0, 600.0))),
            events,
            ..Default::default()
        };
        let out = ctx.run(input, |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                egui::ScrollArea::vertical().scroll_offset(egui::vec2(0.0, offset)).show(ui, |ui| {
                    if let Some(invoke) = ui::render_view(ui, &v, &mut inputs, None, 0.0) {
                        got = Some(invoke);
                    }
                });
            });
        });
        if target.is_none() && i > 30 {
            let (mut text, mut bands) = (Vec::new(), Vec::new());
            for clipped in &out.shapes {
                walk(&clipped.shape, &mut text, &mut bands);
            }
            target = text.iter().find(|(s, _)| s == "host-00605").map(|(_, p)| *p + egui::vec2(20.0, 6.0));
        }
    }
    let invoke = got.expect("the double click reached the row");
    assert_eq!(invoke.args.get("id").and_then(|v| v.as_str()), Some("r605"));
}
