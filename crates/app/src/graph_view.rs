//! Middle area: commit list with branch/tag + graph + message + author + date + sha columns.
//! Virtualized: only the visible rows are drawn.
//! Measurements from GitKraken: row 28, inner height 22 (3 px of space above and below separates the rows), avatar
//! 22.

#[path = "graph_modern.rs"]
pub(crate) mod modern;

use eframe::egui::{self, pos2, vec2, Align2, Color32, FontId, Painter, Pos2, Rect, Sense, Stroke, StrokeKind};
use eframe::epaint::text::{LayoutJob, TextWrapping};
use gc_git::{short, Commit, Oid, Op, PartialPush, RefKind, RefLabel, RepoOp, RepoSnapshot, ResetMode, TodoAction, TodoItem};
use gc_graph::Row;

use crate::app::{branch_dnd, Action, Dialog, DragBranch};
use crate::arrow_keys;
use crate::author_filter::AuthorFilter;
use crate::avatar::{self, Avatars};
use crate::change_author;
use crate::commit_search::CommitSearch;
use crate::compare;
use crate::hosting;
use crate::i18n::t;
use crate::patch;
use crate::tf;
use crate::theme::{self, icons};
use crate::sidebar;
use crate::drop_commits;
use crate::move_commits;

const ROW_H: f32 = 28.0;
const ROW_INNER: f32 = 22.0;
const HEADER_H: f32 = 26.0;
const LANE_W: f32 = 24.0;
const NODE_R: f32 = 11.0;
const FONT: f32 = 14.0;

/// Widths the user set by dragging the separators in the header: refs, graph, author, date, sha (0 = automatic). The
/// message column takes the remaining space.
pub type ColWidths = [f32; 5];

/// The smallest width a column can be dragged to; below it the content is cut off.
const COL_MIN: f32 = 16.0;

/// The x ranges of the columns. In a narrow window the author, date, ref and sha columns shrink to their smallest
/// widths first; the message column always keeps at least `MSG_MIN`.
struct Cols {
    refs: (f32, f32),
    graph: (f32, f32),
    msg: (f32, f32),
    author: (f32, f32),
    date: (f32, f32),
    sha: (f32, f32),
}

const MSG_MIN: f32 = 140.0;

/// Automatic values come from the view, manually set ones from the shared settings.
fn column_widths(width: f32, user: &ColWidths, defaults: ColWidths, minimums: ColWidths) -> ColWidths {
    let mut w = std::array::from_fn(|i| {
        if user[i].is_finite() && user[i] > 0.0 { user[i].clamp(COL_MIN, 900.0) } else { defaults[i].max(COL_MIN) }
    });
    let mut deficit = w.iter().sum::<f32>() + MSG_MIN - width;
    // In a narrow window the automatic columns shrink first. The preferences stay unchanged.
    for manual in [false, true] {
        for i in [0, 2, 3, 4, 1] {
            if deficit <= 0.0 { return w; }
            if (user[i] > 0.0) != manual { continue; }
            let cut = (w[i] - minimums[i].max(COL_MIN)).max(0.0).min(deficit);
            w[i] -= cut;
            deficit -= cut;
        }
    }
    // Keep the separators reachable when the side panels are very wide.
    for i in [2, 3, 4, 0, 1] {
        let cut = (w[i] - COL_MIN).min((w.iter().sum::<f32>() + 26.0 - width).max(0.0));
        w[i] -= cut;
    }
    w
}

fn resize_columns(ui: &mut egui::Ui, rect: Rect, widths: &mut ColWidths, spans: [(f32, f32); 5]) {
    let p = ui.painter_at(rect);
    // The two columns on the left are resized from their right edge, the three on the right from their left edge.
    for (i, (left, right)) in spans.into_iter().enumerate() {
        let grows_right = i < 2;
        let x = if grows_right { right } else { left };
        let now = right - left;
        let hit = Rect::from_center_size(pos2(x, rect.center().y), vec2(8.0, rect.height()));
        let r = ui.interact(hit, ui.scope_id().with(("col_resize", i)), Sense::click_and_drag()).on_hover_cursor(egui::CursorIcon::ResizeHorizontal);
        if r.double_clicked() {
            widths[i] = 0.0;
        } else if r.dragged() {
            let dx = r.drag_delta().x;
            widths[i] = (now + if grows_right { dx } else { -dx }).clamp(COL_MIN, 900.0);
        }
        let color = if r.hovered() || r.dragged() { theme::c().accent } else { theme::c().border };
        p.vline(x, rect.y_range().shrink(5.0), Stroke::new(if r.hovered() || r.dragged() { 2.0 } else { 1.0 }, color));
    }
}

impl Cols {
    fn new(rect: Rect, lanes: usize, user: &ColWidths) -> Self {
        let max_graph = (rect.width() * 0.40).max(320.0);
        let graph_w = (lanes as f32 * LANE_W + 12.0).clamp(64.0, max_graph);
        let [refs, graph, author, date, sha] = column_widths(rect.width(), user,
            [210.0, graph_w, 160.0, 150.0, 76.0], [70.0, graph_w.min(80.0), 34.0, 60.0, COL_MIN]);
        let l = rect.left();
        let refs = (l, l + refs);
        let graph = (refs.1, refs.1 + graph);
        let sha = (rect.right() - sha, rect.right());
        let date = (sha.0 - date, sha.0);
        let author = (date.0 - author, date.0);
        Cols { refs, graph, msg: (graph.1 + 10.0, author.0), author, date, sha }
    }

    fn lane_x(&self, col: usize) -> f32 {
        self.graph.0 + 6.0 + LANE_W * (col as f32 + 0.5)
    }
}

#[test]
fn resizing_clips_classic_lanes_without_moving_or_squeezing_them() {
    let rect = Rect::from_min_size(pos2(242.0, 0.0), vec2(1318.0, ROW_H));
    let narrow = Cols::new(rect, 30, &[210.0, 164.0, 0.0, 0.0, 0.0]);
    let wide = Cols::new(rect, 30, &[210.0, 440.0, 0.0, 0.0, 0.0]);
    for i in 0..30 {
        assert_eq!(narrow.lane_x(i), wide.lane_x(i));
        assert_eq!(narrow.lane_x(i + 1) - narrow.lane_x(i), 24.0);
    }
    assert!(narrow.lane_x(7) > narrow.graph.1);
    assert!(wide.lane_x(7) + NODE_R < wide.graph.1);
}

/// A scroll offset that shows the row a little below the top. It doesn't go past the end of the content: egui would
/// spring back, and if older commits load meanwhile the view would drift away.
fn scroll_offset(row: usize, rows: usize, row_h: f32, height: f32) -> f32 {
    (row as f32 * row_h - 120.0).min(rows as f32 * row_h - height).max(0.0)
}

/// The scroll area of a commit list. Every choice of branches in focus keeps its own position: egui judges
/// an offset by the previous list's height, so leaving a short one would spring back from the selected commit.
fn list_area(salt: impl std::hash::Hash + std::fmt::Debug, focused_refs: &[String]) -> egui::ScrollArea {
    egui::ScrollArea::vertical().id_salt((salt, focused_refs)).auto_shrink(false)
}

#[test]
fn leaving_focus_stays_at_the_selected_commit() {
    let ctx = egui::Context::default();
    let frame = |focused: &[String], rows: usize, jump: Option<usize>| {
        let mut visible = 0..0;
        let input = egui::RawInput { screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(600.0, 400.0))), ..Default::default() };
        ctx.run_ui(input, |ui| {
            ui.spacing_mut().item_spacing = vec2(0.0, 0.0);
            let mut area = list_area("graph", focused);
            if let Some(row) = jump {
                area = area.vertical_scroll_offset(scroll_offset(row, rows, 20.0, 400.0));
            }
            area.show_rows(ui, 20.0, rows, |ui, range| {
                visible = range.clone();
                range.for_each(|_| drop(ui.allocate_exact_size(vec2(100.0, 20.0), Sense::hover())));
            });
        })
        .drop_without_applying_deltas();
        visible
    };
    for (focused, rows, row) in [(vec![], 961, 0), (vec!["refs/heads/short".to_owned()], 61, 0), (vec![], 961, 900)] {
        frame(&focused, rows, Some(row));
        for _ in 0..30 {
            frame(&focused, rows, None);
        }
        let visible = frame(&focused, rows, None);
        assert!(visible.contains(&row), "{row} is not in {visible:?}");
    }
}

