//! Orta alan: branch/tag + graph + mesaj + yazar + tarih + sha kolonlu commit listesi.
//! Sanallaştırılmış: yalnızca görünen satırlar çizilir.
//! Ölçüler GitKraken'den: satır 28, iç yükseklik 22 (üst/alt 3 px boşluk satırları ayırır), avatar 22.

use eframe::egui::{self, pos2, vec2, Align2, Color32, FontId, Painter, Pos2, Rect, Sense, Stroke, StrokeKind};
use eframe::epaint::text::{LayoutJob, TextWrapping};
use eframe::epaint::QuadraticBezierShape;
use gc_git::{short, Commit, Oid, RefKind, RefLabel, RepoSnapshot};
use gc_graph::Row;

use crate::app::{branch_dnd, Action, Dialog, DragBranch};
use crate::avatar::{self, Avatars};
use crate::i18n::t;
use crate::tf;
use crate::theme::{self, icons};
use crate::sidebar;

const ROW_H: f32 = 28.0;
const ROW_INNER: f32 = 22.0;
const HEADER_H: f32 = 26.0;
const LANE_W: f32 = 24.0;
const NODE_R: f32 = 11.0;
const FONT: f32 = 14.0;

/// Kolonların x aralıkları. Dar pencerede GitKraken gibi önce yazar, tarih, ref ve sha kolonları
/// en küçük genişliklerine iner; mesaj kolonu her zaman en az `MSG_MIN` kalır.
struct Cols {
    refs: (f32, f32),
    graph: (f32, f32),
    msg: (f32, f32),
    author: (f32, f32),
    date: (f32, f32),
    sha: (f32, f32),
}

const MSG_MIN: f32 = 140.0;

impl Cols {
    fn new(rect: Rect, graph_w: f32) -> Self {
        // (istenen, en küçük): refs, author, date, sha, graph
        let mut w = [(210.0, 70.0), (160.0, 34.0), (150.0, 60.0), (76.0, 0.0), (graph_w, graph_w.min(80.0))];
        let mut deficit = w.iter().map(|c| c.0).sum::<f32>() + MSG_MIN - rect.width();
        for c in &mut w {
            if deficit <= 0.0 {
                break;
            }
            let cut = (c.0 - c.1).min(deficit);
            c.0 -= cut;
            deficit -= cut;
        }
        let [refs, author, date, sha, graph] = w.map(|c| c.0);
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

pub fn show(
    ui: &mut egui::Ui,
    snap: &RepoSnapshot,
    selected: Option<Oid>,
    // Sağ panelde yazılmakta olan commit özeti; WIP satırında gösterilir.
    wip_summary: &str,
    scroll_to: &mut Option<usize>,
    avatars: &mut Avatars,
    actions: &mut Vec<Action>,
) {
    let graph_w = (snap.graph.max_cols as f32 * LANE_W + 12.0).clamp(64.0, 320.0);
    header(ui, graph_w);

    let n = snap.commits.len();
    ui.spacing_mut().item_spacing = vec2(0.0, 0.0);
    let mut area = egui::ScrollArea::vertical().id_salt("graph").auto_shrink(false);
    if let Some(row) = scroll_to.take() {
        area = area.vertical_scroll_offset((row as f32 * ROW_H - 120.0).max(0.0));
    }
    area.show_rows(ui, ROW_H, n, |ui, range| {
        for i in range.clone() {
            row(ui, snap, i, graph_w, selected, wip_summary, avatars, actions);
        }
        if range.end >= n && snap.has_more {
            actions.push(Action::LoadMore);
        }
    });
}

fn header(ui: &mut egui::Ui, graph_w: f32) {
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), HEADER_H), Sense::hover());
    let p = ui.painter_at(rect);
    p.rect_filled(rect, 0.0, theme::c().header);
    let c = Cols::new(rect, graph_w);
    let y = rect.center().y;
    for ((x0, x1), title, icon) in [
        (c.refs, t("BRANCH / TAG"), icons::GIT_BRANCH),
        (c.graph, t("GRAPH"), icons::GIT_COMMIT),
        (c.msg, t("COMMIT MESSAGE"), icons::CHAT_TEXT),
        (c.author, t("AUTHOR"), icons::USER),
        (c.date, t("COMMIT DATE / TIME"), icons::CLOCK),
        (c.sha, "SHA", icons::HASH),
    ] {
        if x1 - x0 < 20.0 {
            continue;
        }
        // Yazı sığmıyorsa GitKraken gibi yalnızca ikon.
        let font = FontId::proportional(11.0);
        let fits = p.layout_no_wrap(title.to_owned(), font.clone(), theme::c().text_dim).size().x + 16.0 < x1 - x0;
        let (text, x) = if fits { (title, x0 + 8.0) } else { (icon, x0 + 8.0) };
        p.text(pos2(x, y), Align2::LEFT_CENTER, text, font, theme::c().text_dim);
    }
}

