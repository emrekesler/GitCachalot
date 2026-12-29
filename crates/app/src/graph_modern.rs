//! Virtualized history view. Branch labels, graph and commit message are laid out from left to right.

use eframe::egui::{self, pos2, vec2, Align2, Color32, FontId, Painter, Pos2, Rect, Sense, Stroke};
use eframe::epaint::text::{LayoutJob, TextWrapping};
use gc_git::{short, Commit, Oid, RefKind, RefLabel, RepoSnapshot};
use gc_graph::Row;

use crate::app::Action;
use super::{cell, column_widths, handle_row, list_area, resize_columns, scroll_offset, text_painter, wip_cell, ColWidths};
use crate::author_filter::AuthorFilter;
use crate::avatar::{self, Avatars};
use crate::i18n::t;

use crate::theme::{self, icons};

const ROW_H: f32 = 32.0;
const ROW_INNER: f32 = 22.0;
const HEADER_H: f32 = 34.0;
const LANE_W: f32 = 21.0;
const FONT: f32 = 13.0;

/// In a narrow window, make room for the message and the branch labels first.
struct Cols {
    refs: (f32, f32),
    graph: (f32, f32),
    msg: (f32, f32),
    author: (f32, f32),
    date: (f32, f32),
    sha: (f32, f32),
}

const MSG_MIN: f32 = 140.0;

#[test]
fn history_columns_and_branch_targets() {
    for width in [200.0, 280.0, 420.0, 880.0, 1200.0] {
        for lanes in [1, 2, 3, 12, 15, 24, 80] {
            let rect = Rect::from_min_size(pos2(250.0, 0.0), vec2(width, ROW_H));
            let c = Cols::new(rect, lanes, &[0.0; 5]);
            assert!(c.lane_x(0) >= c.graph.0 + 12.0);
            for i in 1..lanes {
                assert!((c.lane_x(i) - c.lane_x(i - 1) - LANE_W).abs() < 0.001);
            }
            let mut end = rect.left();
            for (left, right) in [c.refs, c.graph, c.msg, c.author, c.date, c.sha] {
                assert!(end <= left && left <= right);
                end = right;
            }
            assert_eq!(end, rect.right());
            assert_eq!(c.refs.0, rect.left());
            assert_eq!(c.refs.1, c.graph.0);
            assert!(!(c.refs.0..c.refs.1).contains(&c.lane_x(0)));
            assert!(!(c.refs.0..c.refs.1).contains(&c.msg.0));
            assert!((c.refs.0..c.refs.1).contains(&c.refs.0));
            assert!(!(c.refs.0..c.refs.1).contains(&c.author.0));
        }
    }
}

impl Cols {
    fn new(rect: Rect, lanes: usize, widths: &ColWidths) -> Self {
        // The number of lanes only determines the automatic column width.
        let gaps = lanes.saturating_sub(1) as f32;
        let graph = (34.0 + gaps * LANE_W).clamp(54.0, (rect.width() * 0.32).max(54.0));
        let mut budget = rect.width() - graph - MSG_MIN - 10.0;
        let refs = (budget * 0.54).clamp(if rect.width() >= 370.0 { 98.0 } else { 72.0 }, 214.0);
        budget -= refs;
        let date = if budget >= 150.0 { 150.0 } else if budget >= 92.0 { 92.0 } else { 0.0 };
        budget -= date;
        let author = if budget >= 150.0 { 150.0 } else if budget >= 34.0 { 34.0 } else { 0.0 };
        let sha = if budget - author >= 76.0 { 76.0 } else { 0.0 };
        let [refs, graph, author, date, sha] = column_widths(rect.width(), widths,
            [refs, graph, author, date, sha], [72.0, 54.0, 34.0, 60.0, 16.0]);
        let l = rect.left();
        let refs = (l, l + refs);
        let graph = (refs.1, refs.1 + graph);
        let sha = (rect.right() - sha, rect.right());
        let date = (sha.0 - date, sha.0);
        let author = (date.0 - author, date.0);
        Cols { refs, graph, msg: (graph.1 + 10.0, author.0), author, date, sha }
    }

    fn lane_x(&self, col: usize) -> f32 {
        self.graph.0 + 17.0 + LANE_W * col as f32
    }
}

