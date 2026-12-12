//! Columns whose width somebody chose.
use eframe::egui;

use limen_ui::*;

fn cols(names: &[&str]) -> Vec<String> {
    names.iter().map(|s| s.to_string()).collect()
}

/// A dragged width is kept for the column it was given to, by the table's
/// columns — and a column nobody touched has none.
#[test]
fn a_dragged_width_is_kept_by_the_columns() {
    let ctx = egui::Context::default();
    let a = cols(&["Rule", "Direction", "Action"]);
    let other = cols(&["Rule", "Direction"]);

    assert!(dragged_widths(&ctx, &a).is_empty(), "nothing dragged yet");
    set_column_width(&ctx, &a, 1, Some(120.0));
    assert_eq!(dragged_widths(&ctx, &a), vec![None, Some(120.0)]);
    assert!(
        dragged_widths(&ctx, &other).is_empty(),
        "a table of other columns took the width"
    );
}

/// A column cannot be dragged away to nothing, and can be given back the
/// width of its contents.
#[test]
fn a_column_keeps_enough_to_take_hold_of_and_can_be_reset() {
    let ctx = egui::Context::default();
    let a = cols(&["Rule", "Direction"]);

    set_column_width(&ctx, &a, 0, Some(-50.0));
    assert_eq!(dragged_widths(&ctx, &a), vec![Some(MIN_COLUMN_WIDTH)]);
    set_column_width(&ctx, &a, 0, None);
    assert_eq!(dragged_widths(&ctx, &a), vec![None]);
}

/// Where the text `what` was painted, from the left.
fn left_of(shapes: &[egui::epaint::ClippedShape], what: &str) -> Option<f32> {
    fn find(shape: &egui::Shape, what: &str) -> Option<f32> {
        match shape {
            egui::Shape::Text(t) if t.galley.text() == what => Some(t.pos.x),
            egui::Shape::Vec(all) => all.iter().find_map(|s| find(s, what)),
            _ => None,
        }
    }
    shapes.iter().find_map(|c| find(&c.shape, what))
}

/// Narrowing a column brings the one after it closer: in both kinds of table,
/// the read-only grid and the one with rows to click.
#[test]
fn a_narrowed_column_brings_the_next_one_closer() {
    let columns = cols(&["Rule", "Direction"]);
    let rows = vec![
        vec![
            "a very long rule name that goes on and on and on and on".to_string(),
            "inward".to_string(),
        ],
        vec!["short".to_string(), "outward".to_string()],
    ];
    let ids = vec!["0".to_string(), "1".to_string()];
    let act = RowAction {
        action: Action {
            capability: "x".into(),
            method: "y".into(),
        },
        open_in_tab: false,
    };

    for interactive in [false, true] {
        let second_column = |narrow: bool| {
            let ctx = egui::Context::default();
            if narrow {
                set_column_width(&ctx, &columns, 0, Some(40.0));
            }
            let mut at = None;
            // A few frames: a grid lays out by what it measured the frame
            // before, and rows fade in.
            for _ in 0..4 {
                let out = ctx.run(Default::default(), |ctx| {
                    egui::CentralPanel::default().show(ctx, |ui| {
                        let mut clicked = None;
                        render_table(
                            ui,
                            &columns,
                            &rows,
                            &ids,
                            &[],
                            &[],
                            interactive.then_some(&act),
                            &[],
                            &mut clicked,
                        );
                    });
                });
                at = left_of(&out.shapes, "inward");
            }
            at.expect("the second column was not painted")
        };
        let whole = second_column(false);
        let narrowed = second_column(true);
        assert!(
            narrowed < whole - 100.0,
            "interactive={interactive}: the second column stayed at {narrowed}, was {whole}"
        );
    }
}