#[test]
fn scrolling_to_a_row_stays_inside_the_list() {
    assert_eq!(scroll_offset(1, 100, 32.0, 640.0), 0.0);
    assert_eq!(scroll_offset(50, 100, 32.0, 640.0), 1480.0);
    assert_eq!(scroll_offset(99, 100, 32.0, 640.0), 2560.0);
    assert_eq!(scroll_offset(3, 5, 32.0, 640.0), 0.0, "short list");
}

#[allow(clippy::too_many_arguments)]
pub fn show(
    ui: &mut egui::Ui,
    snap: &RepoSnapshot,
    selected: Option<Oid>,
    // All selected commits for a multiple selection; empty for a single one.
    multi: &[Oid],
    // The commit summary being written in the right panel; shown in the WIP row.
    wip_summary: &str,
    scroll_to: &mut Option<usize>,
    keep_in_view: Option<usize>,
    search: Option<&CommitSearch>,
    authors: &mut AuthorFilter,
    widths: &mut ColWidths,
    avatars: &mut Avatars,
    actions: &mut Vec<Action>,
) {
    if let Some(row) = header(ui, snap.graph.max_cols, widths, snap, authors, avatars) {
        *scroll_to = Some(row);
    }

    let n = snap.commits.len();
    ui.spacing_mut().item_spacing = vec2(0.0, 0.0);
    let mut area = list_area("graph", &snap.focused_refs);
    if let Some(row) = scroll_to.take() {
        area = area.vertical_scroll_offset(scroll_offset(row, n, ROW_H, ui.available_height()));
    }
    area.show_rows(ui, ROW_H, n, |ui, range| {
        if let Some(row) = keep_in_view {
            arrow_keys::keep_in_view(ui, row, range.start, ROW_H);
        }
        for i in range.clone() {
            row(ui, snap, i, widths, selected, multi, search.is_some_and(|s| s.fades(i)) || authors.fades(&snap.commits[i]), wip_summary, avatars, actions);
        }
        if range.end >= n && snap.has_more {
            actions.push(Action::LoadMore);
        }
    });
}

/// Returns the row to scroll to if an author was picked.
fn header(ui: &mut egui::Ui, lanes: usize, widths: &mut ColWidths, snap: &RepoSnapshot, authors: &mut AuthorFilter, avatars: &mut Avatars) -> Option<usize> {
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), HEADER_H), Sense::hover());
    let p = ui.painter_at(rect);
    p.rect_filled(rect, 0.0, theme::c().header);
    let c = Cols::new(rect, lanes, widths);
    resize_columns(ui, rect, widths, [c.refs, c.graph, c.author, c.date, c.sha]);
    let y = rect.center().y;
    for ((x0, x1), title, icon) in [
        (c.refs, t("BRANCH / TAG"), icons::GIT_BRANCH),
        (c.graph, t("GRAPH"), icons::GIT_COMMIT),
        (c.msg, t("COMMIT MESSAGE"), icons::CHAT_TEXT),
        (c.date, t("COMMIT DATE / TIME"), icons::CLOCK),
        (c.sha, "SHA", icons::HASH),
    ] {
        if x1 - x0 < 20.0 {
            continue;
        }
        // Only the icon if the text doesn't fit, like GitKraken.
        let font = FontId::proportional(11.0);
        let fits = p.layout_no_wrap(title.to_owned(), font.clone(), theme::c().text_dim).size().x + 16.0 < x1 - x0;
        let (text, x) = if fits { (title, x0 + 8.0) } else { (icon, x0 + 8.0) };
        // The header text doesn't spill out of its column.
        let cp = p.with_clip_rect(Rect::from_x_y_ranges(x0..=x1 - 4.0, rect.y_range()));
        cp.text(pos2(x, y), Align2::LEFT_CENTER, text, font, theme::c().text_dim);
    }
    authors.heading(ui, Rect::from_x_y_ranges(c.author.0..=c.author.1, rect.y_range()), FontId::proportional(11.0), snap, avatars)
}

#[allow(clippy::too_many_arguments)]
fn row(
    ui: &mut egui::Ui,
    snap: &RepoSnapshot,
    i: usize,
    widths: &ColWidths,
    selected: Option<Oid>,
    multi: &[Oid],
    faded: bool,
    wip_summary: &str,
    avatars: &mut Avatars,
    actions: &mut Vec<Action>,
) {
    let (rect, resp) = ui.allocate_exact_size(vec2(ui.available_width(), ROW_H), Sense::click_and_drag());
    let (c, g) = (&snap.commits[i], &snap.graph.rows[i]);
    let cols = Cols::new(rect, snap.graph.max_cols, widths);
    let p = ui.painter_at(rect);
    let color = theme::lane(g.col);
    let node = pos2(cols.lane_x(g.col), rect.center().y);
    let is_sel = if multi.is_empty() { selected == Some(c.id) } else { multi.contains(&c.id) };
    let tp = text_painter(&p, faded && !is_sel);

    if is_sel {
        p.rect_filled(rect, 0.0, theme::c().row_selected);
    } else if resp.hovered() {
        p.rect_filled(rect, 0.0, theme::c().row_hover);
    }
    // Band in the lane's tone from the node to the message column, with a bright line at its end; no color behind the
    // text.
    let inner = rect.shrink2(vec2(0.0, (ROW_H - ROW_INNER) / 2.0));
    let bar_x = cols.msg.0 - 6.0;
    if !is_sel && node.x < bar_x {
        p.rect_filled(Rect::from_x_y_ranges(node.x..=bar_x, inner.y_range()), 0.0, color.gamma_multiply(0.18));
    }
    p.rect_filled(Rect::from_x_y_ranges(bar_x - 3.0..=bar_x, inner.y_range()), 0.0, color);
    if let Some(labels) = snap.refs.get(&c.id) {
        // The label and the line that reaches to the node don't spill out of the ref and graph columns.
        let rp = tp.with_clip_rect(Rect::from_x_y_ranges(cols.refs.0..=cols.graph.1, rect.y_range()));
        draw_refs(&rp, inner, &cols, labels, color, node.x);
    }

    // Lanes that don't fit in the graph column are cut off (so they don't spill over the message).
    let gp = p.with_clip_rect(Rect::from_x_y_ranges(cols.graph.0..=cols.graph.1, rect.y_range()));
    draw_edges(&gp, g, rect, &cols);
    if node.x < cols.graph.1 {
        // An avatar can't be clipped, so if it doesn't fit in the column completely a small node takes its place
        // (which is clipped too).
        if c.is_wip() || c.parents.len() > 1 || node.x + NODE_R + 1.0 > cols.graph.1 || node.x - NODE_R - 1.0 < cols.graph.0 {
            draw_node(&gp, c, node, color);
        } else {
            let url = avatars.url(ui.ctx(), &c.email, c.id);
            let avatar_rect = Rect::from_center_size(node, vec2(NODE_R * 2.0, NODE_R * 2.0));
            avatar::paint_ringed(ui, avatar_rect, url.as_deref(), &c.author, color);
        }
    }

    let y = rect.center().y;
    let text = if is_sel { theme::c().selected_text } else { theme::c().text };
    let dim = if is_sel { theme::c().selected_text.gamma_multiply(0.85) } else { theme::c().text_dim };
    let body = FontId::proportional(FONT);
    if c.is_wip() {
        wip_cell(&tp, cols.msg, y, body, (text, dim), wip_summary, snap);
    } else {
        cell(&tp, cols.msg, y, &c.summary, body.clone(), text);
        let author_w = cols.author.1 - cols.author.0;
        if author_w < 30.0 {
            // Too narrow for an avatar: stays empty.
        } else if author_w < 60.0 {
            // Narrow column: avatar instead of the author's name.
            let url = avatars.url(ui.ctx(), &c.email, c.id);
            let r = Rect::from_center_size(pos2(cols.author.0 + 16.0, y), vec2(20.0, 20.0));
            ui.set_opacity(tp.opacity());
            avatar::paint(ui, r, url.as_deref(), &c.author, color);
            ui.set_opacity(p.opacity());
        } else {
            cell(&tp, cols.author, y, &c.author, body.clone(), dim);
        }
        cell(&tp, cols.date, y, &theme::fmt_time(c.time), body, dim);
        cell(&tp, cols.sha, y, &short(c.id), FontId::monospace(13.0), dim);
    }

    handle_row(ui, snap, c, &resp, cols.refs, false, color, multi, actions);
}