struct View<'a> {
    snap: &'a RepoSnapshot,
}

impl View<'_> {
    fn graph(&self) -> &gc_graph::Layout {
        self.snap.time_graph.as_ref().unwrap_or(&self.snap.graph)
    }

    // The row above a vertical lane may not be that lane's commit.
    // Find the actual child and parent position that start the edge under the cursor.
    fn hit(&self, row: usize, cols: &Cols, x: f32, y: f32) -> Option<(usize, Option<usize>)> {
        let rows = &self.graph().rows;
        let g = &rows[row];
        if x < cols.graph.0 {
            return (self.snap.refs.contains_key(&self.snap.commits[row].id) || g.outgoing.len() > 1)
                .then_some((row, (g.outgoing.len() > 1).then_some(1)));
        }
        if x >= cols.graph.1 { return None; }
        if (x - cols.lane_x(g.col)).abs() < 8.0 {
            return Some((row, (g.outgoing.len() > 1).then_some(1)));
        }
        let lane = ((x - cols.lane_x(0)) / LANE_W).round().max(0.0) as usize;
        let near = (cols.lane_x(lane) - x).abs() < 5.0;
        if g.outgoing.len() > 1 && (y.abs() < 5.0 || y > 0.0 && near && g.outgoing.contains(&lane)) {
            let nearest = g.outgoing.iter().enumerate().skip(1)
                .min_by(|(_, a), (_, b)| (cols.lane_x(**a) - x).abs().total_cmp(&(cols.lane_x(**b) - x).abs()));
            if let Some((slot, &k)) = nearest {
                let (a, b) = (cols.lane_x(g.col), cols.lane_x(k));
                if x >= a.min(b) - 5.0 && x <= a.max(b) + 5.0 { return Some((row, Some(slot))); }
            }
        }
        if near && (g.pass.contains(&lane) || g.incoming.contains(&lane)) {
            for r in (0..row).rev() {
                if let Some(slot) = rows[r].outgoing.iter().position(|&k| k == lane) {
                    return Some((r, (slot > 0).then_some(slot)));
                }
                if !rows[r].pass.contains(&lane) { break; }
            }
        }
        None
    }

    fn route(&self, (i, slot): (usize, Option<usize>)) -> Option<Route> {
        if self.snap.commits[i].is_wip() { return None; }
        let trace = self.snap.history.trace(i, slot)?;
        let rows = &self.graph().rows;
        let mut segments = Vec::with_capacity(trace.edges.len());
        for &(child, s, parent) in &trace.edges {
            segments.push((child, parent, rows[child].outgoing[s]));
        }
        let lane = segments.first().map_or(rows[trace.tip].col, |e| e.2);
        Some(Route { trace, segments, color: lane_color(lane) })
    }
}

struct Route {
    trace: gc_graph::Trace,
    // Visual start row, end row and the column of the actual parent edge.
    segments: Vec<(usize, usize, usize)>,
    color: Color32,
}

#[derive(Default)]
struct Focus {
    incoming: Option<usize>,
    outgoing: Option<usize>,
    pass: Option<usize>,
    color: Option<Color32>,
    node: bool,
    preview: bool,
}

impl Route {
    fn focus(&self, row: usize, preview: bool) -> Focus {
        let mut focus = Focus { color: Some(self.color), preview, node: row == self.trace.tip, ..Default::default() };
        let first = self.segments.partition_point(|&(_, end, _)| end < row);
        for &(start, end, lane) in self.segments[first..].iter().take_while(|&&(start, _, _)| start <= row) {
            if start == row {
                focus.outgoing = Some(lane);
                focus.node = true;
            } else if end == row {
                focus.incoming = Some(lane);
                focus.node = true;
            } else {
                focus.pass = Some(lane);
            }
        }
        focus
    }
}

