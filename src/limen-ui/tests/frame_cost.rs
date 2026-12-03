//! What a frame costs, measured rather than guessed.
//!
//! `cargo test -p limen-ui --release --test frame_cost -- --ignored --nocapture`
//!
//! Each screen is drawn until it has settled, and then timed standing still:
//! the frames an idle pointer moving over it costs, which is most frames.

use std::time::Instant;

use eframe::egui;
use limen_ui as ui;

fn view(widgets: &str) -> ui::View {
    serde_json::from_str(&format!(r#"{{"title":"T","widgets":[{widgets}]}}"#)).expect("a view")
}

/// A table of `rows` rows, with a menu and ids, as a module's results are.
fn table(rows: usize) -> String {
    let body: Vec<String> = (0..rows)
        .map(|i| format!(r#"["host-{i:05}","Windows 11 Pro 23H2","Latitude 5440","SN{i:08}","16 GB","C:\\Program Files\\Vendor\\Product {i}"]"#))
        .collect();
    let ids: Vec<String> = (0..rows).map(|i| format!(r#""r{i}""#)).collect();
    format!(
        r#"{{"kind":"table","columns":["Host","OS","Model","Serial","Memory","Location"],"rows":[{}],"row_ids":[{}],"menu":[{{"label":"Open","action":{{"capability":"c","method":"m"}}}}],"on_activate":{{"action":{{"capability":"c","method":"m"}},"open_in_tab":true}}}}"#,
        body.join(","),
        ids.join(",")
    )
}

/// The same rows with nothing to click: a module's read-only listing.
fn plain(rows: usize) -> String {
    let body: Vec<String> = (0..rows)
        .map(|i| format!(r#"["host-{i:05}","Windows 11 Pro 23H2","Latitude 5440","SN{i:08}"]"#))
        .collect();
    format!(r#"{{"kind":"table","columns":["Host","OS","Model","Serial"],"rows":[{}]}}"#, body.join(","))
}

fn form() -> String {
    let mut w = vec![
        r#"{"kind":"label","style":"heading","text":"Fleet system info"}"#.to_string(),
        r#"{"kind":"label","style":"weak","text":"What each host actually is, read over RTR."}"#.to_string(),
        r#"{"kind":"select","id":"kind","label":"What","options":["One","Two","Three"],"default":"One"}"#.to_string(),
        r#"{"kind":"text","id":"q","label":"Search","placeholder":"serial, model"}"#.to_string(),
        r#"{"kind":"row","children":[{"kind":"button","text":"Fetch hosts","style":"primary","action":{"capability":"c","method":"a"}},{"kind":"button","text":"Scan all","action":{"capability":"c","method":"b"}},{"kind":"button","text":"Stop","action":{"capability":"c","method":"d"}}]}"#.to_string(),
        r#"{"kind":"separator"}"#.to_string(),
    ];
    for i in 0..40 {
        w.push(format!(r#"{{"kind":"row","children":[{{"kind":"checkbox","id":"sel_{i}","label":"WS-{i:03}"}},{{"kind":"step","label":"done","state":"done"}}]}}"#));
        w.push(format!(r#"{{"kind":"label","style":"weak","text":"      Windows 11 · SN {i:06} · tag"}}"#));
    }
    w.join(",")
}

struct Timed {
    run_ms: f64,
    tess_ms: f64,
    shapes: usize,
}

/// Settle `v`, then time `frames` more of it with the pointer moving over it.
fn time(v: &ui::View, frames: usize) -> Timed {
    let ctx = egui::Context::default();
    ui::apply_theme(&ctx);
    let mut inputs = std::collections::HashMap::new();
    let mut t = 0.0;
    let mut frame = |ctx: &egui::Context, t: f64, events: Vec<egui::Event>| {
        let input = egui::RawInput {
            time: Some(t),
            screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1400.0, 900.0))),
            events,
            ..Default::default()
        };
        ctx.run(input, |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                egui::ScrollArea::vertical().show(ui, |ui| {
                    ui::render_view(ui, v, &mut inputs, None, 0.0);
                });
            });
        })
    };
    for _ in 0..30 {
        t += 1.0 / 60.0;
        frame(&ctx, t, vec![]);
    }
    let (mut run, mut tess, mut shapes) = (0.0, 0.0, 0);
    for i in 0..frames {
        t += 1.0 / 60.0;
        let at = egui::pos2(200.0 + (i % 50) as f32 * 4.0, 300.0 + (i % 30) as f32 * 6.0);
        let started = Instant::now();
        let out = frame(&ctx, t, vec![egui::Event::PointerMoved(at)]);
        run += started.elapsed().as_secs_f64();
        shapes = out.shapes.len();
        let started = Instant::now();
        let _ = ctx.tessellate(out.shapes, out.pixels_per_point);
        tess += started.elapsed().as_secs_f64();
    }
    Timed { run_ms: run * 1000.0 / frames as f64, tess_ms: tess * 1000.0 / frames as f64, shapes }
}

#[test]
#[ignore = "a measurement, not a check; run with --release --ignored --nocapture"]
fn frame_cost() {
    for (name, v) in [
        ("form, 86 widgets", view(&form())),
        ("table, 100 rows", view(&table(100))),
        ("table, 2 000 rows", view(&table(2_000))),
        ("table, 20 000 rows", view(&table(20_000))),
        ("plain table, 100 rows", view(&plain(100))),
        ("plain table, 2 000 rows", view(&plain(2_000))),
        ("plain table, 20 000", view(&plain(20_000))),
        ("form + table 5 000", view(&format!("{},{}", form(), table(5_000)))),
    ] {
        let r = time(&v, 120);
        println!(
            "{name:24} layout {:7.3} ms   tessellate {:6.3} ms   total {:7.3} ms   ({} shapes)",
            r.run_ms,
            r.tess_ms,
            r.run_ms + r.tess_ms,
            r.shapes
        );
    }
}