/// The keys at the moment of the click: read correctly even if Ctrl/Shift is released in the same frame (a quick
/// click).
pub fn click_keys(ui: &egui::Ui) -> egui::Modifiers {
    ui.input(|i| {
        i.events
            .iter()
            .rev()
            .find_map(|e| match e {
                egui::Event::PointerButton { button: egui::PointerButton::Primary, pressed: false, modifiers, .. } => Some(*modifiers),
                _ => None,
            })
            .unwrap_or(i.modifiers)
    })
}

fn select_action(ui: &egui::Ui, id: Oid) -> Action {
    let m = click_keys(ui);
    if m.shift {
        Action::SelectMore { id, range: true }
    } else if m.command {
        Action::SelectMore { id, range: false }
    } else {
        Action::Select(id)
    }
}

/// The branch to switch to when the label is clicked; none for a tag or the checked-out branch.
fn checkout_op(l: &RefLabel) -> Option<Op> {
    match l.kind {
        RefKind::Local if !l.is_head => Some(Op::Checkout(l.name.clone())),
        RefKind::Remote => Some(Op::CheckoutRemote(l.name.clone())),
        _ => None,
    }
}

/// In a row with several labels, hovering over the label opens all of them below each other (like GitKraken);
/// clicking a branch switches to it. `right`: the labels are aligned to the right of the column. `true` if the list
/// is open.
#[allow(clippy::too_many_arguments)]
fn expand_refs(ui: &egui::Ui, snap: &RepoSnapshot, c: &Commit, resp: &egui::Response, refs: (f32, f32), right: bool, color: Color32, actions: &mut Vec<Action>) -> bool {
    const ITEM_H: f32 = 24.0;
    const MAX_ITEMS: usize = 12;
    let Some(entries) = snap.refs.get(&c.id).map(|l| ref_entries(l)).filter(|e| e.len() > 1) else { return false };
    let ctx = ui.ctx();
    let id = ui.scope_id().with(("refs", c.id));
    let layer = egui::LayerId::new(egui::Order::Foreground, id);
    let menu_open = ctx.data(|d| d.get_temp::<bool>(id)).unwrap_or(false);
    let over_label = resp.hover_pos().is_some_and(|p| (refs.0..refs.1).contains(&p.x));
    let over_list = ctx.memory(|m| m.areas().visible_last_frame(&layer).then(|| m.area_rect(id)).flatten())
        .is_some_and(|r| ctx.input(|i| i.pointer.hover_pos()).is_some_and(|p| r.contains(p)));
    // A short list closes on the wheel so that the graph keeps scrolling; a long list scrolls itself.
    let scrolling = entries.len() <= MAX_ITEMS && ctx.input(|i| i.smooth_scroll_delta().y != 0.0);
    let blocked = scrolling || egui::Popup::is_any_open(ctx) || egui::DragAndDrop::has_any_payload(ctx);
    if !menu_open && (blocked || !(over_label || over_list)) {
        return false;
    }

    let (x, pivot) = if right { (refs.1 - 6.0, Align2::RIGHT_TOP) } else { (refs.0 + 4.0, Align2::LEFT_TOP) };
    let area = egui::Area::new(id).order(egui::Order::Foreground).fade_in(false).pivot(pivot);
    let shown = area.fixed_pos(pos2(x, resp.rect.center().y - ITEM_H / 2.0)).show(ctx, |ui| {
        ui.spacing_mut().item_spacing = vec2(0.0, 0.0);
        let frame = egui::Frame::new().fill(theme::c().panel_hi).stroke(Stroke::new(1.0, color)).corner_radius(3);
        frame.show(ui, |ui| {
            let galleys: Vec<_> = entries.iter()
                .map(|(l, text)| {
                    let ink = if l.is_head { theme::c().text_strong } else { theme::c().text };
                    ui.painter().layout_no_wrap(text.clone(), FontId::proportional(13.0), ink)
                })
                .collect();
            let width = galleys.iter().map(|g| g.size().x).fold(0.0, f32::max) + 16.0;
            let mut menu_open = false;
            egui::ScrollArea::vertical().max_height(ITEM_H * MAX_ITEMS as f32).show(ui, |ui| {
                for ((l, _), galley) in entries.iter().zip(galleys) {
                    let op = checkout_op(l);
                    let (rect, mut r) = ui.allocate_exact_size(vec2(width, ITEM_H), Sense::click_and_drag());
                    crate::rows::name(&r, &l.name);
                    if l.is_head {
                        ui.painter().rect_filled(rect, 3.0, color.gamma_multiply(0.3));
                    }
                    if r.hovered() {
                        ui.painter().rect_filled(rect, 3.0, color.gamma_multiply(0.45));
                    }
                    ui.painter().galley(pos2(rect.left() + 8.0, rect.center().y - galley.size().y / 2.0), galley, color);
                    if op.is_some() {
                        r = r.on_hover_cursor(egui::CursorIcon::PointingHand);
                    }
                    // The second click of a double-click must not start the same operation again.
                    if r.clicked() && !r.double_clicked() {
                        actions.push(op.map_or_else(|| select_action(ui, c.id), Action::Op));
                    }
                    if let Some(b) = snap.branches.iter().find(|b| l.kind != RefKind::Tag && b.name == l.name) {
                        branch_dnd(ui, &r, &DragBranch { name: b.name.clone(), remote: b.remote.is_some() }, true, actions);
                        r.context_menu(|ui| sidebar::branch_menu(ui, snap, b, actions));
                        menu_open |= r.context_menu_opened();
                    } else if l.kind == RefKind::Tag {
                        r.context_menu(|ui| sidebar::tag_menu(ui, snap, &l.name, c.id, actions));
                        menu_open |= r.context_menu_opened();
                    }
                }
            });
            menu_open
        }).inner
    });
    // The right-click menu extends outside the list; if the list closed while it is open, the menu would disappear
    // too.
    ctx.data_mut(|d| d.insert_temp(id, shown.inner));
    true
}