pub(crate) fn show(
    ui: &mut egui::Ui,
    snap: &RepoSnapshot,
    tab: &mut crate::app::RepoTab,
    widths: &mut ColWidths,
    avatars: &mut Avatars,
    actions: &mut Vec<Action>,
) {
    let v = View { snap };
    let graph = v.graph();
    if let Some(row) = header(ui, graph.max_cols, widths, snap, &mut tab.authors, avatars) {
        tab.scroll_to = Some(row);
    }
    let n = snap.commits.len();
    ui.spacing_mut().item_spacing = vec2(0.0, 0.0);
    let footer = if n > 0 { 54.0 } else { 0.0 };
    let height = (ui.available_height() - footer).max(ROW_H);
    let mut area = list_area(("new_graph", tab.id), &snap.focused_refs).max_height(height);
    if let Some(index) = tab.scroll_to.take().filter(|&i| i < n) {
        area = area.vertical_scroll_offset(scroll_offset(index, n, ROW_H, height));
    }
    let selected = tab.selected.and_then(|id| snap.index_of.get(&id).copied()).map(|i| {
        let slot = tab.merge_parent.filter(|(id, _)| Some(*id) == tab.selected).map_or(1, |(_, s)| s);
        (i, (snap.commits[i].parents.len() > 1).then_some(slot))
    });
    let mut route = None;
    let keep_in_view = tab.keep_in_view.take();
    area.show_rows(ui, ROW_H, n, |ui, range| {
        if let Some(row) = keep_in_view {
            crate::arrow_keys::keep_in_view(ui, row, range.start, ROW_H);
        }
        let cols = Cols::new(ui.available_rect_before_wrap(), graph.max_cols, widths);
        let pointer = ui.input(|i| i.pointer.hover_pos()).filter(|p| ui.clip_rect().contains(*p));
        let mut hovered_row = None;
        let hit = pointer.and_then(|pos| {
            let offset = (pos.y - ui.cursor().top()) / ROW_H;
            let row = range.start + offset.floor() as usize;
            if offset < 0.0 || !range.contains(&row) { return None; }
            hovered_row = Some(row);
            v.hit(row, &cols, pos.x, (offset.fract() - 0.5) * ROW_H)
        });
        route = hit.or(selected).and_then(|pick| v.route(pick));
        for i in range.clone() {
            let focus = route.as_ref().map(|r| r.focus(i, hit.is_some())).unwrap_or_default();
            let commit = &snap.commits[i];
            let pick = hit.filter(|_| hovered_row == Some(i));
            let faded = tab.search.as_ref().is_some_and(|s| s.fades(i)) || tab.authors.fades(commit);
            if row(ui, snap, commit, &graph.rows[i], &cols, &focus, &tab.multi, tab.selected, faded, &tab.ui.summary, avatars, actions, pick) {
                tab.merge_parent = pick.and_then(|(j, slot)| slot.map(|s| (snap.commits[j].id, s)));
            }
        }
        if range.end >= n && snap.has_more { actions.push(Action::LoadMore); }
    });
    if n > 0 {
        route_bar(ui, &v, tab, route.as_ref(), footer);
    }
}

// This is a ref that points to the same first-parent line today. Git doesn't keep the old branch name. If there are
// several different candidates, show only the SHA.
fn line_name(snap: &RepoSnapshot, i: usize) -> Option<&str> {
    let tip = snap.history.tips[i]?;
    let labels = snap.refs.get(&snap.commits[tip].id)?;
    let mut names = labels.iter().filter_map(|l| match l.kind {
        RefKind::Tag => None,
        RefKind::Local => Some(l.name.as_str()),
        RefKind::Remote => Some(l.name.split_once('/').map_or(l.name.as_str(), |(_, tail)| tail)),
    });
    let name = names.next()?;
    names.all(|n| n == name).then_some(name)
}

fn leaf(name: &str) -> &str {
    name.rsplit('/').next().unwrap_or(name)
}

