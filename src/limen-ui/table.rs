//! Tables, plain and interactive.

use crate::*;

/// When this table's entrance started, and how far row `r` is into it.
///
/// The clock lives in egui memory keyed by the table's shape, so a table whose
/// row count changes (results arriving, a page turned) is a *new* id and
/// restarts — while a view that merely refreshes in place, like a progress list
/// ticking through its steps, keeps its clock and does not re-animate.
///
/// The stagger index is capped: a 500-row table staggered per row would take
/// half a minute to finish appearing. Past the cap every remaining row shares
/// the last slot, so it reads as a cascade without ever outstaying it.
pub fn row_reveal(ui: &mut egui::Ui, cols: &[String], nrows: usize, r: usize) -> f32 {
    const CAP: usize = 18;
    // Keyed by *where* this table is as well as what shape it is. Shape alone
    // made two same-shaped tables in one view — a sysinfo page's "System" and
    // "Operating system", both seven rows of two columns — share one id, and
    // egui reports that as an ID clash across the screen. `auto_id_with` adds the
    // widget's position in the sequence, which is stable frame to frame, so a
    // table still keeps its clock across refreshes and still restarts when its
    // shape changes.
    let id = ui.auto_id_with(("tablereveal", cols.len(), cols.first().cloned(), nrows));
    let now = ui.input(|i| i.time);
    // When this table's shape was first seen...
    let shape = ui.data_mut(|d| *d.get_temp_mut_or_insert_with(id, || now));
    // ...and when the view around it last began an entrance. The later of the
    // two wins, so the table replays both when its contents change *and* when
    // you switch back to a tab that was already open — but sits still while a
    // view merely refreshes in place.
    let view = ui
        .data(|d| d.get_temp::<f64>(view_reveal_id()))
        .unwrap_or(0.0);
    reveal_t(ui, r.min(CAP), shape.max(view), now, 0.010, 0.14)
}


/// How far row `r` is into the table's own staggered entrance, counted from
/// `shown`.
///
/// The interactive table keeps that clock itself (see [`rows`]) so that an
/// edited table does not replay: it restarts the entrance when it is replaced
/// wholesale and leaves it alone when one row has come or gone.
fn cascade(ui: &mut egui::Ui, shown: f64, r: usize) -> f32 {
    const CAP: usize = 18;
    let now = ui.input(|i| i.time);
    // The later of the table's clock and the view's, so switching back to a tab
    // that was already open still plays an entrance.
    let view = ui
        .data(|d| d.get_temp::<f64>(view_reveal_id()))
        .unwrap_or(0.0);
    reveal_t(ui, r.min(CAP), shown.max(view), now, 0.010, 0.14)
}

/// Where a set of tables sharing one column layout keeps its horizontal scroll.
///
/// Every table is its own `ScrollArea`, so a screen split into one table per
/// section gets a scrollbar each — and scrolling one to reach its last column
/// used to leave the others showing their first, with identical headers no
/// longer above one another. Tables with the same columns are the same table as
/// far as a reader is concerned, so they share an offset and move together.
pub fn hscroll_key(columns: &[String]) -> egui::Id {
    egui::Id::new(("limen_table_hscroll", columns.join("\u{1}")))
}

/// The shared offset, and whether this table should be moved to it.
///
/// Only when somebody *else* moved it. Setting the offset on every frame
/// overrides the position each frame before the drag is applied, so the scroll
/// fights the hand holding it and stops short of the end — a table you cannot
/// scroll to the last column of, which is worse than one that scrolls alone.
fn shared_hscroll(ui: &egui::Ui, hkey: egui::Id, id: egui::Id) -> (f32, bool) {
    let shared: f32 = ui.data(|d| d.get_temp(hkey)).unwrap_or(0.0);
    // A table whose own rows already fit has nowhere to go. Handed somebody
    // else's offset it was shoved sideways anyway — out of its own box, over
    // whatever was beside it — and put back on the frame after, which read as
    // the short table twitching while the long one was being scrolled.
    //
    // What it could do last frame, rather than what it can do now: the answer
    // is only known after the area has been drawn.
    let could: bool = ui.data(|d| d.get_temp(id.with("hscroll_can"))).unwrap_or(true);
    // Where this table was left last frame. Absent on the first frame, when
    // there is nothing to catch up with. What is remembered is the shared value
    // this table last *tried*, not where it ended up: a table too narrow to
    // reach that place clamps to its own end, and comparing against the clamped
    // result would have it try — and fail — again on every frame.
    let tried: Option<f32> = ui.data(|d| d.get_temp(id.with("hscroll_tried")));
    let force = could && tried.is_some_and(|t| (shared - t).abs() > 0.5);
    (shared, force)
}