/// In both graphs only the branch label column starts a checkout or a drag.
#[allow(clippy::too_many_arguments)]
fn handle_row(ui: &mut egui::Ui, snap: &RepoSnapshot, c: &Commit, resp: &egui::Response, refs: (f32, f32), right: bool, color: Color32, multi: &[Oid], actions: &mut Vec<Action>) {
    crate::rows::name(resp, if c.is_wip() { t("// Changes") } else { &c.summary });
    if resp.clicked() {
        actions.push(select_action(ui, c.id));
    }
    if !expand_refs(ui, snap, c, resp, refs, right, color, actions)
        && resp.hover_pos().is_some_and(|p| (refs.0..refs.1).contains(&p.x))
        && let Some(labels) = snap.refs.get(&c.id)
    {
        resp.clone().on_hover_ui(|ui| {
            for label in labels {
                ui.label(&label.name);
            }
        });
    }
    // A ref label can be dragged and a branch can be dropped onto it (the first branch label).
    if let Some(l) = snap.refs.get(&c.id).and_then(|l| l.first()).filter(|l| l.kind != RefKind::Tag) {
        let me = DragBranch { name: l.name.clone(), remote: l.kind == RefKind::Remote };
        let from_refs = ui.input(|i| i.pointer.press_origin()).is_some_and(|p| (refs.0..refs.1).contains(&p.x));
        branch_dnd(ui, resp, &me, from_refs, actions);
    }
    // Double-click on a ref label: check out that branch (the first label; like GitKraken).
    let on_refs = resp.interact_pointer_pos().is_some_and(|p| (refs.0..refs.1).contains(&p.x));
    if resp.double_clicked() && on_refs && let Some(op) = snap.refs.get(&c.id).and_then(|l| l.first()).and_then(checkout_op) {
        actions.push(Action::Op(op));
    }
    resp.context_menu(|ui| {
        if multi.len() > 1 && multi.contains(&c.id) {
            multi_menu(ui, snap, multi, actions);
        } else {
            commit_menu(ui, snap, c, actions);
        }
    });
}

/// Labels and texts of a row that doesn't match the search are drawn faded; the graph column isn't, so that it stays
/// whole.
fn text_painter(p: &Painter, faded: bool) -> Painter {
    let mut p = p.clone();
    if faded {
        p.multiply_opacity(0.35);
    }
    p
}

/// Text that doesn't fit in the column is shortened with "…".
fn cell(p: &Painter, (x0, x1): (f32, f32), y: f32, text: &str, font: FontId, color: Color32) {
    let width = x1 - x0 - 10.0;
    if width < 12.0 {
        return;
    }
    let mut job = LayoutJob::simple_singleline(text.to_owned(), font, color);
    job.wrap = TextWrapping { max_width: width, max_rows: 1, break_anywhere: true, overflow_character: Some('…') };
    let galley = p.layout_job(job);
    let clip = Rect::from_x_y_ranges(x0..=x1, p.clip_rect().y_range());
    p.with_clip_rect(clip).galley(pos2(x0, y - galley.size().y / 2.0), galley, color);
}

/// The labels to show and their texts; a remote with the same name as a local is combined with it in one label (like
/// GitKraken: ✓ name 💻 ☁).
fn ref_entries(labels: &[RefLabel]) -> Vec<(&RefLabel, String)> {
    let remote_short = |l: &RefLabel| l.name.split_once('/').map(|(_, n)| n.to_owned());
    let mut shown = Vec::new();
    for l in labels {
        let text = match l.kind {
            RefKind::Local => {
                let also_remote = labels.iter().any(|r| r.kind == RefKind::Remote && remote_short(r).as_deref() == Some(&l.name));
                format!(
                    "{}{}  {}{}",
                    if l.is_head { format!("{} ", icons::CHECK) } else { String::new() },
                    l.name,
                    icons::LAPTOP,
                    if also_remote { format!(" {}", icons::CLOUD) } else { String::new() }
                )
            }
            RefKind::Remote => {
                if labels.iter().any(|x| x.kind == RefKind::Local && remote_short(l).as_deref() == Some(&x.name)) {
                    continue;
                }
                // Same name whether checked out or not; the cloud icon tells that it is remote.
                format!("{}  {}", remote_short(l).unwrap_or_else(|| l.name.clone()), icons::CLOUD)
            }
            RefKind::Tag => format!("{} {}", icons::TAG, l.name),
        };
        shown.push((l, text));
    }
    shown
}

/// Draws the first ref as a pill and the rest as "+N".
fn draw_refs(p: &Painter, rect: Rect, cols: &Cols, labels: &[RefLabel], color: Color32, node_x: f32) {
    let shown = ref_entries(labels);
    let Some((_, first)) = shown.first() else { return };
    let extra = shown.len() - 1;
    let y = rect.center().y;
    let font = FontId::proportional(13.0);
    let max_w = (cols.refs.1 - cols.refs.0 - 10.0 - if extra > 0 { 26.0 } else { 0.0 }).max(20.0);
    let dark = theme::c().dark;
    let ink = if dark { theme::lane_ink(color) } else { theme::c().text_strong };
    let mut job = LayoutJob::simple_singleline(first.clone(), font, ink);
    job.wrap = TextWrapping { max_width: max_w - 12.0, max_rows: 1, break_anywhere: true, overflow_character: Some('…') };
    let galley = p.layout_job(job);
    let pill = Rect::from_min_size(pos2(cols.refs.0 + 4.0, rect.top()), vec2(galley.size().x + 12.0, rect.height()));
    // The label stays in the ref column; it is cut off as the column gets narrower.
    let full = p;
    let p = &p.with_clip_rect(Rect::from_x_y_ranges(cols.refs.0..=cols.refs.1 - 2.0, rect.y_range()).intersect(p.clip_rect()));
    p.rect_filled(pill, 3.0, if dark { color } else { color.gamma_multiply(0.5) });
    if labels[0].is_head {
        p.rect_stroke(pill, 3.0, Stroke::new(1.0, color), StrokeKind::Inside);
    }
    p.galley(pos2(pill.left() + 6.0, y - galley.size().y / 2.0), galley, ink);
    let mut end = pill.right().min(cols.refs.1 - 2.0);
    if extra > 0 {
        let r = p.text(pos2(end + 4.0, y), Align2::LEFT_CENTER, format!("+{extra}"), FontId::proportional(12.0), theme::c().text_dim);
        end = r.right();
    }
    let stop = (node_x - NODE_R).min(cols.graph.1);
    if end + 2.0 < stop {
        full.line_segment([pos2(end + 2.0, y), pos2(stop, y)], Stroke::new(1.5, if dark { color } else { color.gamma_multiply(0.8) }));
    }
}

// The horizontal part and the vertical line join tangentially to a quarter circle of fixed radius.
// When the connection gets longer, only the straight part grows.
pub(crate) fn elbow(node: Pos2, end: Pos2) -> Vec<Pos2> {
    let delta = end - node;
    let radius = 8.0_f32.min(delta.x.abs() * 0.5).min(delta.y.abs() * 0.75);
    let rx = delta.x.signum() * radius;
    let ry = delta.y.signum() * radius;
    let center = pos2(end.x - rx, node.y + ry);
    let mut path = Vec::with_capacity(11);
    path.push(node);
    path.push(pos2(center.x, node.y));
    for step in 1..8 {
        let (sin, cos) = (step as f32 * std::f32::consts::FRAC_PI_2 / 8.0).sin_cos();
        path.push(center + vec2(rx * sin, -ry * cos));
    }
    path.push(pos2(end.x, center.y));
    path.push(end);
    path
}

#[test]
fn long_and_short_edges_have_straight_runs_and_identical_turns() {
    let start = pos2(200.0, 16.0);
    for dx in [-168.0, -21.0, 21.0, 168.0] {
        for dy in [-16.0, 16.0] {
            let end = start + vec2(dx, dy);
            let path = elbow(start, end);
            assert_eq!(path[1].y, start.y);
            assert_eq!((end.x - path[1].x).abs(), 8.0);
            assert_eq!(path[9].x, end.x);
            assert_eq!((path[9].y - start.y).abs(), 8.0);
            assert_eq!(path[10], end);
        }
    }
}

fn draw_edges(p: &Painter, g: &Row, rect: Rect, cols: &Cols) {
    let st = |k: usize| Stroke::new(2.0, theme::lane(k));
    let node = pos2(cols.lane_x(g.col), rect.center().y);
    for &k in &g.pass {
        p.vline(cols.lane_x(k), rect.y_range(), st(k));
    }
    for (lanes, y) in [(&g.incoming, rect.top()), (&g.outgoing, rect.bottom())] {
        for &k in lanes {
            let end = pos2(cols.lane_x(k), y);
            if k == g.col {
                p.line_segment([node, end], st(k));
            } else {
                p.add(egui::Shape::line(elbow(node, end), st(k)));
            }
        }
    }
}