fn route_bar(ui: &mut egui::Ui, v: &View<'_>, tab: &mut crate::app::RepoTab, route: Option<&Route>, height: f32) {
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), height), Sense::hover());
    let p = ui.painter_at(rect);
    let theme = theme::c();
    p.rect_filled(rect, 0.0, theme.header);
    p.hline(rect.x_range(), rect.top(), Stroke::new(1.0, theme.border));
    let Some(r) = route else {
        let hint = if tab.selected.and_then(|id| v.snap.index_of.get(&id)).is_some_and(|&i| v.snap.commits[i].parents.len() > 1) {
            t("Merge parent outside loaded history")
        } else { t("Hover a line or select a commit to trace its history") };
        p.text(rect.center(), Align2::CENTER_CENTER, hint, FontId::proportional(12.0), theme.text_dim);
        return;
    };
    let trace = &r.trace;
    let snap = v.snap;
    let top = rect.top();
    let mut right = rect.right();
    if let Some(m) = trace.merge && snap.commits[m].parents.len() > 2 {
        let count = snap.commits[m].parents.len() - 1;
        let slot = trace.edges[0].1;
        let cycle = Rect::from_center_size(pos2(right - 30.0, rect.center().y), vec2(52.0, 26.0));
        let resp = ui.interact(cycle, ui.scope_id().with("cycle_source"), Sense::click())
            .on_hover_cursor(egui::CursorIcon::PointingHand).on_hover_text(t("Next merged parent"));
        p.rect_filled(cycle, 5.0, theme.panel_hi);
        p.text(cycle.center(), Align2::CENTER_CENTER, format!("{slot}/{count} {}", icons::CARET_RIGHT), FontId::proportional(12.0), theme.accent);
        if resp.clicked() {
            tab.merge_parent = Some((snap.commits[m].id, slot % count + 1));
        }
        right -= 58.0;
    }
    let stops = [
        (if trace.merge.is_some() { t("Common ancestor") } else { t("Base commit") }, trace.base, icons::GIT_COMMIT),
        (if trace.merge.is_some() { t("Merged tip") } else { t("Branch tip") }, Some(trace.tip), icons::GIT_BRANCH),
        (t("Merge into"), trace.merge, icons::GIT_MERGE),
    ];
    let count = if trace.merge.is_some() { 3 } else { 2 };
    let width = (right - rect.left()) / count as f32;
    for (n, (title, index, icon)) in stops.into_iter().take(count).enumerate() {
        let left = rect.left() + width * n as f32;
        let bounds = Rect::from_min_size(pos2(left + 7.0, top + 4.0), vec2((width - 14.0).max(1.0), height - 8.0));
        if n > 0 {
            p.text(pos2(left, rect.center().y), Align2::CENTER_CENTER, icons::ARROW_RIGHT, FontId::proportional(14.0), theme.text_dim);
        }
        let Some(i) = index else {
            cell(&p, (left + 14.0, left + width), rect.center().y, t("Base not in loaded history"), FontId::proportional(12.0), theme.text_dim);
            continue;
        };
        let c = &snap.commits[i];
        let sha = short(c.id);
        let date = theme::fmt_time(c.time);
        let name = (n != 0).then(|| line_name(snap, i)).flatten();
        let caption = if let Some(name) = name { format!("{title}  ·  {name}") } else { title.to_string() };
        let mut tip = format!("{caption}\n{sha}  ·  {date}\n{}", c.summary);
        if name.is_some() { tip.push_str(&format!("\n{}", t("Names show current first-parent refs"))); }
        tip.push_str(&format!("\n{}", t("Click to scroll to commit")));
        let resp = ui.interact(bounds, ui.scope_id().with(("route_stop", n)), Sense::click())
            .on_hover_cursor(egui::CursorIcon::PointingHand).on_hover_text(tip);
        if resp.hovered() { p.rect_filled(bounds, 5.0, theme.panel_hi); }
        if resp.clicked() { tab.scroll_to = Some(i); }
        let color = if n == 1 { r.color } else { lane_color(v.graph().rows[i].col) };
        let x = left + if width > 190.0 {
            p.text(pos2(left + 25.0, rect.center().y), Align2::CENTER_CENTER, icon, FontId::proportional(19.0), color);
            44.0
        } else { 13.0 };
        let span = (x, left + width - 4.0);
        let label = if width < 265.0 { name.map(leaf).unwrap_or(title) } else { &caption };
        cell(&p, span, top + 17.0, label, theme::semibold(12.5), theme.text_strong);
        let info = if width > 248.0 { format!("{sha}   ·   {date}") }
            else if width > 154.0 { date } else { format!("{}  {}", &date[..5], &date[date.len() - 5..]) };
        cell(&p, span, top + 36.0, &info, FontId::proportional(12.0), theme.text_dim);
    }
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
        // Show only the icon in narrow columns.
        let font = theme::semibold(11.0);
        let fits = p.layout_no_wrap(title.to_owned(), font.clone(), theme::c().text_dim).size().x + 16.0 < x1 - x0;
        let (x, align) = if x0 == c.refs.0 {
            (x1 - 8.0, Align2::RIGHT_CENTER)
        } else if x0 == c.graph.0 {
            ((x0 + x1) * 0.5, Align2::CENTER_CENTER)
        } else {
            (x0 + 5.0, Align2::LEFT_CENTER)
        };
        let cp = p.with_clip_rect(Rect::from_x_y_ranges(x0..=x1 - 3.0, rect.y_range()));
        cp.text(pos2(x, y), align, if fits { title } else { icon }, font, theme::c().text_dim);
    }
    authors.heading(ui, Rect::from_x_y_ranges(c.author.0..=c.author.1, rect.y_range()), theme::semibold(11.0), snap, avatars)
}