/// Remember where this table ended up, and tell its siblings **only** if the
/// user moved it.
///
/// The distinction is the whole of it. Tables on one screen share their columns
/// but not their widths, so a place one of them can reach is a place another
/// cannot: handed an offset past its own end, a table clamps to that end. If it
/// then reported the clamped value as the shared place, every wider table would
/// be dragged back to the narrowest one's limit — a table that scrolls, but
/// never all the way.
///
/// So a frame in which this table was *forced* says nothing: whatever it ended
/// up at is clamping, not intent. Only a table that moved on its own, from
/// where it was last frame, gets to say where everybody is.
pub fn keep_hscroll(
    ui: &egui::Ui,
    hkey: egui::Id,
    id: egui::Id,
    shared: f32,
    now: f32,
    can_scroll: bool,
    forced: bool,
) {
    let was = ui.data(|d| d.get_temp::<f32>(id.with("hscroll_at")));
    let moved = !forced && was.is_some_and(|w| (now - w).abs() > 0.5);
    ui.data_mut(|d| {
        d.insert_temp(id.with("hscroll_at"), now);
        // Whether there was anywhere to scroll to — read next frame, before
        // this table is moved to somebody else's place. See `shared_hscroll`.
        d.insert_temp(id.with("hscroll_can"), can_scroll);
        // What it last tried to reach — so a table that cannot get there does
        // not spend every frame trying again.
        d.insert_temp(id.with("hscroll_tried"), if moved { now } else { shared });
        if moved && can_scroll {
            d.insert_temp(hkey, now);
        }
    });
}

/// Where the widths somebody dragged a table's columns to are kept.
///
/// By the columns, like the horizontal place: the tables of one screen that
/// share their columns are one table to whoever reads them, and a column
/// widened in one is widened in all — and stays so when the table is filled
/// again, which a width kept by the table's rows would not.
fn column_widths_key(columns: &[String]) -> egui::Id {
    egui::Id::new(("limen_table_colwidths", columns.join("\u{1}")))
}

/// The narrowest a column can be dragged: enough left to take hold of again.
pub const MIN_COLUMN_WIDTH: f32 = 24.0;

/// The widths the columns of such a table were dragged to — `None` for a
/// column left as wide as its contents.
pub fn dragged_widths(ctx: &egui::Context, columns: &[String]) -> Vec<Option<f32>> {
    ctx.data(|d| d.get_temp::<std::sync::Arc<Vec<Option<f32>>>>(column_widths_key(columns)))
        .map(|kept| kept.as_ref().clone())
        .unwrap_or_default()
}

/// Make column `c` of every table with these columns `width` wide, or as wide
/// as its contents again with `None`.
pub fn set_column_width(ctx: &egui::Context, columns: &[String], c: usize, width: Option<f32>) {
    let mut all = dragged_widths(ctx, columns);
    if all.len() <= c {
        all.resize(c + 1, None);
    }
    all[c] = width.map(|w| w.max(MIN_COLUMN_WIDTH));
    ctx.data_mut(|d| d.insert_temp(column_widths_key(columns), std::sync::Arc::new(all)));
}

/// Each column as wide as it is shown: where it was dragged to, or else as
/// wide as its contents.
fn shown_widths(natural: &[f32], dragged: &[Option<f32>]) -> Vec<f32> {
    natural
        .iter()
        .enumerate()
        .map(|(c, w)| dragged.get(c).copied().flatten().unwrap_or(*w))
        .collect()
}