#[allow(clippy::too_many_arguments)]
fn row(
    ui: &mut egui::Ui,
    snap: &RepoSnapshot,
    i: usize,
    graph_w: f32,
    selected: Option<Oid>,
    wip_summary: &str,
    avatars: &mut Avatars,
    actions: &mut Vec<Action>,
) {
    let (rect, resp) = ui.allocate_exact_size(vec2(ui.available_width(), ROW_H), Sense::click_and_drag());
    let (c, g) = (&snap.commits[i], &snap.graph.rows[i]);
    let cols = Cols::new(rect, graph_w);
    let p = ui.painter_at(rect);
    let color = theme::lane(g.col);
    let node = pos2(cols.lane_x(g.col), rect.center().y);
    let is_sel = selected == Some(c.id);

    if is_sel {
        p.rect_filled(rect, 0.0, theme::c().row_selected);
    } else if resp.hovered() {
        p.rect_filled(rect, 0.0, theme::c().row_hover);
    }
    // Düğümden mesaj kolonuna kadar lane tonunda şerit ve sonunda parlak çizgi; metnin arkası renksiz.
    let inner = rect.shrink2(vec2(0.0, (ROW_H - ROW_INNER) / 2.0));
    let bar_x = cols.msg.0 - 6.0;
    if !is_sel && node.x < bar_x {
        p.rect_filled(Rect::from_x_y_ranges(node.x..=bar_x, inner.y_range()), 0.0, color.gamma_multiply(0.18));
    }
    p.rect_filled(Rect::from_x_y_ranges(bar_x - 3.0..=bar_x, inner.y_range()), 0.0, color);
    if let Some(labels) = snap.refs.get(&c.id) {
        draw_refs(&p, inner, &cols, labels, color, node.x);
    }

    // Graph kolonuna sığmayan lane'ler kesilir (mesajın üstüne taşmasın).
    let gp = p.with_clip_rect(Rect::from_x_y_ranges(cols.graph.0..=bar_x - 3.0, rect.y_range()));
    draw_edges(&gp, g, rect, &cols);
    if node.x < bar_x - 3.0 {
        if c.is_wip() || c.parents.len() > 1 {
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
        wip_cell(&p, cols.msg, y, body, (text, dim), wip_summary, snap);
    } else {
        cell(&p, cols.msg, y, &c.summary, body.clone(), text);
        if cols.author.1 - cols.author.0 < 60.0 {
            // Dar kolon: yazar adı yerine avatar.
            let url = avatars.url(ui.ctx(), &c.email, c.id);
            let r = Rect::from_center_size(pos2(cols.author.0 + 16.0, y), vec2(20.0, 20.0));
            avatar::paint(ui, r, url.as_deref(), &c.author, color);
        } else {
            cell(&p, cols.author, y, &c.author, body.clone(), dim);
        }
        cell(&p, cols.date, y, &theme::fmt_time(c.time), body, dim);
        cell(&p, cols.sha, y, &short(c.id), FontId::monospace(13.0), dim);
    }

    if resp.clicked() {
        actions.push(Action::Select(c.id));
    }
    // Ref etiketi sürüklenebilir ve üstüne branch bırakılabilir (ilk branch etiketi).
    if let Some(l) = snap.refs.get(&c.id).and_then(|l| l.first()).filter(|l| l.kind != RefKind::Tag) {
        let me = DragBranch { name: l.name.clone(), remote: l.kind == RefKind::Remote };
        let from_refs = ui.input(|i| i.pointer.press_origin()).is_some_and(|p| p.x < cols.refs.1);
        branch_dnd(ui, &resp, &me, from_refs, actions);
    }
    // Ref etiketine çift tıklama: o branch'e checkout (ilk etiket; GitKraken gibi).
    let on_refs = resp.interact_pointer_pos().is_some_and(|p| p.x < cols.refs.1);
    if resp.double_clicked() && on_refs && let Some(l) = snap.refs.get(&c.id).and_then(|l| l.first()) {
        match l.kind {
            RefKind::Local if !l.is_head => actions.push(Action::Op(gc_git::Op::Checkout(l.name.clone()))),
            RefKind::Remote => actions.push(Action::Op(gc_git::Op::CheckoutRemote(l.name.clone()))),
            _ => {}
        }
    }
    resp.context_menu(|ui| commit_menu(ui, snap, c, actions));
}

/// Kolona sığmayan metin "…" ile kısaltılır.
fn cell(p: &Painter, (x0, x1): (f32, f32), y: f32, text: &str, font: FontId, color: Color32) {
    let width = x1 - x0 - 10.0;
    if width < 12.0 {
        return;
    }
    let mut job = LayoutJob::simple_singleline(text.to_owned(), font, color);
    job.wrap = TextWrapping { max_width: width, max_rows: 1, break_anywhere: true, overflow_character: Some('…') };
    let galley = p.layout_job(job);
    p.galley(pos2(x0, y - galley.size().y / 2.0), galley, color);
}

/// İlk ref'i hap şeklinde, kalanları "+N" olarak çizer; local ile aynı isimli remote tek hapta birleşir
/// (GitKraken gibi: ✓ ad 💻 ☁).
fn draw_refs(p: &Painter, rect: Rect, cols: &Cols, labels: &[RefLabel], color: Color32, node_x: f32) {
    let remote_short = |l: &RefLabel| l.name.split_once('/').map(|(_, n)| n.to_owned());
    let mut shown: Vec<String> = Vec::new();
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
                // Checkout edilmiş olsun olmasın aynı ad; uzak olduğu bulut ikonundan anlaşılır.
                format!("{}  {}", remote_short(l).unwrap_or_else(|| l.name.clone()), icons::CLOUD)
            }
            RefKind::Tag => format!("{} {}", icons::TAG, l.name),
        };
        shown.push(text);
    }
    let Some(first) = shown.first() else { return };
    let extra = shown.len() - 1;
    let y = rect.center().y;
    let font = FontId::proportional(13.0);
    let max_w = (cols.refs.1 - cols.refs.0 - 10.0 - if extra > 0 { 26.0 } else { 0.0 }).max(20.0);
    let mut job = LayoutJob::simple_singleline(first.clone(), font, theme::c().text_strong);
    job.wrap = TextWrapping { max_width: max_w - 12.0, max_rows: 1, break_anywhere: true, overflow_character: Some('…') };
    let galley = p.layout_job(job);
    let pill = Rect::from_min_size(pos2(cols.refs.0 + 4.0, rect.top()), vec2(galley.size().x + 12.0, rect.height()));
    p.rect_filled(pill, 3.0, color.gamma_multiply(0.5));
    if labels[0].is_head {
        p.rect_stroke(pill, 3.0, Stroke::new(1.0, color), StrokeKind::Inside);
    }
    p.galley(pos2(pill.left() + 6.0, y - galley.size().y / 2.0), galley, theme::c().text_strong);
    let mut end = pill.right();
    if extra > 0 {
        let r = p.text(pos2(end + 4.0, y), Align2::LEFT_CENTER, format!("+{extra}"), FontId::proportional(12.0), theme::c().text_dim);
        end = r.right();
    }
    let stop = (node_x - NODE_R).min(cols.graph.1);
    if end + 2.0 < stop {
        p.line_segment([pos2(end + 2.0, y), pos2(stop, y)], Stroke::new(1.5, color.gamma_multiply(0.8)));
    }
}