#[allow(clippy::too_many_arguments)]
fn row(
    ui: &mut egui::Ui,
    snap: &RepoSnapshot,
    c: &Commit,
    g: &Row,
    cols: &Cols,
    focus: &Focus,
    multi: &[Oid],
    selected: Option<Oid>,
    faded: bool,
    wip_summary: &str,
    avatars: &mut Avatars,
    actions: &mut Vec<Action>,
    pick: Option<(usize, Option<usize>)>,
) -> bool {
    let (rect, resp) = ui.allocate_exact_size(vec2(ui.available_width(), ROW_H), Sense::click_and_drag());
    let p = ui.painter_at(rect);
    let color = lane_color(g.col);
    let node = pos2(cols.lane_x(g.col), rect.center().y);
    let is_sel = if multi.is_empty() { selected == Some(c.id) } else { multi.contains(&c.id) };
    let tp = text_painter(&p, faded && !is_sel);

    let track = Rect::from_x_y_ranges(cols.graph.0..=cols.graph.1, rect.y_range());
    if is_sel {
        p.rect_filled(rect.shrink2(vec2(4.0, 1.0)), 7.0, theme::c().row_selected);
        p.vline(rect.left() + 5.0, rect.y_range().shrink(7.0), Stroke::new(3.0, theme::c().accent));
    } else if focus.node {
        p.rect_filled(rect.shrink2(vec2(4.0, 1.0)), 5.0, focus.color.unwrap_or(color).gamma_multiply(0.09));
    } else if resp.hovered() {
        p.rect_filled(rect.shrink2(vec2(4.0, 1.0)), 7.0, theme::c().row_hover);
    }
    let labels = snap.refs.get(&c.id);
    let rp = tp.with_clip_rect(Rect::from_x_y_ranges(cols.refs.0..=cols.refs.1 - 2.0, rect.y_range()));
    let gp = p.with_clip_rect(track);
    if let Some(labels) = labels {
        let inner = rect.shrink2(vec2(0.0, (ROW_H - ROW_INNER) / 2.0));
        draw_refs(&rp, inner, cols, labels, color);
        gp.hline(track.left()..=node.x, node.y, Stroke::new(if focus.node { 1.8 } else { 1.0 }, if theme::c().dark { color } else { color.gamma_multiply(0.60) }));
    } else if c.parents.len() > 1 {
        merge_label(&rp, rect, snap, c, g, cols);
        if resp.hover_pos().is_some_and(|pos| pos.x < cols.refs.1) {
            resp.clone().on_hover_text(t("Names show current first-parent refs"));
        }
    }
    let bg = if is_sel { theme::c().row_selected } else if resp.hovered() { theme::c().row_hover } else { theme::c().bg };
    draw_edges(&gp, g, rect, cols, focus, bg);
    if focus.node && !is_sel && (labels.is_some() || g.incoming.len() > 1 || g.outgoing.len() > 1) {
        gp.circle_stroke(node, 10.0, Stroke::new(1.6, focus.color.unwrap_or(color)));
    }
    draw_node(&gp, c, node, color, labels.is_some(), is_sel, bg);

    let y = rect.center().y;
    let text = if is_sel { theme::c().selected_text } else { theme::c().text };
    let dim = if is_sel { theme::c().selected_text } else { theme::c().text_dim };
    let body = FontId::proportional(FONT);
    if c.is_wip() {
        wip_cell(&tp, cols.msg, y, body, (text, dim), wip_summary, snap);
    } else {
        let title = if is_sel { theme::semibold(FONT) } else { body.clone() };
        cell(&tp, cols.msg, y, &c.summary, title, text);
        if cols.author.1 - cols.author.0 >= 30.0 {
            let url = avatars.url(ui.ctx(), &c.email, c.id);
            let r = Rect::from_center_size(pos2(cols.author.0 + 16.0, y), vec2(22.0, 22.0));
            ui.set_opacity(tp.opacity());
            avatar::paint(ui, r, url.as_deref(), &c.author, color);
            ui.set_opacity(p.opacity());
            if cols.author.1 - cols.author.0 >= 60.0 {
                cell(&tp, (cols.author.0 + 34.0, cols.author.1), y, &c.author, FontId::proportional(13.0), dim);
            }
        }
        let date = theme::fmt_time(c.time);
        if cols.date.1 - cols.date.0 < 150.0 {
            let short = format!("{} {}", &date[..5], &date[date.len() - 5..]);
            cell(&tp, cols.date, y, &short, FontId::proportional(12.0), dim);
        } else {
            cell(&tp, cols.date, y, &date, body, dim);
        }
        cell(&tp, cols.sha, y, &short(c.id), FontId::monospace(13.0), dim);
    }

    if let Some((i, _)) = pick {
        resp.clone().on_hover_cursor(egui::CursorIcon::PointingHand);
        if resp.clicked() && snap.commits[i].id != c.id {
            actions.push(super::select_action(ui, snap.commits[i].id));
            return true;
        }
    }
    handle_row(ui, snap, c, &resp, cols.refs, true, color, multi, actions);
    resp.clicked()
}