/// The place between two column headings that is taken hold of to change the
/// width of the one before it: drag to resize, double-click to give the column
/// back the width of its contents.
fn column_grip(
    ui: &mut egui::Ui,
    id: egui::Id,
    columns: &[String],
    c: usize,
    edge: f32,
    y: egui::Rangef,
    width: f32,
) {
    let rect = egui::Rect::from_x_y_ranges((edge - 4.0)..=(edge + 4.0), y);
    let resp = ui.interact(rect, id.with(("colgrip", c)), egui::Sense::click_and_drag());
    if resp.hovered() || resp.dragged() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::ResizeHorizontal);
        ui.painter()
            .vline(edge, y, egui::Stroke::new(1.5_f32, color::ACCENT));
    }
    if resp.double_clicked() {
        set_column_width(ui.ctx(), columns, c, None);
    } else if resp.dragged() && resp.drag_delta().x != 0.0 {
        set_column_width(ui.ctx(), columns, c, Some(width + resp.drag_delta().x));
    }
}

/// The colour a marked row is picked out in.
///
/// The same words a notice takes, so a module spells severity one way
/// throughout. `None` for anything else — including the empty string, which is
/// what most rows carry.
fn row_tone(level: Option<&String>) -> Option<egui::Color32> {
    match level.map(String::as_str).unwrap_or_default() {
        "error" => Some(color::ERROR),
        "warning" => Some(color::WARNING),
        "ok" | "success" => Some(color::SUCCESS),
        _ => None,
    }
}

/// How strongly a marked row's background is washed with its colour.
///
/// The whole row, not the text: a band of colour is found at a glance down a
/// list of three hundred, and it leaves the text at full contrast — tinted
/// text is both harder to read and easy to miss where it matters most, in the
/// one row that is not like the others.
const ROW_WASH: f32 = 0.16;

/// Render a [`Widget::Table`]. A plain data table is a striped grid; when the
/// module attaches a `menu` or `on_activate`, rows become interactive — the
/// whole row (full width, not just its text) is clickable, highlights on hover,
/// and emits an [`Invoke`] carrying that row's id on right-click / double-click.
#[allow(clippy::too_many_arguments)]
pub fn render_table(
    ui: &mut egui::Ui,
    columns: &[String],
    rows: &[Vec<String>],
    row_ids: &[String],
    menu: &[MenuItem],
    row_menus: &[Vec<MenuItem>],
    on_activate: Option<&RowAction>,
    row_levels: &[String],
    clicked: &mut Option<Invoke>,
) {
    let ncols = columns
        .len()
        .max(rows.iter().map(Vec::len).max().unwrap_or(0));
    if ncols == 0 {
        return;
    }
    let has_row_menus = row_menus.iter().any(|m| !m.is_empty());
    if menu.is_empty() && !has_row_menus && on_activate.is_none() {
        render_plain_table(ui, columns, rows, row_levels, ncols);
    } else {
        render_interactive_table(
            ui,
            columns,
            rows,
            row_ids,
            menu,
            row_menus,
            on_activate,
            row_levels,
            clicked,
            ncols,
        );
    }
}