fn draw_edges(p: &Painter, g: &Row, rect: Rect, cols: &Cols) {
    let (top, bottom, cy) = (rect.top(), rect.bottom(), rect.center().y);
    let st = |k: usize| Stroke::new(2.0, theme::lane(k));
    let r = 8.0;
    let xc = cols.lane_x(g.col);
    for &k in &g.pass {
        let x = cols.lane_x(k);
        p.line_segment([pos2(x, top), pos2(x, bottom)], st(k));
    }
    for &k in &g.incoming {
        let xk = cols.lane_x(k);
        if k == g.col {
            p.line_segment([pos2(xk, top), pos2(xk, cy)], st(k));
            continue;
        }
        // Yukarıdan inip köşeden dönerek düğüme yatay bağlanır.
        let dir = (xc - xk).signum();
        p.line_segment([pos2(xk, top), pos2(xk, cy - r)], st(k));
        curve(p, [pos2(xk, cy - r), pos2(xk, cy), pos2(xk + dir * r, cy)], st(k));
        p.line_segment([pos2(xk + dir * r, cy), pos2(xc, cy)], st(k));
    }
    for &k in &g.outgoing {
        let xk = cols.lane_x(k);
        if k == g.col {
            p.line_segment([pos2(xk, cy), pos2(xk, bottom)], st(k));
            continue;
        }
        // Düğümden yatay çıkıp köşeden dönerek ebeveynin lane'ine iner.
        let dir = (xk - xc).signum();
        p.line_segment([pos2(xc, cy), pos2(xk - dir * r, cy)], st(k));
        curve(p, [pos2(xk - dir * r, cy), pos2(xk, cy), pos2(xk, cy + r)], st(k));
        p.line_segment([pos2(xk, cy + r), pos2(xk, bottom)], st(k));
    }
}