/// Show a local and a remote branch of the same name in a single label.
fn draw_refs(p: &Painter, rect: Rect, cols: &Cols, labels: &[RefLabel], color: Color32) {
    let remote_short = |l: &RefLabel| l.name.split_once('/').map(|(_, n)| n.to_owned());
    let mut shown: Vec<String> = Vec::new();
    for l in labels {
        let text = match l.kind {
            RefKind::Local => {
                let also_remote = labels.iter().any(|r| r.kind == RefKind::Remote && remote_short(r).as_deref() == Some(&l.name));
                format!(
                    "{}{}{}",
                    if l.is_head { format!("{} ", icons::CHECK) } else { format!("{} ", icons::GIT_BRANCH) },
                    l.name,
                    if also_remote { format!(" {}", icons::CLOUD) } else { String::new() }
                )
            }
            RefKind::Remote => {
                if labels.iter().any(|x| x.kind == RefKind::Local && remote_short(l).as_deref() == Some(&x.name)) {
                    continue;
                }
                // Same name whether checked out or not; the cloud icon tells that it is remote.
                format!("{}  {}", icons::CLOUD, remote_short(l).unwrap_or_else(|| l.name.clone()))
            }
            RefKind::Tag => format!("{} {}", icons::TAG, l.name),
        };
        shown.push(text);
    }
    let Some(first) = shown.first() else { return };
    let first = if cols.refs.1 - cols.refs.0 < 128.0 { leaf(&labels[0].name) } else { first.as_str() };
    let extra = shown.len() - 1;
    let y = rect.center().y;
    let extra_w = if extra > 0 { 26.0 } else { 0.0 };
    let head = labels[0].is_head;
    let font = if head { theme::semibold(12.0) } else { FontId::proportional(12.0) };
    let mut job = LayoutJob::simple_singleline(first.to_owned(), font, if head { theme::lane_ink(color) } else { color });
    let max_width = (cols.refs.1 - cols.refs.0 - 28.0 - extra_w).max(10.0);
    job.wrap = TextWrapping { max_width, max_rows: 1, break_anywhere: true, overflow_character: Some('…') };
    let galley = p.layout_job(job);
    let right = cols.refs.1 - 6.0;
    let size = vec2(galley.size().x + 16.0, rect.height());
    let pill = Rect::from_min_size(pos2(right - size.x, rect.top()), size);
    p.rect_filled(pill, 6.0, if head { color } else { color.gamma_multiply(if theme::c().dark { 0.18 } else { 0.12 }) });
    p.galley(pos2(pill.left() + 8.0, y - galley.size().y / 2.0), galley, color);
    if extra > 0 {
        p.text(pos2(pill.left() - 5.0, y), Align2::RIGHT_CENTER, format!("+{extra}"), FontId::proportional(12.0), theme::c().text_dim);
    }
}