/// Like GitKraken: the commit summary being written in the box ("// Changes" if empty), and next to it the number of
/// files by kind (✎ modified, + added, − deleted).
fn wip_cell(p: &Painter, (x0, x1): (f32, f32), y: f32, font: FontId, (text, dim): (Color32, Color32), summary: &str, snap: &RepoSnapshot) {
    let (label, color) = match summary.trim() {
        "" => (t("// Changes"), dim),
        s => (s, text),
    };
    // Leave room for the counts: the summary takes at most half of the column, the rest is cut off with "…".
    let mut job = LayoutJob::simple_singleline(label.to_owned(), font.clone(), color);
    job.wrap = TextWrapping { max_width: ((x1 - x0) * 0.5).max(40.0), max_rows: 1, break_anywhere: true, overflow_character: Some('…') };
    let label = p.layout_job(job);
    let pill = Rect::from_min_size(pos2(x0, y - 10.0), vec2(label.size().x + 16.0, 20.0));
    if pill.max.x > x1 {
        return;
    }
    p.rect_stroke(pill, 3.0, Stroke::new(1.0, theme::c().border), StrokeKind::Inside);
    p.galley(pos2(pill.min.x + 8.0, y - label.size().y / 2.0), label, color);
    let (modified, added, deleted, conflicted) = wip_counts(&snap.staged, &snap.unstaged);
    let mut x = pill.max.x + 12.0;
    for (icon, n, color) in [
        (icons::WARNING, conflicted, theme::c().red),
        (icons::PENCIL_SIMPLE, modified, theme::c().orange),
        (icons::PLUS, added, theme::c().green),
        (icons::MINUS, deleted, theme::c().red),
    ] {
        if n == 0 {
            continue;
        }
        let g = p.layout_no_wrap(format!("{icon} {n}"), font.clone(), color);
        if x + g.size().x > x1 {
            break;
        }
        let w = g.size().x;
        p.galley(pos2(x, y - g.size().y / 2.0), g, color);
        x += w + 10.0;
    }
}

/// Number of (modified, added, deleted, conflicted) files; a file that is both staged and unstaged counts once.
fn wip_counts(staged: &[gc_git::FileChange], unstaged: &[gc_git::FileChange]) -> (usize, usize, usize, usize) {
    use gc_git::Change;
    let mut by_path: std::collections::HashMap<&str, Change> = std::collections::HashMap::new();
    for f in staged.iter().chain(unstaged) {
        // A file that was newly added and then edited stays "added"; a conflict comes before everything else.
        let e = by_path.entry(&f.path).or_insert(f.change);
        if f.change == Change::Conflicted {
            *e = Change::Conflicted;
        }
    }
    let count = |want: &[Change]| by_path.values().filter(|c| want.contains(c)).count();
    (
        count(&[Change::Modified, Change::Renamed]),
        count(&[Change::Added]),
        count(&[Change::Deleted]),
        count(&[Change::Conflicted]),
    )
}

/// WIP (dashed empty ring) and merge (small filled dot) nodes; the others are avatars.
fn draw_node(p: &Painter, c: &Commit, center: Pos2, color: Color32) {
    if c.is_wip() {
        let r = NODE_R - 2.0;
        p.circle_filled(center, r, theme::c().bg);
        // 10 dashes, each a smooth arc in itself (drawing a dashed polygon looked angular).
        const DASHES: usize = 10;
        let step = std::f32::consts::TAU / DASHES as f32;
        for d in 0..DASHES {
            let start = d as f32 * step;
            let arc: Vec<Pos2> = (0..=8).map(|k| center + r * egui::Vec2::angled(start + step * 0.6 * k as f32 / 8.0)).collect();
            p.add(egui::Shape::line(arc, Stroke::new(2.0, color)));
        }
        return;
    }
    p.circle_filled(center, 5.5, color);
}

/// Needs a commit to go back to, and no conflicts or merge-like operation that a reset would abort.
pub(crate) fn can_discard_all(snap: &RepoSnapshot) -> bool {
    snap.has_wip() && snap.head_id.is_some() && snap.conflicts() == 0 && !matches!(snap.op, RepoOp::Merge | RepoOp::CherryPick | RepoOp::Revert)
}

/// Needs a commit to stash on, and no conflicts or unfinished operation.
pub(crate) fn can_stash_staged(snap: &RepoSnapshot) -> bool {
    !snap.staged.is_empty() && snap.head_id.is_some() && snap.conflicts() == 0 && snap.op == RepoOp::None
}

pub(crate) fn stash_staged_item(ui: &mut egui::Ui, actions: &mut Vec<Action>) {
    if ui.button(t("Stash staged changes…")).clicked() {
        actions.push(Action::Dialog(Dialog::Stash { path: None, message: String::new() }));
        ui.close();
    }
}