/// A non-interactive table: a striped grid of labels inside a scroll area.
pub fn render_plain_table(
    ui: &mut egui::Ui,
    columns: &[String],
    rows: &[Vec<String>],
    row_levels: &[String],
    ncols: usize,
) {
    // Position as well as shape — see `row_reveal`. Two tables of the same size
    // in one view are ordinary here (one per section), and sharing a ScrollArea
    // or Grid id between them paints egui's clash warning over the page.
    let id = ui.auto_id_with(("limen_table", ncols));
    // So that a table which allocates nothing still advances the counter, and the
    // next one cannot land on this id.
    ui.skip_ahead_auto_ids(1);
    // Never wider than what it was given. Left to shrink-wrap its content, a
    // wide table stretches whatever holds it — and in a pop-up that means the
    // frame grows while the title bar stays at the declared width, leaving the
    // close control stranded short of the corner. A table scrolls inside its
    // container; it does not widen it.
    // Fill the width (so it scrolls rather than stretching its container), but
    // shrink to the rows vertically. `false` on the y axis takes every pixel
    // left in the view, which a table with a handful of rows spends on empty
    // space — and anything after it is pushed off the bottom.
    // Shares its horizontal place with the other tables of these columns — see
    // [`hscroll_key`].
    let hkey = hscroll_key(columns);
    let (shared_x, force) = shared_hscroll(ui, hkey, id);
    // Both axes, capped the same way as the interactive table — see
    // [`VISIBLE_ROWS`]. The row height is the body text plus the grid's own
    // vertical spacing, which is what a Grid row comes to.
    let mut area = egui::ScrollArea::horizontal()
        .id_source(id)
        .auto_shrink([false, true]);
    if force {
        area = area.scroll_offset(egui::vec2(shared_x, 0.0));
    }
    // A long table is drawn through a window: only the rows in sight. That
    // needs every row the same height, and the columns as wide as their widest
    // cell whether or not that cell is one of the rows drawn — a grid sizes
    // itself by what it is given, and would otherwise shift as it scrolled.
    const GAP: f32 = 4.0;
    const COL_GAP: f32 = 16.0;
    let font = egui::TextStyle::Body.resolve(ui.style());
    let natural = measured(ui, id.with("limen_table_widths"), columns, rows, ncols, &font);
    let windowed = rows.len() > WINDOWED_FROM && natural.single_line;
    // A column somebody dragged is as wide as they left it, and its cells are
    // cut to that; the others are as wide as their contents.
    let dragged = dragged_widths(ui.ctx(), columns);
    let widths = shown_widths(&natural.widths, &dragged);
    let is_dragged = |c: usize| dragged.get(c).copied().flatten().is_some();
    let out = area.show(ui, |ui| {
        egui::Grid::new(id)
            .striped(true)
            .num_columns(ncols)
            .spacing([COL_GAP, GAP])
            .show(ui, |ui| {
                for (c, col) in columns.iter().enumerate() {
                    let w = widths.get(c).copied().unwrap_or(0.0);
                    let head = ui.scope(|ui| {
                        ui.set_min_width(w);
                        if is_dragged(c) {
                            ui.set_max_width(w);
                            ui.add(egui::Label::new(egui::RichText::new(col).strong()).truncate());
                        } else {
                            ui.label(egui::RichText::new(col).strong());
                        }
                    });
                    let at = head.response.rect;
                    column_grip(ui, id, columns, c, at.left() + w + COL_GAP / 2.0, at.y_range(), w);
                }
                ui.end_row();
                let one = |ui: &mut egui::Ui, r: usize| {
                    let row = &rows[r];
                    let t = row_reveal(ui, columns, rows.len(), r);
                    // A Grid paints no row band of its own, so there is nothing
                    // to wash here the way the interactive table does. The text
                    // carries the mark instead — second best, and the reason a
                    // table that marks rows is usually an interactive one.
                    let ink = row_tone(row_levels.get(r)).unwrap_or(color::TEXT);
                    for (c, cell) in row.iter().enumerate() {
                        ui.scope(|ui| {
                            ui.set_opacity(t);
                            if is_dragged(c) {
                                // As wide as it was dragged to, and no wider.
                                ui.set_max_width(widths.get(c).copied().unwrap_or(0.0));
                                ui.add(
                                    egui::Label::new(egui::RichText::new(cell).color(ink))
                                        .truncate(),
                                );
                            } else {
                                // Whole, like the interactive table: the cell is
                                // as wide as its text and the table scrolls for it.
                                ui.label(egui::RichText::new(cell).color(ink));
                            }
                        });
                    }
                    ui.end_row();
                };
                let n = rows.len();
                if !windowed {
                    for r in 0..n {
                        one(ui, r);
                    }
                    return;
                }
                // The first two rows are always drawn: the distance between
                // them is how tall a row is, measured rather than assumed.
                let y0 = ui.cursor().top();
                one(ui, 0);
                let pitch = ui.cursor().top() - y0;
                one(ui, 1);
                if pitch <= GAP {
                    for r in 2..n {
                        one(ui, r);
                    }
                    return;
                }
                let clip = ui.clip_rect();
                let index = |y: f32| ((y - y0) / pitch).max(0.0);
                let first = (index(clip.top()).floor() as usize).clamp(2, n);
                let last = (index(clip.bottom()).ceil() as usize).clamp(first, n);
                skip_rows(ui, first - 2, pitch, GAP);
                for r in first..last {
                    one(ui, r);
                }
                skip_rows(ui, n - last, pitch, GAP);
            });
    });

    // Whether this table had anywhere to scroll to — see `keep_hscroll`.
    let can_scroll = out.content_size.x - out.inner_rect.width() > 1.0;
    keep_hscroll(ui, hkey, id, shared_x, out.state.offset.x, can_scroll, force);
}