fn lane_color(k: usize) -> Color32 {
    let base = theme::lane(k);
    if k < 10 || theme::c().dark { return base; }
    // With more than ten lanes at the same time, delay the exact repetition of neighbouring tones.
    let next = theme::lane(k + 3 + (k / 10) % 5);
    let mix = |a: u8, b: u8| ((a as u16 * 2 + b as u16) / 3) as u8;
    Color32::from_rgb(mix(base.r(), next.r()), mix(base.g(), next.g()), mix(base.b(), next.b()))
}

fn merge_label(p: &Painter, rect: Rect, snap: &RepoSnapshot, c: &Commit, g: &Row, cols: &Cols) {
    let y = rect.center().y;
    let dest = snap.index_of[&c.id];
    let src = c.parents[1];
    let name = |id| snap.index_of.get(&id).and_then(|&i| line_name(snap, i)).map(str::to_owned).unwrap_or_else(|| short(id));
    let target = line_name(snap, dest).map(str::to_owned).unwrap_or_else(|| short(c.id));
    let mut source = name(src);
    if cols.refs.1 - cols.refs.0 < 178.0 { source = leaf(&source).to_owned(); }
    if c.parents.len() > 2 { source.push_str(&format!(" +{}", c.parents.len() - 2)); }
    let color = lane_color(g.outgoing[1]);
    let width = cols.refs.1 - cols.refs.0;
    let font = FontId::proportional(12.0);
    let right = cols.refs.1 - 8.0;
    let w = p.layout_no_wrap(target.clone(), font.clone(), lane_color(g.col)).size().x.min(width * 0.35);
    let arrow = right - w - 14.0;
    let end = if width > 124.0 {
        cell(p, (right - w, right + 11.0), y, &target, font.clone(), lane_color(g.col));
        p.text(pos2(arrow, y), Align2::CENTER_CENTER, icons::ARROW_RIGHT, FontId::proportional(13.0), theme::c().text_dim);
        arrow - 9.0
    } else { right };
    let mut job = LayoutJob::simple_singleline(source, font, color);
    job.wrap = TextWrapping { max_width: (end - cols.refs.0 - 10.0).max(10.0), max_rows: 1, break_anywhere: true, overflow_character: Some('…') };
    let label = p.layout_job(job);
    p.galley(pos2(end - label.size().x, y - label.size().y * 0.5), label, color);
}

fn draw_edges(p: &Painter, g: &Row, rect: Rect, cols: &Cols, f: &Focus, bg: Color32) {
    let node = pos2(cols.lane_x(g.col), rect.center().y);
    let stroke = |k, active| {
        if active { return Stroke::new(3.3, f.color.unwrap_or_else(|| lane_color(k))); }
        let opacity = if theme::c().dark {
            if f.preview { 0.62 } else { 1.0 }
        } else if f.preview { 0.28 } else if f.color.is_some() { 0.71 } else { 0.87 };
        let width = if k == 0 { 2.3 } else { 1.95 };
        Stroke::new(width, lane_color(k).gamma_multiply(opacity))
    };
    for &k in &g.pass {
        let x = cols.lane_x(k);
        if f.pass != Some(k) { p.vline(x, rect.y_range(), stroke(k, false)); }
    }
    // Main line and side connections. The selected edge is drawn last.
    for (lanes, y, focus) in [(&g.incoming, rect.top(), f.incoming), (&g.outgoing, rect.bottom(), f.outgoing)] {
        for &k in lanes.iter().filter(|&&k| Some(k) != focus).chain(lanes.iter().filter(|&&k| Some(k) == focus)) {
            let end = pos2(cols.lane_x(k), y);
            let active = Some(k) == focus;
            let st = stroke(k, active);
            if k == g.col {
                p.line_segment([node, end], st);
                continue;
            }
            let path = super::elbow(node, end);
            // Use a single unbroken path. Draw a thin gap behind it only at crossings.
            if (lanes.len() <= 2 || active) && k.abs_diff(g.col) > 1 {
                p.add(egui::Shape::line(path.clone(), Stroke::new(st.width + 3.0, bg)));
            }
            p.add(egui::Shape::line(path, st));
        }
    }
    // The highlighted line must not get lost under the other edges that cross it.
    if let Some(k) = f.pass {
        let x = cols.lane_x(k);
        let st = stroke(k, true);
        p.vline(x, rect.y_range(), Stroke::new(6.0, bg));
        p.vline(x, rect.y_range(), Stroke::new(8.0, st.color.gamma_multiply(0.13)));
        p.vline(x, rect.y_range(), st);
    }
}