fn commit_menu(ui: &mut egui::Ui, snap: &RepoSnapshot, c: &Commit, actions: &mut Vec<Action>) {
    if c.is_wip() {
        if ui.button(t("Stash changes")).clicked() {
            actions.push(Action::Op(gc_git::Op::StashPush(None)));
            ui.close();
        }
        if can_stash_staged(snap) {
            stash_staged_item(ui, actions);
        }
        if can_discard_all(snap) && ui.button(t("Discard all changes…")).clicked() {
            actions.push(Action::Dialog(Dialog::DiscardAll { backup: true }));
            ui.close();
        }
        return;
    }
    if let Some(labels) = snap.refs.get(&c.id) {
        for l in labels.iter().filter(|l| l.kind != RefKind::Tag) {
            if let Some(b) = snap.branches.iter().find(|b| b.name == l.name) {
                ui.menu_button(&l.name, |ui| sidebar::branch_menu(ui, snap, b, actions));
            }
        }
        // On a commit with many tags the other commands must not run off the screen; the rest are in the TAGS section
        // and the label list.
        const MAX_TAGS: usize = 5;
        let tags: Vec<_> = labels.iter().filter(|l| l.kind == RefKind::Tag).collect();
        for l in tags.iter().take(MAX_TAGS) {
            ui.menu_button(format!("{}  {}", icons::TAG, l.name), |ui| sidebar::tag_menu(ui, snap, &l.name, c.id, actions));
        }
        if tags.len() > MAX_TAGS {
            ui.weak(format!("{}  +{}", icons::TAG, tags.len() - MAX_TAGS));
        }
        ui.separator();
    }
    let cur = snap.head_branch.as_deref().unwrap_or("HEAD");
    let sha = c.id.to_string();
    let mut item = |ui: &mut egui::Ui, text: String, a: Action| {
        if ui.button(text).clicked() {
            actions.push(a);
            ui.close();
        }
    };
    let branch = Dialog::CreateBranch {
        at: sha.clone(),
        at_label: format!("{} {}", short(c.id), c.summary),
        name: String::new(),
        checkout: true,
    };
    item(ui, t("Create branch here…").into(), Action::Dialog(branch));
    let tag = Dialog::CreateTag { at: c.id, at_label: format!("{} {}", short(c.id), c.summary), name: String::new(), message: String::new() };
    item(ui, t("Create tag here…").into(), Action::Dialog(tag));
    item(ui, t("Checkout (detached HEAD)").into(), Action::Op(gc_git::Op::CheckoutDetached(c.id)));
    item(ui, t("Compare with current files").into(), compare::with_files(c.id, format!("{} {}", short(c.id), c.summary)));
    ui.separator();

    // For merge commits it is unclear which parent to take the change against, so only those with a single parent.
    let single = c.parents.len() == 1;
    let enabled_item = |ui: &mut egui::Ui, text: String, enabled: bool, a: Action, actions: &mut Vec<Action>| {
        let r = ui.add_enabled(enabled, egui::Button::new(text)).on_disabled_hover_text(t("Not available for merge commits and the first commit."));
        if r.clicked() {
            actions.push(a);
            ui.close();
        }
    };
    enabled_item(ui, t("Cherry-pick commit").into(), single, Action::Op(Op::CherryPick(vec![c.id])), actions);
    ui.menu_button(tf!("Reset '{cur}' to this commit", cur), |ui| {
        for (label, mode) in [
            (t("Soft: keep the changes, staged"), ResetMode::Soft),
            (t("Mixed: keep the changes, unstaged"), ResetMode::Mixed),
            (t("Hard: discard all changes"), ResetMode::Hard),
        ] {
            if ui.button(label).clicked() {
                let op = Op::Reset { to: c.id, mode };
                // A hard reset deletes uncommitted changes; Undo can't bring them back.
                actions.push(if mode == ResetMode::Hard && snap.has_wip() {
                    Action::Dialog(Dialog::ConfirmDiscard { what: t("Your uncommitted changes").into(), op })
                } else {
                    Action::Op(op)
                });
                ui.close();
            }
        }
    });
    if c.parents.len() > 1 {
        enabled_item(ui, t("Revert merge…").into(), true, Action::StartRevertMerge(c.id), actions);
    } else {
        enabled_item(ui, t("Revert commit").into(), single, Action::Op(Op::Revert(vec![c.id])), actions);
    }
    if snap.has_wip() {
        let blocked = add_to_commit_blocked(snap, c.id);
        let mut r = ui.add_enabled(blocked.is_none(), egui::Button::new(t("Add staged changes to this commit")));
        if let Some(why) = blocked {
            r = r.on_disabled_hover_text(why);
        } else if is_pushed(snap, c.id) {
            r = r.on_hover_text(t("This commit is already pushed: after changing it you'll need to force push."));
        }
        if r.clicked() {
            actions.push(Action::Op(Op::AddToCommit(c.id)));
            ui.close();
        }
    }
    change_author::menu_item(ui, snap, &[c.id], actions);
    move_commits::menu_item(ui, snap, c.id, actions);
    drop_commits::menu_item(ui, snap, &[c.id], actions);
    ui.separator();

    let mut item = |ui: &mut egui::Ui, text: String, a: Action| {
        if ui.button(text).clicked() {
            actions.push(a);
            ui.close();
        }
    };
    item(ui, tf!("Rebase '{cur}' onto this commit", cur), Action::Op(Op::Rebase(sha.clone())));
    item(ui, t("Interactive rebase: commits after this one…").into(), Action::StartInteractive(sha.clone()));
    ui.separator();
    item(ui, t("Copy SHA").into(), Action::Copy(sha));
    web_items(ui, snap, c.id, actions);
    // What is needed only now and then, so that the menu stays short.
    ui.menu_button(t("More"), |ui| {
        push_item(ui, snap, c.id, actions);
        if ui.button(tf!("Pick out the commits of {name}", name = c.author)).clicked() {
            actions.push(Action::PickAuthor(Some(c.id)));
            ui.close();
        }
        if ui.button(t("Which branches and tags have it?")).clicked() {
            actions.push(Action::FindContaining(c.id));
            ui.close();
        }
        patch::save_item(ui, t("Save as patch…").into(), vec![c.id], c.parents.len() > 1, actions);
    });
}

/// Pushes the checked-out branch only up to this commit; nothing when there is nothing to push that way.
fn push_item(ui: &mut egui::Ui, snap: &RepoSnapshot, id: Oid, actions: &mut Vec<Action>) {
    let Some(b) = snap.current_branch() else { return };
    // Reads the history, so it is worked out once per menu and not on every frame.
    let tips: Vec<_> = snap.branches.iter().filter(|b| b.remote.is_some()).map(|b| b.target).collect();
    let key = egui::Id::unique(("push up to", id, &b.name, b.target, &b.upstream, &snap.remotes, tips));
    let plan = ui.data_mut(|d| d.get_temp_mut_or_insert_with(key, || gc_git::partial_push(&snap.workdir, &b.name, id).map_err(|e| e.message().to_owned())).clone());
    let Some(plan) = plan.transpose() else { return };
    let ready = matches!(plan, Ok(PartialPush::Ready { .. }));
    let r = ui.add_enabled(ready, egui::Button::new(t("Push up to this commit")));
    let r = match plan {
        Ok(PartialPush::Ready { to, commits }) => r.on_hover_text(tf!("Commits that go to {to}: {n}. The later ones stay on this computer.", n = commits, to)),
        Ok(PartialPush::Blocked(why)) => r.on_disabled_hover_text(t(why)),
        Err(e) => r.on_disabled_hover_text(e),
    };
    if r.clicked() {
        actions.push(Action::Op(Op::PushUpTo { branch: b.name.clone(), id }));
        ui.close();
    }
}

/// The commit's page on GitHub or Bitbucket; nothing when no remote is hosted there.
fn web_items(ui: &mut egui::Ui, snap: &RepoSnapshot, id: Oid, actions: &mut Vec<Action>) {
    // Reads the history, so it is worked out once per menu and not on every frame.
    let tips: Vec<_> = snap.branches.iter().filter(|b| b.remote.is_some()).map(|b| b.target).collect();
    let key = egui::Id::unique(("commit page", id, &snap.remotes, tips));
    let Some((host, url)) = ui.data_mut(|d| d.get_temp_mut_or_insert_with(key, || hosting::commit_page(snap, id)).clone()) else { return };
    let host = host.label();
    let mut item = |ui: &mut egui::Ui, text: String, action: fn(String) -> Action| {
        let r = ui.add_enabled(url.is_some(), egui::Button::new(text));
        let r = r.on_disabled_hover_text(tf!("No known branch on {host} contains this commit; push it or fetch first.", host));
        if r.clicked()
            && let Some(url) = &url
        {
            actions.push(action(url.clone()));
            ui.close();
        }
    };
    item(ui, t("Copy link to commit").into(), Action::Copy);
    item(ui, tf!("Open commit on {host}", host), Action::OpenUrl);
}

/// Menu for several selected commits: cherry-pick or revert them all and (if possible) combine them into one commit.
fn multi_menu(ui: &mut egui::Ui, snap: &RepoSnapshot, multi: &[Oid], actions: &mut Vec<Action>) {
    let commits: Vec<&Commit> = multi.iter().filter_map(|id| snap.index_of.get(id).map(|&r| &snap.commits[r])).collect();
    let n = commits.len();
    // For merge commits it is unclear which parent to take the change against.
    let no_merges = commits.iter().all(|c| c.parents.len() == 1);
    // From oldest to newest: git applies them in order.
    let oldest_first: Vec<Oid> = multi.iter().rev().copied().collect();
    let pick = ui.add_enabled(no_merges, egui::Button::new(tf!("Cherry-pick {n} commits", n)));
    if pick.on_disabled_hover_text(t("Not available for merge commits and the first commit.")).clicked() {
        actions.push(Action::Op(Op::CherryPick(oldest_first)));
        ui.close();
    }
    let squash = squash_plan(snap, multi);
    let tip = if squash.is_some() { "" } else { t("Only consecutive commits in the checked-out branch's history, without merges, can be squashed.") };
    let r = ui.add_enabled(squash.is_some(), egui::Button::new(tf!("Squash {n} commits", n)));
    if r.on_disabled_hover_text(tip).clicked()
        && let Some((onto, items)) = squash
    {
        actions.push(Action::Op(Op::InteractiveRebase { onto, items }));
        ui.close();
    }
    let blocked = if !no_merges {
        Some(t("Not available for merge commits and the first commit."))
    } else if snap.op != RepoOp::None || snap.conflicts() > 0 {
        Some(t("Resolve the conflicts or finish the operation in progress first."))
    } else if !change_author::in_history(ui, snap, multi) {
        Some(t("Only commits in the checked-out branch's history can be reverted."))
    } else {
        None
    };
    let r = ui.add_enabled(blocked.is_none(), egui::Button::new(tf!("Revert {n} commits", n)));
    if r.on_disabled_hover_text(blocked.unwrap_or_default()).clicked() {
        // Newest first, so that each one finds the files as it left them.
        actions.push(Action::Op(Op::Revert(multi.to_vec())));
        ui.close();
    }
    change_author::menu_item(ui, snap, multi, actions);
    drop_commits::menu_item(ui, snap, multi, actions);
    ui.separator();
    if ui.button(t("Copy SHAs")).clicked() {
        actions.push(Action::Copy(multi.iter().rev().map(Oid::to_string).collect::<Vec<_>>().join("\n")));
        ui.close();
    }
    let ids = commits.iter().rev().map(|c| c.id).collect();
    patch::save_item(ui, tf!("Save {n} commits as patch…", n), ids, commits.iter().any(|c| c.parents.len() > 1), actions);
}