/// The column widths of a table, and what they were measured from.
#[derive(Clone)]
struct ColumnWidths {
    print: u64,
    widths: std::sync::Arc<Vec<f32>>,
    /// Whether every cell is one line, and so every row the same height.
    single_line: bool,
}

/// How wide each column of a table is: the widest of its header and its cells.
///
/// Measured when the table changes, not every frame: measuring is a lookup per
/// cell, and a table of twenty thousand rows has a hundred thousand of them.
/// What it is kept by is everything a width depends on — the words, the font
/// and how many pixels a point is — so a table that says something else, or is
/// zoomed, is measured again.
fn measured(
    ui: &egui::Ui,
    slot: egui::Id,
    columns: &[String],
    rows: &[Vec<String>],
    ncols: usize,
    font: &egui::FontId,
) -> ColumnWidths {
    let print = egui::util::hash((
        columns,
        rows,
        font.size.to_bits(),
        &font.family,
        ui.ctx().pixels_per_point().to_bits(),
    ));
    if let Some(kept) = ui.data(|d| d.get_temp::<ColumnWidths>(slot))
        && kept.print == print
        && kept.widths.len() == ncols
    {
        return kept;
    }
    let mut widths = vec![0f32; ncols];
    let mut single_line = true;
    ui.fonts(|f| {
        let mut take = |c: usize, s: &String| {
            single_line &= !s.contains('\n');
            let w = f.layout_no_wrap(s.clone(), font.clone(), color::TEXT).size().x;
            widths[c] = widths[c].max(w);
        };
        for (c, col) in columns.iter().enumerate() {
            take(c, col);
        }
        for row in rows {
            for (c, cell) in row.iter().enumerate() {
                take(c, cell);
            }
        }
    });
    let now = ColumnWidths {
        print,
        widths: std::sync::Arc::new(widths),
        single_line,
    };
    ui.data_mut(|d| d.insert_temp(slot, now.clone()));
    now
}

/// How many rows a read-only table has before only the ones in sight are
/// drawn. Below it the whole table is laid out as it always was.
const WINDOWED_FROM: usize = 64;

/// Stand in for `count` rows of a grid that are out of sight.
///
/// One empty row as tall as all of them — or two, when that is what keeps the
/// rows after it striped as they would have been.
fn skip_rows(ui: &mut egui::Ui, count: usize, pitch: f32, gap: f32) {
    if count == 0 {
        return;
    }
    let parts = if count.is_multiple_of(2) { 2 } else { 1 };
    let each = pitch * count as f32 / parts as f32 - gap;
    for _ in 0..parts {
        ui.allocate_exact_size(egui::vec2(0.0, each.max(0.0)), egui::Sense::hover());
        ui.end_row();
    }
}