fn curve(p: &Painter, points: [Pos2; 3], stroke: Stroke) {
    p.add(QuadraticBezierShape::from_points_stroke(points, false, Color32::TRANSPARENT, stroke));
}

/// GitKraken gibi: kutuda yazılmakta olan commit özeti (boşsa "// Changes"), yanında türüne göre dosya
/// sayıları (✎ değişen, + eklenen, − silinen).
fn wip_cell(p: &Painter, (x0, x1): (f32, f32), y: f32, font: FontId, (text, dim): (Color32, Color32), summary: &str, snap: &RepoSnapshot) {
    let (label, color) = match summary.trim() {
        "" => (t("// Changes"), dim),
        s => (s, text),
    };
    // Sayılara yer kalsın: özet en fazla kolonun yarısı kadar, fazlası "…" ile kesilir.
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

/// (değişen, eklenen, silinen, çakışan) dosya sayısı; hem stage'de hem dışında olan dosya bir kez sayılır.
fn wip_counts(staged: &[gc_git::FileChange], unstaged: &[gc_git::FileChange]) -> (usize, usize, usize, usize) {
    use gc_git::Change;
    let mut by_path: std::collections::HashMap<&str, Change> = std::collections::HashMap::new();
    for f in staged.iter().chain(unstaged) {
        // Yeni eklenip sonra düzenlenen dosya "eklenen" kalır; çakışma her şeyin önüne geçer.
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

/// WIP (kesikli boş halka) ve merge (küçük dolu nokta) düğümleri; diğerleri avatar.
fn draw_node(p: &Painter, c: &Commit, center: Pos2, color: Color32) {
    if c.is_wip() {
        let r = NODE_R - 2.0;
        p.circle_filled(center, r, theme::c().bg);
        // 10 kesik; her biri kendi içinde pürüzsüz bir yay (çokgeni kesikli çizmek köşeli görünüyordu).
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

fn commit_menu(ui: &mut egui::Ui, snap: &RepoSnapshot, c: &Commit, actions: &mut Vec<Action>) {
    if c.is_wip() {
        if ui.button(t("Stash changes")).clicked() {
            actions.push(Action::Op(gc_git::Op::StashPush(None)));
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
    item(ui, t("Checkout (detached HEAD)").into(), Action::Op(gc_git::Op::CheckoutDetached(c.id)));
    item(ui, tf!("Rebase '{cur}' onto this commit", cur), Action::Op(gc_git::Op::Rebase(sha.clone())));
    item(ui, t("Interactive rebase: commits after this one…").into(), Action::StartInteractive(sha.clone()));
    ui.separator();
    item(ui, t("Copy SHA").into(), Action::Copy(sha));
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