/// The shortest first-parent chain back from HEAD that contains all of `set` (HEAD first). `set` must be consecutive
/// in the chain and the chain must not contain a merge; operations that rewrite history (squash, reword) need this.
fn rewrite_chain<'a>(snap: &'a RepoSnapshot, set: &[Oid]) -> Option<Vec<&'a Commit>> {
    let mut chain: Vec<&Commit> = Vec::new();
    let mut cur = snap.head_id?;
    let mut found = 0;
    while found < set.len() {
        let c = &snap.commits[*snap.index_of.get(&cur)?];
        if c.parents.len() != 1 {
            return None;
        }
        chain.push(c);
        if set.contains(&cur) {
            found += 1;
        } else if found > 0 {
            return None; // the selection isn't consecutive
        }
        cur = c.parents[0];
    }
    Some(chain)
}

/// Is `id` in HEAD's history with no merge from it up to HEAD? Unlike `rewrite_chain`, the first commit counts too.
fn linear_since(snap: &RepoSnapshot, id: Oid) -> bool {
    let mut cur = snap.head_id;
    while let Some(c) = cur.and_then(|c| snap.index_of.get(&c)).map(|&r| &snap.commits[r]) {
        if c.parents.len() > 1 {
            return false;
        }
        if c.id == id {
            return true;
        }
        cur = c.parents.first().copied();
    }
    false
}

/// Why the staged changes can't be added to this commit; `None` if they can.
fn add_to_commit_blocked(snap: &RepoSnapshot, id: Oid) -> Option<&'static str> {
    if snap.op != RepoOp::None || snap.conflicts() > 0 {
        Some(t("Resolve the conflicts or finish the operation in progress first."))
    } else if snap.staged.is_empty() {
        Some(t("Stage the changes you want to add first."))
    } else if snap.head_id.is_some_and(|h| snap.index_of.contains_key(&h)) && !linear_since(snap, id) {
        // With other branches in focus HEAD may not be loaded; the operation itself checks the history then.
        Some(t("Only commits in the checked-out branch's history, with no merge commit after them, can be changed."))
    } else {
        None
    }
}

fn todo(c: &Commit, action: TodoAction, message: String) -> TodoItem {
    TodoItem { action, id: c.id, summary: c.summary.clone(), message }
}

/// The rebase that combines the selected commits into one: (onto, todo list). The commits after the selection are
/// applied again unchanged; the messages are combined the way git does by default.
fn squash_plan(snap: &RepoSnapshot, multi: &[Oid]) -> Option<(String, Vec<TodoItem>)> {
    if multi.len() < 2 {
        return None;
    }
    let chain = rewrite_chain(snap, multi)?;
    let onto = chain.last()?.parents[0].to_string();
    let items = chain
        .iter()
        .rev()
        .enumerate()
        .map(|(i, c)| todo(c, if i > 0 && multi.contains(&c.id) { TodoAction::Squash } else { TodoAction::Pick }, String::new()))
        .collect();
    Some((onto, items))
}

/// Is the commit also in the upstream of the checked-out branch (rewriting it then needs a force push)?
/// The first `ahead` commits back from HEAD haven't been pushed yet; without an upstream none count as pushed.
pub fn is_pushed(snap: &RepoSnapshot, id: Oid) -> bool {
    let Some(b) = snap.branches.iter().find(|b| b.is_head && b.remote.is_none() && b.upstream.is_some()) else { return false };
    let mut cur = snap.head_id;
    for _ in 0..b.ahead {
        if cur == Some(id) {
            return false;
        }
        cur = cur.and_then(|c| snap.index_of.get(&c)).and_then(|&r| snap.commits[r].parents.first().copied());
    }
    true
}

/// The operation that changes a commit's message: for HEAD amend only the message, otherwise a rebase that rewords
/// that commit (the later ones are applied again unchanged). `None` if the history can't be rewritten.
pub fn reword_op(snap: &RepoSnapshot, id: Oid, message: String) -> Option<Op> {
    if snap.head_id == Some(id) {
        return Some(Op::RewordHead(message));
    }
    let chain = rewrite_chain(snap, &[id])?;
    let onto = chain.last()?.parents[0].to_string();
    let mut message = Some(message);
    let items = chain
        .iter()
        .rev()
        .map(|c| match c.id == id {
            true => todo(c, TodoAction::Reword, message.take().unwrap_or_default()),
            false => todo(c, TodoAction::Pick, String::new()),
        })
        .collect();
    Some(Op::InteractiveRebase { onto, items })
}

#[cfg(test)]
mod wip_tests {
    use gc_git::{Change, FileChange};

    #[test]
    fn counts_each_file_once() {
        let f = |path: &str, change| FileChange { path: path.into(), change };
        let staged = [f("yeni.rs", Change::Added), f("a.rs", Change::Modified), f("eski.rs", Change::Deleted)];
        let unstaged = [f("yeni.rs", Change::Modified), f("a.rs", Change::Modified), f("b.rs", Change::Renamed), f("c.rs", Change::Conflicted)];
        assert_eq!(super::wip_counts(&staged, &unstaged), (2, 1, 1, 1));
    }
}

#[cfg(test)]
mod squash_tests {
    use gc_git::{GitEnv, Op, TodoAction};