/// An interactive table: each row is one full-width clickable band that zebra-
/// stripes, highlights (with an accent edge) on hover, and dims slightly on
/// press — so it reads as clickable — carrying the row context menu + double
/// click. Laid out manually (not a `Grid`) so a row spans the whole width.
#[allow(clippy::too_many_arguments)]
pub fn render_interactive_table(
    ui: &mut egui::Ui,
    columns: &[String],
    rows: &[Vec<String>],
    row_ids: &[String],
    menu: &[MenuItem],
    row_menus: &[Vec<MenuItem>],
    on_activate: Option<&RowAction>,
    row_levels: &[String],
    clicked: &mut Option<Invoke>,
    ncols: usize,
) {
    let font = egui::TextStyle::Body.resolve(ui.style());
    let col_gap = 18.0;
    let pad_x = 8.0;
    let pad_y = 5.0;

    // Column widths = the widest of the header and every cell in that column.
    let widths_slot = ui.auto_id_with(("limen_itable_widths", ncols));
    let natural = measured(ui, widths_slot, columns, rows, ncols, &font).widths;
    // Unless somebody dragged a column: then it is as wide as they left it,
    // and a cell that does not fit it is cut at its edge — their choice, and
    // undone by a double-click on the same edge.
    let dragged = dragged_widths(ui.ctx(), columns);
    let widths = shown_widths(&natural, &dragged);
    let is_dragged = |c: usize| dragged.get(c).copied().flatten().is_some();
    // Nothing is cut unless the table would otherwise not fit: a table with
    // room to spare shows its cells whole, which is the common case and the one
    // a fixed cap got wrong — it shortened every cell on a wide screen and left
    // the space beside them empty.
    //
    // When it does not fit, only the columns past their share give way, and a
    // Every column takes the width its widest cell needs, and the table scrolls
    // sideways for whatever that comes to.
    //
    // Capping them instead — which this did — cuts the cell, and a cut cell is
    // gone: scrolling moves the window over the table, it does not redraw text
    // that was never painted. So a capped table is one you can scroll to the
    // end of and still not read, which is the worst of both. A command line is
    // 170 characters because that is how long it is; the table is as wide as
    // its contents and the scrollbar does the rest.
    let content_w =
        widths.iter().sum::<f32>() + col_gap * ncols.saturating_sub(1) as f32 + pad_x * 2.0;
    let row_h = font.size + pad_y * 2.0;
    let rounding = egui::Rounding::ZERO;

    // Not keyed by the number of rows. A table that gains one row is the same
    // table: keyed by its shape it became a new widget instead, which threw
    // away its scroll position, its open menu and the memory of what it drew
    // last frame — the whole of what makes an edit readable as an edit.
    let id = ui.auto_id_with(("limen_itable", ncols));
    ui.skip_ahead_auto_ids(1);
    // Shared with every other table on the screen that has these columns, so
    // they scroll as one. Applied from last frame's value and written back
    // after, which is a frame behind — invisible at any scrolling speed a hand
    // produces, and the alternative is each table keeping its own place.
    let hkey = hscroll_key(columns);
    let (shared_x, force) = shared_hscroll(ui, hkey, id);
    // What has changed since last frame, worked out once for the whole table —
    // and the memory for next frame written while it is here. See [`rows`].
    let lane = rows::lane(ui, id, rows, row_ids);
    // Both axes: sideways for columns that do not fit, and downwards once
    // there are more rows than `VISIBLE_ROWS`. `auto_shrink` on y so a short
    // table still shrink-wraps its rows and shows no scrollbar.
    let mut area = egui::ScrollArea::horizontal()
        .id_source(id)
        .auto_shrink([false, true]);
    if force {
        area = area.scroll_offset(egui::vec2(shared_x, 0.0));
    }
    let out = area.show(ui, |ui| {
        // Stretch to the viewport so a row's highlight spans the full width.
        let table_w = content_w.max(ui.available_width());
        // The gap between rows is taken over from the layout and animated with
        // the row that follows it — a row still at nothing would otherwise have
        // pushed the rest down by a whole gap before it had grown a pixel. Taken
        // over before the header is placed, because a layout adds its spacing to
        // the cursor as it places each item, not as it places the next.
        let gap = ui.spacing().item_spacing.y;
        ui.spacing_mut().item_spacing.y = 0.0;

        // Header.
        let (hrect, _) = ui.allocate_exact_size(egui::vec2(table_w, row_h), egui::Sense::hover());
        let mut hx = hrect.left() + pad_x;
        for (c, col) in columns.iter().enumerate() {
            let w = widths.get(c).copied().unwrap_or(0.0);
            let cut = egui::Rect::from_x_y_ranges(hx..=(hx + w), hrect.y_range());
            ui.painter().with_clip_rect(cut.intersect(ui.clip_rect())).text(
                egui::pos2(hx, hrect.center().y),
                egui::Align2::LEFT_CENTER,
                col,
                font.clone(),
                color::TEXT_MUTED,
            );
            column_grip(ui, id, columns, c, hx + w + col_gap / 2.0, hrect.y_range(), w);
            hx += w + col_gap;
        }
        ui.painter().hline(
            hrect.x_range(),
            hrect.bottom(),
            egui::Stroke::new(1.0_f32, color::BORDER),
        );

        // Rows. Each is drawn at the height its own motion says, so a row
        // arriving pushes what is below it down by exactly as much as it has
        // grown — the rows after it move because of it, not alongside it.
        //
        // The gap between rows is taken over from the layout and animated with
        // the row, or a row still at nothing would already have pushed the rest
        // down by a whole gap before it had grown a pixel. Put above the band
        // rather than below it, which is where a layout's own spacing falls:
        // after the header, between the rows, and not after the last one.
        let mut draw = |ui: &mut egui::Ui, slot: egui::Rect, item: &rows::Row| {
            let grow = item.grow.clamp(0.0, 1.0);
            let cells: &[String] = match (&item.ghost, item.at) {
                (Some(ghost), _) => ghost,
                (None, Some(r)) => &rows[r],
                (None, None) => return,
            };
            // A live row senses clicks from the moment it exists; a row on its
            // way out must not, or the last thing somebody removed can be
            // right-clicked while it fades.
            let sense = match item.at {
                Some(_) => egui::Sense::click(),
                None => egui::Sense::hover(),
            };
            let rect = egui::Rect::from_min_size(
                slot.min + egui::vec2(0.0, gap * grow),
                egui::vec2(table_w, row_h * grow),
            );
            // The band, not its slot: the gap above a row belongs to nobody, and
            // a row that lights up when the pointer is in the space above it
            // reads as the wrong row lighting up.
            let resp = ui.interact(rect, id.with(("row", item.at, item.leaving)), sense);
            let it = interact(ui, &resp);
            // Settled rows fade in on the table's own entrance; a row in motion
            // carries its own.
            let row_t = if item.settled() {
                cascade(ui, lane.shown, item.at.unwrap_or(0))
            } else {
                grow
            };
            ui.set_opacity(row_t);
            // Nothing is drawn outside the band, which is shorter than a row
            // until it has finished arriving.
            let paint = ui.painter().with_clip_rect(rect.intersect(ui.clip_rect()));
            // The sideways half of the motion: in from the left as it arrives,
            // out to the right as it goes. The band itself stays put — it is
            // the contents that travel, so the stripes do not shear.
            let slide = if item.leaving {
                (1.0 - grow) * 22.0
            } else {
                -(1.0 - grow) * 14.0
            };

            // Zebra base, then a hover highlight faded in by the eased factor,
            // with a small accent bar on the leading edge and a press tint.
            // Striped by where the row belongs rather than where it is being
            // drawn, so a gap closing does not flip every stripe below it.
            let stripe = item.at.unwrap_or(0);
            if stripe % 2 == 1 {
                paint.rect_filled(rect, rounding, with_alpha(color::BG_WIDGET, 0.30));
            }
            // A marked row is washed in its colour, over the zebra and under
            // the hover highlight — so it still lights up when the pointer is
            // on it, and still reads as marked when it is not.
            if let Some(tone) = item.at.and_then(|r| row_tone(row_levels.get(r))) {
                paint.rect_filled(rect, rounding, with_alpha(tone, ROW_WASH));
            }
            if it.hover > 0.0 {
                let tint = lerp_color(color::BG_HOVER, color::ACCENT, it.press * 0.18);
                paint.rect_filled(rect, rounding, with_alpha(tint, it.hover));
                let bar = egui::Rect::from_min_size(rect.min, egui::vec2(2.5, rect.height()));
                paint.rect_filled(bar, egui::Rounding::ZERO, with_alpha(color::ACCENT, it.hover));
            }

            // The text stays the ordinary colour: the row is picked out by its
            // background, which costs the words none of their contrast.
            let ink = color::TEXT;
            let mut x = rect.left() + pad_x + slide;
            for (c, cell) in cells.iter().enumerate() {
                let w = widths.get(c).copied().unwrap_or(0.0);
                let at = egui::pos2(x, rect.center().y);
                if is_dragged(c) {
                    // Cut at the column's edge, so it does not run under the
                    // next one.
                    let cut = egui::Rect::from_x_y_ranges(x..=(x + w), rect.y_range());
                    paint.with_clip_rect(cut.intersect(paint.clip_rect())).text(
                        at,
                        egui::Align2::LEFT_CENTER,
                        cell,
                        font.clone(),
                        ink,
                    );
                } else {
                    paint.text(at, egui::Align2::LEFT_CENTER, cell, font.clone(), ink);
                }
                x += w + col_gap;
            }

            let Some(r) = item.at else { return };
            if resp.hovered() {
                ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
            }
            let row_id = row_ids.get(r).cloned().unwrap_or_default();
            // A non-empty per-row menu overrides the shared one for this row.
            if !menu_for(menu, row_menus, r).is_empty() && resp.secondary_clicked() {
                open_row_menu(ui, id, r);
            }
            if let Some(act) = on_activate
                && resp.double_clicked()
            {
                let mut args = serde_json::Map::new();
                args.insert("id".into(), Value::String(row_id.clone()));
                *clicked = Some(Invoke {
                    dismiss: false,
                    // A double-click is not a menu entry; nothing to ask.
                    confirm: None,
                    needs: Vec::new(),
                    action: act.action.clone(),
                    args,
                    open_in_tab: act.open_in_tab,
                });
            }
        };

        let pitch = row_h + gap;
        if lane.rows.iter().all(rows::Row::settled) {
            // Nothing is moving, so every row is the same height and where each
            // one is can be worked out rather than laid out. The room for all
            // of them is taken at once, and only the rows that can be seen are
            // drawn: a table of twenty thousand rows costs what the thirty on
            // the screen cost.
            let n = lane.rows.len();
            let (block, _) = ui.allocate_exact_size(
                egui::vec2(table_w, pitch * n as f32),
                egui::Sense::hover(),
            );
            let clip = ui.clip_rect();
            let index = |y: f32| ((y - block.top()) / pitch).max(0.0);
            let first = (index(clip.top()).floor() as usize).min(n);
            let last = (index(clip.bottom()).ceil() as usize).min(n);
            for (r, item) in lane.rows.iter().enumerate().take(last).skip(first) {
                let slot = egui::Rect::from_min_size(
                    block.min + egui::vec2(0.0, pitch * r as f32),
                    egui::vec2(table_w, pitch),
                );
                draw(ui, slot, item);
            }
        } else {
            for item in &lane.rows {
                let (slot, _) = ui.allocate_exact_size(
                    egui::vec2(table_w, pitch * item.grow.clamp(0.0, 1.0)),
                    egui::Sense::hover(),
                );
                draw(ui, slot, item);
            }
        }

        // The menu stands over the rows, so it is drawn after them — and it
        // outlives the right-click that opened it, being drawn on every frame
        // until it has finished animating away. See [`row_menu_layer`].
        row_menu_layer(ui, id, menu, row_menus, row_ids, clicked);
    });

    // Whether this table had anywhere to scroll to — see `keep_hscroll`.
    let can_scroll = out.content_size.x - out.inner_rect.width() > 1.0;
    keep_hscroll(ui, hkey, id, shared_x, out.state.offset.x, can_scroll, force);
}