fn draw_node(p: &Painter, c: &Commit, center: Pos2, color: Color32, referenced: bool, selected: bool, bg: Color32) {
    let merge = c.parents.len() > 1;
    let radius = if merge { 8.0 } else if referenced || selected || c.is_wip() { 6.0 } else { 4.5 };
    p.circle_filled(center, radius + 1.4, bg);
    if selected {
        p.circle_stroke(center, radius + 3.0, Stroke::new(1.6, color));
    }
    if c.is_wip() {
        p.circle_stroke(center, radius, Stroke::new(1.5, color));
        for v in [vec2(3.0, 0.0), vec2(0.0, 3.0)] {
            p.line_segment([center - v, center + v], Stroke::new(1.5, color));
        }
    } else if merge {
        p.circle_filled(center, radius, color);
        p.text(center, Align2::CENTER_CENTER, icons::GIT_MERGE, FontId::proportional(12.5), theme::lane_ink(color));
    } else {
        p.circle_filled(center, radius, color);
        if referenced { p.circle_filled(center, 2.3, theme::c().bg); }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn narrowing_the_modern_graph_only_changes_the_clip_boundary() {
        let rect = Rect::from_min_size(pos2(242.0, 0.0), vec2(1318.0, ROW_H));
        let narrow = Cols::new(rect, 15, &[214.0, 164.0, 0.0, 0.0, 0.0]);
        let wide = Cols::new(rect, 15, &[214.0, 410.0, 0.0, 0.0, 0.0]);
        for i in 0..15 {
            assert_eq!(narrow.lane_x(i), wide.lane_x(i));
        }
        assert!(narrow.lane_x(8) > narrow.graph.1);
        assert!(wide.lane_x(8) < wide.graph.1);
    }

    #[test]
    fn custom_columns_fit_both_graphs_and_keep_saved_values() {
        let widths = [160.0, 250.0, 90.0, 120.0, 36.0];
        let rect = Rect::from_min_size(pos2(242.0, 0.0), vec2(1318.0, ROW_H));
        let new = Cols::new(rect, 15, &widths);
        let classic = super::super::Cols::new(rect, 15, &widths);
        assert_eq!([new.refs, new.graph, new.author, new.date, new.sha], [classic.refs, classic.graph, classic.author, classic.date, classic.sha]);
        assert_eq!([new.refs, new.graph, new.author, new.date, new.sha].map(|(a,b)| b-a), widths);
        for w in [200.0, 420.0, 850.0, 1318.0] {
            for saved in [[16.0; 5], [900.0; 5], widths] {
                let c = Cols::new(rect.with_max_x(rect.left() + w), 15, &saved);
                let mut x = rect.left();
                for (left, right) in [c.refs, c.graph, c.msg, c.author, c.date, c.sha] {
                    assert!(left >= x && right >= left);
                    x = right;
                }
                assert_eq!(x, rect.left() + w);
                assert_eq!(c.lane_x(1) - c.lane_x(0), LANE_W);
                if saved[1] == 16.0 { assert!(c.lane_x(1) > c.graph.1); }
            }
        }
    }

    #[test]
    fn focus_ends_at_base_even_when_column_is_reused() {
        let r = Route {
            trace: gc_graph::Trace { merge: Some(0), base: Some(6), tip: 2, edges: vec![(0, 1, 2), (2, 0, 6)] },
            segments: vec![(0, 2, 1), (2, 6, 2)],
            color: Color32::WHITE,
        };
        assert_eq!(r.focus(1, true).pass, Some(1));
        assert_eq!(r.focus(2, true).incoming, Some(1));
        assert_eq!(r.focus(2, true).outgoing, Some(2));
        assert_eq!(r.focus(6, true).incoming, Some(2));
        assert_eq!(r.focus(7, true).pass, None);
        assert!(!r.focus(7, true).node);
    }
}