    /// In a real repository with 4 commits (a←b←c←d=HEAD): b and c are combined, d is applied again; a selection that
    /// isn't consecutive is refused.
    #[test]
    fn plans_squash_of_consecutive_commits() {
        let dir = std::env::temp_dir().join(format!("gc-squash-plan-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let env = GitEnv { identity: Some(("t".into(), "t@example.com".into())), ..GitEnv::default() };
        gc_git::init_repo(&dir, &env).unwrap();
        for n in ["a", "b", "c", "d"] {
            std::fs::write(dir.join("f.txt"), n).unwrap();
            gc_git::run_op(&dir, &env, &Op::Commit { message: n.into(), amend: false, all: true }).unwrap();
        }
        let snap = gc_git::load(&dir, 100).unwrap();
        let id = |msg: &str| snap.commits.iter().find(|c| c.summary == msg).unwrap().id;
        let (onto, items) = super::squash_plan(&snap, &[id("c"), id("b")]).unwrap();
        assert_eq!(onto, id("a").to_string());
        let plan: Vec<(TodoAction, &str)> = items.iter().map(|i| (i.action, i.summary.as_str())).collect();
        assert_eq!(plan, [(TodoAction::Pick, "b"), (TodoAction::Squash, "c"), (TodoAction::Pick, "d")]);
        assert!(super::squash_plan(&snap, &[id("d"), id("b")]).is_none(), "arada c var");

        // Editing messages: HEAD only gets amended; an older commit is reworded and the later ones are applied
        // unchanged.
        assert!(matches!(super::reword_op(&snap, id("d"), "yeni".into()), Some(Op::RewordHead(m)) if m == "yeni"));
        let Some(Op::InteractiveRebase { onto, items }) = super::reword_op(&snap, id("b"), "yeni b".into()) else { panic!() };
        assert_eq!(onto, id("a").to_string());
        let plan: Vec<(TodoAction, &str, &str)> = items.iter().map(|i| (i.action, i.summary.as_str(), i.message.as_str())).collect();
        assert_eq!(plan, [(TodoAction::Reword, "b", "yeni b"), (TodoAction::Pick, "c", ""), (TodoAction::Pick, "d", "")]);
        assert!(!super::is_pushed(&snap, id("b")), "upstream yok");
        let _ = std::fs::remove_dir_all(&dir);
    }
}

#[cfg(test)]
mod add_to_commit_tests {
    use gc_git::{GitEnv, Op};

    #[test]
    fn offered_only_where_it_works() {
        let dir = std::env::temp_dir().join(format!("gc-add-to-commit-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let env = GitEnv { identity: Some(("t".into(), "t@example.com".into())), ..GitEnv::default() };
        gc_git::init_repo(&dir, &env).unwrap();
        let run = |op: Op| gc_git::run_op(&dir, &env, &op).unwrap();
        let commit = |n: &str| {
            std::fs::write(dir.join(n), n).unwrap();
            run(Op::Commit { message: n.into(), amend: false, all: true });
            gc_git::load(&dir, 100).unwrap().head_id.unwrap()
        };
        let blocked = |id| super::add_to_commit_blocked(&gc_git::load(&dir, 100).unwrap(), id).unwrap_or("");
        let first = commit("a");
        let main = gc_git::load(&dir, 100).unwrap().head_branch.unwrap();
        run(Op::CreateBranch { name: "side".into(), at: "HEAD".into(), checkout: true });
        let side = commit("s");
        run(Op::Checkout(main));
        let last = commit("b");

        std::fs::write(dir.join("new"), "new").unwrap();
        assert!(blocked(last).starts_with("Stage the changes"));
        run(Op::StageAll);
        assert_eq!((blocked(first), blocked(last)), ("", ""));
        assert!(blocked(side).starts_with("Only commits"));
        run(Op::CreateBranch { name: "old".into(), at: first.to_string(), checkout: false });
        let focused = gc_git::load_focused(&dir, 100, &["refs/heads/old".into()]).unwrap();
        assert_eq!(super::add_to_commit_blocked(&focused, first), None, "HEAD is out of focus");

        run(Op::Commit { message: "new".into(), amend: false, all: true });
        run(Op::Merge("side".into()));
        std::fs::write(dir.join("new"), "newer").unwrap();
        run(Op::StageAll);
        let merge = gc_git::load(&dir, 100).unwrap().head_id.unwrap();
        for id in [first, side, last, merge] {
            assert!(blocked(id).starts_with("Only commits"));
        }
        let _ = std::fs::remove_dir_all(&dir);
    }
}

#[cfg(test)]
mod expand_refs_tests {
    use super::*;
    use gc_git::GitEnv;

    /// Two branches on the same commit: hovering opens the list, clicking the second one checks it out once; leaving
    /// closes it.
    #[test]
    fn opens_on_hover_and_checks_out_on_click() {
        let dir = std::env::temp_dir().join(format!("gc-expand-refs-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let env = GitEnv { identity: Some(("t".into(), "t@example.com".into())), ..GitEnv::default() };
        gc_git::init_repo(&dir, &env).unwrap();
        std::fs::write(dir.join("f.txt"), "a").unwrap();
        let run = |op: Op| gc_git::run_op(&dir, &env, &op).unwrap();
        run(Op::Commit { message: "a".into(), amend: false, all: true });
        run(Op::CreateBranch { name: "diger".into(), at: "HEAD".into(), checkout: false });
        let snap = gc_git::load(&dir, 10).unwrap();
        let _ = std::fs::remove_dir_all(&dir);

        let ctx = egui::Context::default();
        let mut row = Rect::NOTHING;
        let mut frame = |events: Vec<egui::Event>| {
            let mut actions = Vec::new();
            let mut open = false;
            let input = egui::RawInput { screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(800.0, 600.0))), events, ..Default::default() };
            ctx.run_ui(input, |ui| {
                let (rect, resp) = ui.allocate_exact_size(vec2(600.0, ROW_H), Sense::click_and_drag());
                row = rect;
                let refs = (rect.left(), rect.left() + 200.0);
                open = expand_refs(ui, &snap, &snap.commits[0], &resp, refs, false, Color32::RED, &mut actions);
            })
            .drop_without_applying_deltas();
            (open, actions, row)
        };
        let button = |pos, pressed| egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed, modifiers: Default::default() };

        let (open, _, row) = frame(vec![]);
        assert!(!open);
        let first = pos2(row.left() + 20.0, row.center().y);
        for _ in 0..3 {
            frame(vec![egui::Event::PointerMoved(first)]);
        }
        let second = first + vec2(0.0, 24.0);
        assert!(!row.contains(second), "ikinci satır commit satırının dışında");
        assert!(frame(vec![egui::Event::PointerMoved(second)]).0);
        let mut ops = Vec::new();
        for pressed in [true, false, true, false] {
            ops.extend(frame(vec![button(second, pressed)]).1);
        }
        assert!(matches!(&ops[..], [Action::Op(Op::Checkout(b))] if b == "diger"), "{} işlem", ops.len());

        let away = pos2(500.0, 400.0);
        frame(vec![egui::Event::PointerMoved(away)]);
        assert!(!frame(vec![egui::Event::PointerMoved(away)]).0);
    }
}

#[cfg(test)]
mod web_items_tests {
    use super::*;

    /// Clicks the `n`-th entry and returns what it asked for.
    fn click(snap: &RepoSnapshot, id: Oid, n: usize) -> Vec<Action> {
        let ctx = egui::Context::default();
        let spacing = ctx.global_style().spacing.clone();
        let pos = pos2(20.0, 9.0 + n as f32 * (spacing.interact_size.y + spacing.item_spacing.y));
        let mut actions = Vec::new();
        let press = |pressed| egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed, modifiers: Default::default() };
        for events in [vec![], vec![egui::Event::PointerMoved(pos)], vec![press(true)], vec![press(false)]] {
            let input = egui::RawInput { screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(600.0, 200.0))), events, ..Default::default() };
            ctx.run_ui(input, |ui| web_items(ui, snap, id, &mut actions)).drop_without_applying_deltas();
        }
        actions
    }

    #[test]
    fn copies_or_opens_the_page_only_once_pushed() {
        let dir = std::env::temp_dir().join(format!("gc-web-items-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let env = gc_git::GitEnv { identity: Some(("t".into(), "t@example.com".into())), ..Default::default() };
        gc_git::init_repo(&dir, &env).unwrap();
        std::fs::write(dir.join("a"), "a").unwrap();
        gc_git::run_op(&dir, &env, &Op::Commit { message: "a".into(), amend: false, all: true }).unwrap();
        let git = |args: &[&str]| {
            let mut cmd = env.command(&dir, false);
            cmd.args(args);
            assert!(gc_git::run(cmd, None).unwrap().ok);
            gc_git::load(&dir, 10).unwrap()
        };
        let snap = git(&["remote", "add", "origin", "https://github.com/me/app.git"]);
        let id = snap.head_id.unwrap();
        assert!(click(&snap, id, 0).is_empty() && click(&snap, id, 1).is_empty());

        let snap = git(&["update-ref", "refs/remotes/origin/main", &id.to_string()]);
        let page = format!("https://github.com/me/app/commit/{id}");
        assert!(matches!(&click(&snap, id, 0)[..], [Action::Copy(url)] if *url == page));
        assert!(matches!(&click(&snap, id, 1)[..], [Action::OpenUrl(url)] if *url == page));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
