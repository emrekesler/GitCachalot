//! Diff screen: side by side (split) or single column (inline), "Diff View" (hunks) or "File View" (the whole file).
//! Lines without a counterpart face a hatched gap.

use std::collections::HashSet;
use std::ops::Range;

use eframe::egui::containers::scroll_area::{DragScroll, ScrollSource};
use eframe::egui::text::{LayoutJob, TextFormat};
use eframe::egui::{self, pos2, vec2, Align, Align2, Color32, FontId, Frame, Layout, Margin, Painter, Rect, RichText, Sense, Stroke};
use gc_git::{partial_patch, short, split_rows, DiffSource, FileDiff, HistoryEntry, Line, LineKind, Op, SplitRow};

use crate::app::{Action, Dialog};
use crate::commit_search;
use crate::diff_search::{DiffSearch, Hit};
use crate::diff_select::{self, Drawn, TextSelection};
use crate::highlight::{Highlight, Spans};
use crate::i18n::t;
use crate::image_diff;
use crate::tf;
use crate::theme;

// All source files sit directly in src/; the translation test reads only that folder.
#[path = "blame_view.rs"]
mod blame_view;
pub use blame_view::{read_blame, BlamePage};

const ROW_H: f32 = 18.0;
const GUTTER: f32 = 56.0;
const INLINE_GUTTER: f32 = 106.0;

pub enum InlineRow {
    Header(usize, String),
    Line(Line),
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    Diff,
    History,
    Blame,
}

pub struct DiffView {
    /// Hide the detail panel on the right too in the expanded diff view.
    pub expanded: bool,
    pub mode: Mode,
    /// The (source, path) before switching to History/Blame; restored on returning to Diff.
    origin: Option<(DiffSource, String)>,
    pub history: Option<Vec<HistoryEntry>>,
    /// Why the history or blame couldn't be loaded, shown in place of it; choosing the view again retries.
    failed: Option<(Mode, String)>,
    hist_sel: Option<usize>,
    blame: Option<BlamePage>,
    /// Older versions gone to from the blame.
    walk: blame_view::Walk,
    pub source: DiffSource,
    pub path: String,
    pub full_file: bool,
    pub split_view: bool,
    /// Whitespace differences are hidden (`git diff -w`); partial staging is off while this is on.
    pub ignore_ws: bool,
    pub loading: bool,
    pub error: Option<String>,
    pub binary: bool,
    split: Vec<SplitRow>,
    inline: Vec<InlineRow>,
    /// Rows where the change blocks start (for ↑/↓ navigation).
    blocks: Vec<usize>,
    cursor: Option<usize>,
    jump: Option<usize>,
    /// Scroll to the first change when the data arrives (when a diff is opened or the view changes; not on a refresh
    /// by the file watcher).
    focus_first: bool,
    /// Part of the scroll area's id, new for every jump to the first change. egui judges an offset by the
    /// previous content's height, so with the old state a longer view would spring back from its first change.
    scroll_id: u32,
    /// The user chose Split/Inline, File/Diff View or the whitespace option; to be saved as a preference (the app
    /// resets it).
    pub view_changed: bool,
    /// Raw patch and selected lines (hunk, idx) for partial staging.
    patch: Option<String>,
    selected: HashSet<(usize, usize)>,
    hl: Highlight,
    /// Horizontal scroll offset of the code column (the gutter stays in place).
    hscroll: f32,
    longest: usize,
    /// Scroll bar marks: (row, has deletions, has additions).
    marks: Vec<(usize, bool, bool)>,
    /// The find bar, while it is open.
    search: Option<DiffSearch>,
    /// Changes whenever the lines do, so that the find bar searches again.
    version: u64,
    /// Rows drawn on the last frame; empty when new content arrived since.
    visible: Range<usize>,
    /// Horizontal extent of a match to bring into view.
    reveal_x: Option<(f32, f32)>,
    /// Text selected with the mouse, to be copied.
    text: Option<TextSelection>,
    /// The side of a split row the right-click menu was opened on.
    menu_right: bool,
}

/// Columns a line takes up; the font draws a tab four columns wide.
fn columns(text: &str) -> usize {
    text.chars().map(|c| if c == '\t' { 4 } else { 1 }).sum()
}

/// Shared context passed to the paint functions.
struct Ctx<'a> {
    sel: &'a HashSet<(usize, usize)>,
    hl: &'a Highlight,
    hscroll: f32,
    search: Option<&'a DiffSearch>,
    text: Option<&'a TextSelection>,
}

/// Scope of a partial operation.
#[derive(Clone, Copy)]
enum Scope {
    Hunk(usize),
    Selection,
}

impl DiffView {
    /// `full_file` / `split_view`: the view the user chose last (persistent preference).
    pub fn new(source: DiffSource, path: String, full_file: bool, split_view: bool) -> Self {
        Self {
            expanded: false,
            mode: Mode::Diff,
            origin: None,
            history: None,
            failed: None,
            hist_sel: None,
            blame: None,
            walk: Default::default(),
            source,
            path,
            full_file,
            split_view,
            ignore_ws: false,
            loading: true,
            error: None,
            binary: false,
            split: Vec::new(),
            inline: Vec::new(),
            blocks: Vec::new(),
            cursor: None,
            jump: None,
            focus_first: true,
            scroll_id: 0,
            view_changed: false,
            patch: None,
            selected: HashSet::new(),
            hl: Highlight::default(),
            hscroll: 0.0,
            longest: 0,
            marks: Vec::new(),
            search: None,
            version: 0,
            visible: 0..0,
            reveal_x: None,
            text: None,
            menu_right: true,
        }
    }

    pub fn set_data(&mut self, result: Result<(FileDiff, Highlight), String>) {
        self.loading = false;
        self.cursor = None;
        let copyable = self.selected_text();
        self.content_changed();
        let fd = match result {
            Ok((fd, hl)) => {
                self.hl = hl;
                fd
            }
            Err(e) => {
                self.error = Some(e);
                return;
            }
        };
        self.error = None;
        self.binary = fd.binary;
        // The file watcher reads the diff again after every fetch or change elsewhere. Selected lines are kept if it is
        // the same: without them "Stage File" takes the place of "Stage {n} lines", right under the pointer.
        if self.patch != fd.patch {
            self.selected.clear();
        }
        self.patch = fd.patch.clone();
        self.longest = fd.hunks.iter().flat_map(|h| &h.lines).map(|l| columns(&l.text)).max().unwrap_or(0);
        // File View has a single hunk; no need to show its header.
        let keep_headers = !self.full_file;
        self.split = split_rows(&fd).into_iter().filter(|r| keep_headers || !matches!(r, SplitRow::Header(..))).collect();
        self.inline = Vec::new();
        for (i, h) in fd.hunks.iter().enumerate() {
            if keep_headers {
                self.inline.push(InlineRow::Header(i, h.header.clone()));
            }
            self.inline.extend(h.lines.iter().cloned().map(InlineRow::Line));
        }
        // Like the selected lines: kept while the same text is there.
        if self.selected_text() != copyable {
            self.text = None;
        }
        self.recompute_blocks();
        if std::mem::take(&mut self.focus_first) {
            self.scroll_id += 1;
            self.step(true);
        }
    }

    /// The file actually being viewed (not the commit selected in History).
    pub fn origin(&self) -> (DiffSource, String) {
        self.origin.clone().unwrap_or_else(|| (self.source, self.path.clone()))
    }

    pub fn set_failed(&mut self, mode: Mode, error: String) {
        self.failed = Some((mode, error));
    }

    /// Draws the error of this view if it couldn't be loaded.
    fn show_failed(&self, ui: &mut egui::Ui) -> bool {
        let Some((_, e)) = self.failed.as_ref().filter(|(mode, _)| *mode == self.mode) else { return false };
        egui::Frame::NONE.inner_margin(10).show(ui, |ui| ui.label(RichText::new(e).color(theme::c().red)));
        true
    }

    fn content_changed(&mut self) {
        self.version += 1;
        self.visible = 0..0;
    }

    /// Opens the find bar, or focuses it if it is already open.
    pub fn open_search(&mut self) {
        self.search.get_or_insert_default().focus = true;
    }

    /// Opens the find bar with `text` in it, and goes to the first match once the lines are there.
    pub fn find(&mut self, text: String) {
        self.search = Some(DiffSearch::new(text));
    }

    /// Whether lines are on screen (not loading, failed, binary or waiting for a commit to be picked).
    fn has_lines(&self) -> bool {
        match self.mode {
            Mode::Blame => self.blame.is_some(),
            Mode::History if self.hist_sel.is_none() => false,
            _ => !self.loading && self.error.is_none() && !self.binary,
        }
    }

    /// Every line of the current view as (row, right column, text); see `Hit`.
    fn lines(&self) -> Box<dyn Iterator<Item = (usize, bool, &str)> + '_> {
        match (&self.blame, self.mode, self.split_view) {
            (Some(page), Mode::Blame, _) => Box::new(page.lines.iter().enumerate().map(|(i, l)| (i, true, l.text.as_str()))),
            (None, Mode::Blame, _) => Box::new(std::iter::empty()),
            (_, _, true) => Box::new(self.split.iter().enumerate().flat_map(|(i, r)| {
                let (a, b) = match r {
                    SplitRow::Pair(a, b) => (a.as_ref().filter(|l| l.kind != LineKind::Context), b.as_ref()),
                    SplitRow::Header(..) => (None, None),
                };
                a.map(|l| (i, false, l.text.as_str())).into_iter().chain(b.map(|l| (i, true, l.text.as_str())))
            })),
            (_, _, false) => Box::new(self.inline.iter().enumerate().filter_map(|(i, r)| match r {
                InlineRow::Line(l) => Some((i, true, l.text.as_str())),
                InlineRow::Header(..) => None,
            })),
        }
    }

    /// The text in a cell of the diff: a side of a split row, or an inline row (`right` is always true there).
    fn cell(&self, row: usize, right: bool) -> Option<&str> {
        let line = if self.split_view {
            match self.split.get(row)? {
                SplitRow::Pair(a, b) => if right { b } else { a }.as_ref()?,
                SplitRow::Header(..) => return None,
            }
        } else {
            match self.inline.get(row)? {
                InlineRow::Line(l) => l,
                InlineRow::Header(..) => return None,
            }
        };
        Some(&line.text)
    }

    /// The text selected with the mouse.
    fn selected_text(&self) -> Option<String> {
        let s = self.text.as_ref()?;
        Some(s.text(|row| self.cell(row, s.right))).filter(|t| !t.is_empty())
    }

    /// Starts, extends or ends the selection of text. `pressed`: the mouse button went down on a row.
    fn select_text(&mut self, ui: &egui::Ui, row: usize, rect: Rect, view: Rect, pressed: bool) {
        // A finger scrolls instead.
        let press = ui.input(|i| i.pointer.primary_pressed() && !i.any_touches());
        let pos = ui.input(|i| i.pointer.press_origin());
        if press && pressed {
            // Otherwise Ctrl+C would still go to the text box used last.
            ui.memory_mut(|m| if let Some(id) = m.focused() { m.surrender_focus(id) });
            self.text = Some(TextSelection::start(!self.split_view || pos.is_some_and(|p| p.x >= rect.center().x)));
        } else if press && !egui::Popup::is_any_open(ui.ctx()) && pos.is_some_and(|p| !view.with_max_x(ui.max_rect().right()).contains(p)) {
            // Something else may be selected now. The scroll bar at the right doesn't count.
            self.text = None;
        }
        let Some(mut text) = self.text.take() else { return };
        let code = match (self.split_view, text.right) {
            (false, _) => rect.left() + INLINE_GUTTER..=rect.right(),
            (true, false) => rect.left() + GUTTER..=rect.center().x - 1.0,
            (true, true) => rect.center().x + 1.0 + GUTTER..=rect.right(),
        };
        let rows = if self.split_view { self.split.len() } else { self.inline.len() };
        let (right, mut hscroll) = (text.right, self.hscroll);
        text.follow(ui, &Drawn { row, rect, rows, view, code: code.into() }, press && pressed, &mut hscroll, |r| self.cell(r, right));
        self.hscroll = hscroll;
        self.text = Some(text);
    }

    fn search_bar(&mut self, ui: &mut egui::Ui) {
        let Some(mut search) = self.search.take() else { return };
        let version = self.has_lines().then_some(self.version);
        let layout = (self.mode == Mode::Blame, self.split_view);
        let top = self.visible.start;
        if search.show(ui, top, |s| s.refresh(layout, version, top, || self.lines())) {
            self.search = Some(search);
        }
    }

    /// A match to jump to: its row if that needs scrolling. Its columns are left to `horizontal_scroll`.
    fn reveal_match(&mut self, ui: &egui::Ui) -> Option<usize> {
        let Hit { row, right, start, end } = self.search.as_mut()?.take_reveal()?;
        let text = self.lines().find(|l| (l.0, l.1) == (row, right))?.2;
        let width = |s: &str| ui.painter().layout_no_wrap(s.to_owned(), FontId::monospace(12.5), Color32::WHITE).size().x;
        let x = width(&text[..start]);
        self.reveal_x = Some((x, x + width(&text[start..end])));
        // The first and last drawn rows may be cut off.
        let comfortable = self.visible.start + 1..self.visible.end.saturating_sub(2);
        (!comfortable.contains(&row)).then_some(row)
    }

    fn set_mode(&mut self, mode: Mode, full: bool, actions: &mut Vec<Action>) {
        if self.mode == Mode::Diff && mode != Mode::Diff {
            self.origin = Some((self.source, self.path.clone()));
        }
        self.failed = None;
        self.leave_blame();
        match mode {
            Mode::Diff => {
                if let Some((s, p)) = self.origin.take() {
                    (self.source, self.path) = (s, p);
                }
                self.view_changed |= self.full_file != full;
                self.full_file = full;
                self.hist_sel = None;
                self.focus_first = true;
                self.loading = true;
                actions.push(Action::ReloadDiff);
            }
            Mode::History if self.history.is_none() => actions.push(Action::LoadHistory),
            Mode::Blame if self.blame.is_none() => actions.push(Action::LoadBlame),
            _ => {}
        }
        self.mode = mode;
        self.text = None;
        self.hscroll = 0.0;
        self.visible = 0..0;
    }

    fn toggle_ignore_ws(&mut self, actions: &mut Vec<Action>) {
        self.ignore_ws = !self.ignore_ws;
        self.view_changed = true;
        self.focus_first = true;
        self.loading = true;
        // A selection/patch left from the previous view must not be used until the new data arrives.
        self.patch = None;
        self.selected.clear();
        actions.push(Action::ReloadDiff);
    }

    fn recompute_blocks(&mut self) {
        let changed: Vec<bool> = if self.split_view {
            self.split
                .iter()
                .map(|r| match r {
                    SplitRow::Pair(a, b) => !matches!((a, b), (Some(x), Some(_)) if x.kind == LineKind::Context),
                    SplitRow::Header(..) => false,
                })
                .collect()
        } else {
            self.inline.iter().map(|r| matches!(r, InlineRow::Line(l) if l.kind != LineKind::Context)).collect()
        };
        self.blocks = (0..changed.len()).filter(|&i| changed[i] && (i == 0 || !changed[i - 1])).collect();
        let kinds = |l: Option<&Line>| (l.is_some_and(|l| l.kind == LineKind::Del), l.is_some_and(|l| l.kind == LineKind::Add));
        self.marks = if self.split_view {
            self.split
                .iter()
                .enumerate()
                .filter_map(|(i, r)| match r {
                    SplitRow::Pair(a, b) => {
                        let (d, _) = kinds(a.as_ref());
                        let (_, ad) = kinds(b.as_ref());
                        (d || ad).then_some((i, d, ad))
                    }
                    SplitRow::Header(..) => None,
                })
                .collect()
        } else {
            self.inline
                .iter()
                .enumerate()
                .filter_map(|(i, r)| match r {
                    InlineRow::Line(l) if l.kind != LineKind::Context => Some((i, l.kind == LineKind::Del, l.kind == LineKind::Add)),
                    _ => None,
                })
                .collect()
        };
    }

    /// Staging, unstaging and discarding by hunk/line only works in working directory and index diffs.
    fn partial_enabled(&self) -> bool {
        self.patch.is_some() && matches!(self.source, DiffSource::WorkTree | DiffSource::Index)
    }

    /// Stage (or `discard`) for an unstaged diff, unstage for a staged one.
    fn partial_op(&self, scope: Scope, discard: bool) -> Option<Op> {
        let reverse = discard || self.source == DiffSource::Index;
        let cached = !discard;
        let keep = |h: usize, i: usize| match scope {
            Scope::Hunk(target) => h == target,
            Scope::Selection => self.selected.contains(&(h, i)),
        };
        let patch = partial_patch(self.patch.as_deref()?, reverse, keep)?;
        Some(Op::ApplyPatch { patch, cached, reverse })
    }

    fn toggle(&mut self, line: &Line) {
        if line.kind != LineKind::Context && self.partial_enabled() && !self.selected.remove(&(line.hunk, line.idx)) {
            self.selected.insert((line.hunk, line.idx));
        }
    }

    fn step(&mut self, forward: bool) {
        if self.blocks.is_empty() {
            return;
        }
        let last = self.blocks.len() - 1;
        let next = match (self.cursor, forward) {
            (None, _) => 0,
            (Some(c), true) => (c + 1).min(last),
            (Some(c), false) => c.saturating_sub(1),
        };
        self.cursor = Some(next);
        self.jump = Some(self.blocks[next]);
    }
}

pub fn show(ui: &mut egui::Ui, dv: &mut DiffView, actions: &mut Vec<Action>) {
    egui::Panel::top("diff_header")
        .frame(Frame::NONE.fill(theme::c().panel).inner_margin(Margin::symmetric(10, 6)))
        .show(ui, |ui| header(ui, dv, actions));
    dv.search_bar(ui);

    match dv.mode {
        Mode::Blame => return blame_view::show(ui, dv, actions),
        Mode::History => {
            egui::Panel::left("file_history")
                .resizable(true)
                .default_size(320.0)
                .size_range(200.0..=600.0)
                .frame(Frame::NONE.fill(theme::c().panel))
                .show(ui, |ui| history_list(ui, dv, actions));
            if dv.hist_sel.is_none() {
                let msg = match &dv.history {
                    None if matches!(dv.failed, Some((Mode::History, _))) => t("Couldn't load the file history"),
                    None => t("Loading…"),
                    Some(h) if h.is_empty() => t("This file isn't in any commit yet"),
                    Some(_) => t("Pick a commit on the left"),
                };
                ui.centered_and_justified(|ui| ui.label(RichText::new(msg).color(theme::c().text_dim)));
                return;
            }
        }
        Mode::Diff => {}
    }

    if dv.loading {
        ui.centered_and_justified(|ui| ui.spinner());
        return;
    }
    if let Some(e) = &dv.error {
        ui.label(RichText::new(e).color(theme::c().red));
        return;
    }
    if let Some(images) = &dv.hl.images {
        return image_diff::show(ui, images, dv.split_view);
    }
    if dv.binary {
        ui.centered_and_justified(|ui| ui.label(t("Binary file — no diff to show")));
        return;
    }
    let n = if dv.split_view { dv.split.len() } else { dv.inline.len() };
    if n == 0 {
        let msg = if dv.ignore_ws { t("No changes to show while whitespace is ignored") } else { t("No changes") };
        ui.centered_and_justified(|ui| ui.label(msg));
        return;
    }

    ui.spacing_mut().item_spacing = vec2(0.0, 0.0);
    let mut area = egui::ScrollArea::vertical().id_salt(("diff", &dv.path, dv.scroll_id)).auto_shrink(false);
    let jump = dv.jump.take();
    if let Some(row) = dv.reveal_match(ui).or(jump) {
        area = area.vertical_scroll_offset((row as f32 * ROW_H - 80.0).max(0.0));
    } else if let Some(offset) = dv.text.as_mut().and_then(TextSelection::take_scroll) {
        area = area.vertical_scroll_offset(offset);
    }
    if dv.text.as_ref().is_some_and(TextSelection::dragging) {
        // On a computer with a touch screen, dragging with the mouse would scroll too.
        area = area.scroll_source(ScrollSource { drag: DragScroll::Never, ..Default::default() });
    }
    let mut clicked: Option<Line> = None;
    let mut hunk_action: Option<(Scope, bool)> = None;
    let cx = Ctx { sel: &dv.selected, hl: &dv.hl, hscroll: dv.hscroll, search: dv.search.as_ref(), text: dv.text.as_ref() };
    let mut visible = 0..0;
    let (mut first, mut pressed, mut menu_right) = (None, false, dv.menu_right);
    let out = area.show_rows(ui, ROW_H, n, |ui, range| {
        visible = range.clone();
        for i in range {
            let (rect, resp) = ui.allocate_exact_size(vec2(ui.available_width(), ROW_H), Sense::click());
            crate::rows::name(&resp, &if dv.split_view { split_text(&dv.split[i]) } else { inline_text(&dv.inline[i]) });
            let p = ui.painter_at(rect);
            let header = if dv.split_view {
                paint_split(&p, rect, i, &dv.split[i], &cx);
                match &dv.split[i] {
                    SplitRow::Header(h, _) => Some(*h),
                    SplitRow::Pair(a, b) => {
                        // The line on the clicked side is selected (left: deleted, right: added).
                        let left = resp.interact_pointer_pos().is_some_and(|pos| pos.x < rect.center().x);
                        if resp.clicked() {
                            clicked = if left { a.clone() } else { b.clone() };
                        }
                        None
                    }
                }
            } else {
                paint_inline(&p, rect, i, &dv.inline[i], &cx);
                match &dv.inline[i] {
                    InlineRow::Header(h, _) => Some(*h),
                    InlineRow::Line(l) => {
                        if resp.clicked() {
                            clicked = Some(l.clone());
                        }
                        None
                    }
                }
            };
            first.get_or_insert((i, rect));
            pressed |= resp.is_pointer_button_down_on();
            if header.is_none() {
                if let Some(pos) = resp.interact_pointer_pos()
                    && resp.secondary_clicked()
                {
                    menu_right = !dv.split_view || pos.x >= rect.center().x;
                }
                if resp.hover_pos().is_some_and(|pos| on_code(pos.x, rect, dv.split_view)) {
                    ui.set_cursor_icon(egui::CursorIcon::Text);
                }
                resp.context_menu(|ui| copy_menu(ui, dv, dv.cell(i, menu_right), actions));
            }
            if let Some(h) = header
                && dv.partial_enabled()
                && let Some(a) = hunk_buttons(ui, rect, dv.source, h)
            {
                hunk_action = Some(a);
            }
        }
    });
    dv.visible = visible;
    dv.menu_right = menu_right;
    let view = out.inner_rect;
    if let Some((row, rect)) = first {
        dv.select_text(ui, row, rect, view, pressed);
    }
    if diff_select::copy_pressed(ui)
        && let Some(text) = dv.selected_text()
    {
        actions.push(Action::Copy(text));
    }
    scroll_markers(ui, view, n, &dv.marks);
    let code_left = view.left() + if dv.split_view { GUTTER } else { INLINE_GUTTER };
    horizontal_scroll(ui, dv, view, code_left);
    if let Some(line) = clicked {
        dv.toggle(&line);
    }
    if let Some((scope, discard)) = hunk_action {
        apply_partial(dv, scope, discard, actions);
    }
}

/// Whether `x` is over the code of a row, not over its line numbers.
fn on_code(x: f32, row: Rect, split: bool) -> bool {
    match split {
        true if x < row.center().x => x >= row.left() + GUTTER,
        true => x >= row.center().x + GUTTER,
        false => x >= row.left() + INLINE_GUTTER,
    }
}

/// `line`: the text of the line that was right-clicked; none in a gap.
fn copy_menu(ui: &mut egui::Ui, dv: &DiffView, line: Option<&str>, actions: &mut Vec<Action>) {
    let selected = dv.selected_text();
    if ui.add_enabled(selected.is_some(), egui::Button::new(t("Copy")).shortcut_text(diff_select::SHORTCUT)).clicked() {
        actions.extend(selected.map(Action::Copy));
    }
    if ui.add_enabled(line.is_some(), egui::Button::new(t("Copy line"))).clicked() {
        actions.extend(line.map(|l| Action::Copy(l.to_owned())));
    }
}

/// The text of a row, for screen readers: both sides if they differ.
fn split_text(row: &SplitRow) -> String {
    match row {
        SplitRow::Header(_, h) => h.clone(),
        SplitRow::Pair(Some(a), Some(b)) if a.kind != LineKind::Context => format!("{}\n{}", a.text, b.text),
        SplitRow::Pair(a, b) => b.as_ref().or(a.as_ref()).map(|l| l.text.clone()).unwrap_or_default(),
    }
}

fn inline_text(row: &InlineRow) -> String {
    match row {
        InlineRow::Header(_, h) => h.clone(),
        InlineRow::Line(l) => l.text.clone(),
    }
}

/// Buttons at the right of the hunk header; if one is clicked, (scope, whether it is a discard).
fn hunk_buttons(ui: &egui::Ui, rect: Rect, source: DiffSource, hunk: usize) -> Option<(Scope, bool)> {
    let buttons: Vec<(&str, bool)> = match source {
        DiffSource::WorkTree => vec![(t("Discard Hunk"), true), (t("Stage Hunk"), false)],
        _ => vec![(t("Unstage Hunk"), false)],
    };
    let mut right = rect.right() - 8.0;
    let mut result = None;
    for (n, (label, discard)) in buttons.iter().rev().enumerate() {
        let r = Rect::from_min_max(pos2(right - 96.0, rect.top() + 1.0), pos2(right, rect.bottom() - 1.0));
        right -= 102.0;
        let resp = ui.interact(r, ui.scope_id().with(("hunk", hunk, n)), Sense::click()).on_hover_cursor(egui::CursorIcon::PointingHand);
        let fill = match (discard, resp.hovered()) {
            (true, true) => theme::c().red.gamma_multiply(0.6),
            (false, true) => theme::c().green.gamma_multiply(0.6),
            _ => theme::c().panel_hi,
        };
        crate::rows::name(&resp, label);
        let p = ui.painter();
        p.rect_filled(r, 3.0, fill);
        p.text(r.center(), Align2::CENTER_CENTER, *label, FontId::proportional(11.5), theme::c().text);
        if resp.clicked() {
            result = Some((Scope::Hunk(hunk), *discard));
        }
    }
    result
}

/// Stage/unstage is applied at once; a discard can't be undone, so it asks for confirmation first.
fn apply_partial(dv: &DiffView, scope: Scope, discard: bool, actions: &mut Vec<Action>) {
    let Some(op) = dv.partial_op(scope, discard) else { return };
    if discard {
        let what = match scope {
            Scope::Hunk(_) => tf!("This hunk in {path}", path = dv.path),
            Scope::Selection => tf!("The {n} selected lines in {path}", n = dv.selected.len(), path = dv.path),
        };
        actions.push(Action::Dialog(Dialog::ConfirmDiscard { what, op }));
    } else {
        actions.push(Action::Op(op));
    }
}

fn icon_button(ui: &mut egui::Ui, icon: &str, tip: &str, enabled: bool) -> bool {
    let r = ui.add_enabled(enabled, egui::Button::new(icon)).on_hover_text(tip);
    crate::rows::name(&r, tip);
    r.clicked()
}

fn header(ui: &mut egui::Ui, dv: &mut DiffView, actions: &mut Vec<Action>) {
    ui.horizontal(|ui| {
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            let x = ui.button(theme::icons::X).on_hover_text(t("Close diff"));
            crate::rows::name(&x, t("Close diff"));
            if x.clicked() {
                actions.push(Action::CloseDiff);
            }
            let (icon, label) = if dv.expanded {
                (theme::icons::CORNERS_IN, t("Show details panel"))
            } else {
                (theme::icons::CORNERS_OUT, t("Expand diff"))
            };
            let expand = ui.button(icon).on_hover_text(label);
            crate::rows::name(&expand, label);
            if expand.clicked() {
                dv.expanded = !dv.expanded;
            }
            let find = tf!("Find in the lines shown ({shortcut})", shortcut = commit_search::SHORTCUT);
            if ui.add_enabled(dv.has_lines(), egui::Button::new(theme::icons::MAGNIFYING_GLASS)).on_hover_text(find).clicked() {
                dv.open_search();
            }
            let badge = match dv.source {
                DiffSource::WorkTree => t("Unstaged").to_owned(),
                DiffSource::Index => t("Staged").to_owned(),
                DiffSource::Commit(id) => short(id),
                DiffSource::Since(id) => tf!("{sha} → current files", sha = short(id)),
                DiffSource::Range { from, to } => format!("{}..{}", from.map(short).unwrap_or_default(), short(to)),
            };
            ui.label(RichText::new(badge).monospace().color(theme::c().accent));
            ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                ui.label(RichText::new(theme::icons::FILE_CODE).color(theme::c().accent));
                let file = dv.path.rsplit('/').next().unwrap_or(&dv.path);
                ui.add(egui::Label::new(RichText::new(file).font(theme::semibold(14.0))).truncate()).on_hover_text(&dv.path);
                if let Some((dir, _)) = dv.path.rsplit_once('/') {
                    ui.add(egui::Label::new(RichText::new(dir).color(theme::c().text_dim)).truncate()).on_hover_text(&dv.path);
                }
            });
        });
    });
    ui.horizontal_wrapped(|ui| {
        let m = dv.mode;
        if ui.selectable_label(m == Mode::Diff && !dv.full_file, t("Diff View")).clicked() && !(m == Mode::Diff && !dv.full_file) {
            dv.set_mode(Mode::Diff, false, actions);
        }
        if ui.selectable_label(m == Mode::Diff && dv.full_file, t("File View")).clicked() && !(m == Mode::Diff && dv.full_file) {
            dv.set_mode(Mode::Diff, true, actions);
        }
        if ui.selectable_label(m == Mode::History, t("History")).clicked() && m != Mode::History {
            dv.set_mode(Mode::History, dv.full_file, actions);
        }
        if ui.selectable_label(m == Mode::Blame, t("Blame")).clicked() && m != Mode::Blame {
            dv.set_mode(Mode::Blame, dv.full_file, actions);
        }
        if dv.mode != Mode::Blame {
            ui.separator();
            let any = !dv.blocks.is_empty() && !dv.loading;
            if icon_button(ui, theme::icons::ARROW_DOWN, t("Next change"), any) {
                dv.step(true);
            }
            if icon_button(ui, theme::icons::ARROW_UP, t("Previous change"), any) {
                dv.step(false);
            }
            ui.separator();
            if ui.selectable_label(!dv.split_view, t("Inline")).clicked() && dv.split_view {
                dv.split_view = false;
                dv.text = None;
                dv.view_changed = true;
                dv.recompute_blocks();
            }
            if ui.selectable_label(dv.split_view, t("Split")).clicked() && !dv.split_view {
                dv.split_view = true;
                dv.text = None;
                dv.view_changed = true;
                dv.recompute_blocks();
            }
            ui.separator();
            if ui.selectable_label(dv.ignore_ws, t("Ignore whitespace")).clicked() {
                dv.toggle_ignore_ws(actions);
            }
            if dv.ignore_ws && dv.mode == Mode::Diff && matches!(dv.source, DiffSource::WorkTree | DiffSource::Index) {
                ui.label(RichText::new(t("Hunk and line actions are off")).color(theme::c().text_dim));
            }
        }
        ui.separator();
        let diff_mode = dv.mode == Mode::Diff;
        if diff_mode && !dv.selected.is_empty() {
            let n = dv.selected.len();
            let label = if dv.source == DiffSource::Index { tf!("Unstage {n} lines", n) } else { tf!("Stage {n} lines", n) };
            if ui.add(egui::Button::new(label).fill(theme::c().green.gamma_multiply(0.5))).clicked() {
                apply_partial(dv, Scope::Selection, false, actions);
            }
            if dv.source == DiffSource::WorkTree
                && ui.add(egui::Button::new(tf!("Discard {n} lines", n)).fill(theme::c().red.gamma_multiply(0.45))).clicked()
            {
                apply_partial(dv, Scope::Selection, true, actions);
            }
            if ui.button(t("Clear selection")).clicked() {
                dv.selected.clear();
            }
            ui.separator();
        }
        let stage = match dv.source {
            DiffSource::WorkTree => Some((t("Stage File"), Op::Stage(vec![dv.path.clone()]))),
            DiffSource::Index => Some((t("Unstage File"), Op::Unstage(vec![dv.path.clone()]))),
            DiffSource::Commit(_) | DiffSource::Range { .. } | DiffSource::Since(_) => None,
        };
        if let Some((label, op)) = stage
            && diff_mode
            && ui.add(egui::Button::new(label).fill(theme::c().green.gamma_multiply(0.5))).clicked()
        {
            actions.push(Action::Op(op));
            actions.push(Action::CloseDiff);
        }
    });
}

/// Like GitKraken: marks along the scroll bar that show where in the file the changes are.
fn scroll_markers(ui: &egui::Ui, view: Rect, n: usize, marks: &[(usize, bool, bool)]) {
    if marks.is_empty() {
        return;
    }
    let p = ui.painter();
    let x = view.right() - 7.0;
    let h = (view.height() / n as f32).max(2.0);
    for &(row, del, add) in marks {
        let y = view.top() + row as f32 / n as f32 * view.height();
        let r = Rect::from_min_size(pos2(x, y), vec2(5.0, h));
        match (del, add) {
            (true, true) => {
                p.rect_filled(r.with_max_x(r.center().x), 0.0, theme::c().red);
                p.rect_filled(r.with_min_x(r.center().x), 0.0, theme::c().green);
            }
            (true, false) => {
                p.rect_filled(r, 0.0, theme::c().red);
            }
            _ => {
                p.rect_filled(r, 0.0, theme::c().green);
            }
        }
    }
}

/// Horizontal scrolling for long lines: wheel (Shift+wheel, touchpad) and the draggable bar at the bottom.
fn horizontal_scroll(ui: &egui::Ui, dv: &mut DiffView, view: Rect, code_left: f32) {
    let char_w = ui.fonts_mut(|f| f.glyph_width(&FontId::monospace(12.5), 'M'));
    // In split view the code column has half the width (both sides scroll together).
    let code_w = if dv.split_view && dv.mode != Mode::Blame { view.width() / 2.0 - GUTTER } else { view.right() - code_left };
    let max = (dv.longest as f32 * char_w + 24.0 - code_w).max(0.0);
    if ui.rect_contains_pointer(view) {
        let (dx, shift_dy) = ui.input(|i| (i.smooth_scroll_delta.x, if i.modifiers.shift { i.smooth_scroll_delta.y } else { 0.0 }));
        dv.hscroll -= dx + shift_dy;
    }
    if let Some((left, right)) = dv.reveal_x.take()
        && (left < dv.hscroll || right > dv.hscroll + code_w - 20.0)
    {
        // Back to the start of the line if the match fits there, otherwise with some text before it.
        dv.hscroll = if right <= code_w - 20.0 { 0.0 } else { left - code_w / 3.0 };
        ui.ctx().request_repaint();
    }
    dv.hscroll = dv.hscroll.clamp(0.0, max);
    if max <= 0.0 {
        return;
    }
    let track = Rect::from_min_max(pos2(code_left, view.bottom() - 7.0), pos2(view.right() - 14.0, view.bottom() - 2.0));
    let thumb_w = (track.width() * code_w / (code_w + max)).max(24.0);
    let resp = ui.interact(track, ui.scope_id().with("diff_hscroll"), Sense::drag());
    if resp.dragged() {
        dv.hscroll = (dv.hscroll + resp.drag_delta().x * max / (track.width() - thumb_w)).clamp(0.0, max);
    }
    let x = track.left() + (track.width() - thumb_w) * dv.hscroll / max;
    let color = if resp.hovered() || resp.dragged() { theme::c().text_dim } else { theme::c().text_dim.gamma_multiply(0.45) };
    ui.painter().rect_filled(Rect::from_min_size(pos2(x, track.top()), vec2(thumb_w, track.height())), 3.0, color);
}

/// Commit history of the file; the change made by the clicked commit is shown on the right.
fn history_list(ui: &mut egui::Ui, dv: &mut DiffView, actions: &mut Vec<Action>) {
    let Some(history) = &dv.history else {
        if dv.show_failed(ui) {
            return;
        }
        ui.centered_and_justified(|ui| ui.spinner());
        return;
    };
    let mut pick = None;
    egui::ScrollArea::vertical().auto_shrink(false).show_rows(ui, 44.0, history.len(), |ui, range| {
        for k in range {
            let e = &history[k];
            let (rect, resp) = ui.allocate_exact_size(vec2(ui.available_width(), 44.0), Sense::click());
            let p = ui.painter_at(rect);
            if dv.hist_sel == Some(k) {
                p.rect_filled(rect, 0.0, theme::c().row_selected);
            } else if resp.hovered() {
                p.rect_filled(rect, 0.0, theme::c().panel_hi);
            }
            crate::rows::name(&resp, &e.summary);
            let x = rect.left() + 10.0;
            p.text(pos2(x, rect.top() + 13.0), Align2::LEFT_CENTER, &e.summary, FontId::proportional(13.5), theme::c().text);
            let meta = format!("{} · {} · {}", e.author, theme::fmt_time(e.time), short(e.id));
            p.text(pos2(x, rect.top() + 31.0), Align2::LEFT_CENTER, &meta, FontId::proportional(11.5), theme::c().text_dim);
            if resp.on_hover_text(format!("{}\n{meta}", e.summary)).clicked() {
                pick = Some(k);
            }
        }
    });
    if let Some(k) = pick
        && dv.hist_sel != Some(k)
    {
        let e = &history[k];
        (dv.source, dv.path) = (DiffSource::Commit(e.id), e.path.clone());
        dv.hist_sel = Some(k);
        dv.hscroll = 0.0;
        dv.loading = true;
        actions.push(Action::ReloadDiff);
    }
}

fn paint_split(p: &Painter, rect: Rect, i: usize, row: &SplitRow, cx: &Ctx) {
    match row {
        SplitRow::Header(_, h) => paint_header(p, rect, h),
        SplitRow::Pair(a, b) => {
            let mid = rect.center().x;
            let left = Rect::from_x_y_ranges(rect.left()..=mid - 1.0, rect.y_range());
            let right = Rect::from_x_y_ranges(mid + 1.0..=rect.right(), rect.y_range());
            paint_side(p, left, i, a.as_ref(), true, cx);
            paint_side(p, right, i, b.as_ref(), false, cx);
        }
    }
}

fn paint_side(p: &Painter, r: Rect, i: usize, line: Option<&Line>, old: bool, cx: &Ctx) {
    let p = p.with_clip_rect(r);
    let Some(l) = line else {
        hatch(&p, r);
        return;
    };
    let (bg, mark) = match l.kind {
        LineKind::Del => (Some(theme::c().del_bg), "−"),
        LineKind::Add => (Some(theme::c().add_bg), "+"),
        LineKind::Context => (None, ""),
    };
    if let Some(bg) = bg {
        p.rect_filled(r, 0.0, bg);
    }
    mark_selected(&p, r, l, cx.sel);
    let no = if old { l.old_no } else { l.new_no };
    gutter(&p, r, no, mark);
    if let Some(part) = cx.text.and_then(|s| s.on(i, !old, &l.text)) {
        diff_select::paint(&p, r, r.left() + GUTTER, &l.text, part, cx.hscroll);
    }
    code(&p, r, r.left() + GUTTER, l, (i, !old || l.kind == LineKind::Context), cx);
}

fn paint_inline(p: &Painter, rect: Rect, i: usize, row: &InlineRow, cx: &Ctx) {
    let l = match row {
        InlineRow::Header(_, h) => return paint_header(p, rect, h),
        InlineRow::Line(l) => l,
    };
    let (bg, mark) = match l.kind {
        LineKind::Del => (Some(theme::c().del_bg), "−"),
        LineKind::Add => (Some(theme::c().add_bg), "+"),
        LineKind::Context => (None, ""),
    };
    if let Some(bg) = bg {
        p.rect_filled(rect, 0.0, bg);
    }
    mark_selected(p, rect, l, cx.sel);
    let font = FontId::monospace(11.5);
    let y = rect.center().y;
    for (x, no) in [(rect.left() + 40.0, l.old_no), (rect.left() + 84.0, l.new_no)] {
        if let Some(no) = no {
            p.text(pos2(x, y), Align2::RIGHT_CENTER, no.to_string(), font.clone(), theme::c().text_dim);
        }
    }
    p.text(pos2(rect.left() + 92.0, y), Align2::LEFT_CENTER, mark, font, theme::c().text_dim);
    if let Some(part) = cx.text.and_then(|s| s.on(i, true, &l.text)) {
        diff_select::paint(p, rect, rect.left() + INLINE_GUTTER, &l.text, part, cx.hscroll);
    }
    code(p, rect, rect.left() + INLINE_GUTTER, l, (i, true), cx);
}

/// Selected line: blue tint and a stripe on the left.
fn mark_selected(p: &Painter, r: Rect, l: &Line, sel: &HashSet<(usize, usize)>) {
    if sel.contains(&(l.hunk, l.idx)) {
        p.rect_filled(r, 0.0, theme::c().accent.gamma_multiply(0.35));
        p.rect_filled(Rect::from_min_size(r.left_top(), vec2(3.0, r.height())), 0.0, theme::c().accent);
    }
}

fn paint_header(p: &Painter, rect: Rect, text: &str) {
    p.rect_filled(rect, 0.0, theme::c().header);
    p.text(pos2(rect.left() + 10.0, rect.center().y), Align2::LEFT_CENTER, text, FontId::monospace(11.5), theme::c().text_dim);
}

fn gutter(p: &Painter, r: Rect, no: Option<u32>, mark: &str) {
    let font = FontId::monospace(11.5);
    let y = r.center().y;
    if let Some(no) = no {
        p.text(pos2(r.left() + 40.0, y), Align2::RIGHT_CENTER, no.to_string(), font.clone(), theme::c().text_dim);
    }
    p.text(pos2(r.left() + 44.0, y), Align2::LEFT_CENTER, mark, font, theme::c().text_dim);
}

/// Code text: colored (if available), shifted by the horizontal scroll and never spilling over the gutter.
/// `at`: the line's place in the search (row, whether it is the right column).
fn code(p: &Painter, row: Rect, left: f32, l: &Line, at: (usize, bool), cx: &Ctx) {
    code_text(p, row, left, &l.text, cx.hl.get(l), cx.hscroll, cx.search.map(|s| (s, at)));
}

fn code_text(p: &Painter, row: Rect, left: f32, text: &str, spans: Option<&Spans>, hscroll: f32, search: Option<(&DiffSearch, (usize, bool))>) {
    let p = p.with_clip_rect(p.clip_rect().intersect(row.with_min_x(left - 2.0)));
    let font = FontId::monospace(12.5);
    let fmt = |c: Color32| TextFormat { font_id: font.clone(), color: c, ..Default::default() };
    let mut job = LayoutJob::default();
    match spans {
        Some(spans) if !spans.is_empty() => append_spans(&mut job, text, spans, &fmt),
        _ => job.append(text, 0.0, fmt(theme::c().text)),
    }
    if let Some((search, (i, right))) = search {
        search.mark(&mut job, i, right);
    }
    let galley = p.layout_job(job);
    let y = row.center().y - galley.size().y / 2.0;
    p.galley(pos2(left - hscroll, y), galley, theme::c().text);
}

fn append_spans(job: &mut LayoutJob, text: &str, spans: &Spans, fmt: &dyn Fn(Color32) -> TextFormat) {
    let mut pos = 0;
    for (r, c) in spans {
        if r.start > pos {
            job.append(&text[pos..r.start], 0.0, fmt(theme::c().text));
        }
        job.append(&text[r.clone()], 0.0, fmt(*c));
        pos = r.end;
    }
    if pos < text.len() {
        job.append(&text[pos..], 0.0, fmt(theme::c().text));
    }
}

/// Diagonal hatching for a line without a counterpart.
fn hatch(p: &Painter, r: Rect) {
    p.rect_filled(r, 0.0, theme::c().bg);
    let h = r.height();
    let mut x = r.left() - h;
    while x < r.right() {
        p.line_segment([pos2(x, r.bottom()), pos2(x + h, r.top())], Stroke::new(1.0, theme::c().text_dim.gamma_multiply(0.15)));
        x += 7.0;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use eframe::egui::{Event, Key, Modifiers, RawInput};
    use gc_git::Hunk;

    fn diff(lines: Vec<(LineKind, String)>) -> FileDiff {
        let lines = lines
            .into_iter()
            .enumerate()
            .map(|(i, (kind, text))| Line { kind, old_no: Some(i as u32), new_no: Some(i as u32), text, hunk: 0, idx: i })
            .collect();
        FileDiff { hunks: vec![Hunk { header: "@@ needle @@".into(), lines }], ..Default::default() }
    }

    struct Ui(egui::Context);

    impl Ui {
        fn frame(&self, dv: &mut DiffView, events: Vec<Event>) {
            let input = RawInput { screen_rect: Some(Rect::from_min_size(pos2(0.0, 0.0), vec2(900.0, 400.0))), events, ..Default::default() };
            self.0.run_ui(input, |ui| show(ui, dv, &mut Vec::new())).drop_without_applying_deltas();
        }

        fn key(&self, dv: &mut DiffView, key: Key, modifiers: Modifiers) {
            for pressed in [true, false] {
                self.frame(dv, vec![Event::Key { key, physical_key: None, pressed, repeat: false, modifiers }]);
            }
            self.frame(dv, vec![]);
        }
    }

    /// 200 lines; "needle" is deleted and added in row 101 and stands far right, after tabs, in row 151.
    fn long_diff() -> FileDiff {
        diff((0..200)
            .flat_map(|i| match i {
                100 => vec![(LineKind::Del, "old Needle".into()), (LineKind::Add, "new needle".into())],
                150 => vec![(LineKind::Context, format!("{}needle", "\t".repeat(100)))],
                _ => vec![(LineKind::Context, format!("line {i}"))],
            })
            .collect())
    }

    #[test]
    fn find_types_jumps_and_closes() {
        let ui = Ui(egui::Context::default());
        for split in [true, false] {
            let mut dv = DiffView::new(DiffSource::WorkTree, "a.txt".into(), false, split);
            dv.set_data(Ok((long_diff(), Highlight::default())));
            dv.jump = None;
            dv.open_search();
            ui.frame(&mut dv, vec![]);
            ui.frame(&mut dv, vec![Event::Text("needle".into())]);
            for _ in 0..2 {
                ui.frame(&mut dv, vec![]);
            }
            let first = 101;
            assert!(dv.visible.contains(&first), "typing scrolls to the match: {:?}", dv.visible);
            assert_eq!(dv.lines().filter(|l| l.2.to_lowercase().contains("needle")).count(), 3, "context counts once, the header not at all");

            let far = if split { 151 } else { 152 };
            for _ in 0..2 {
                assert!(!dv.visible.contains(&far));
                assert_eq!(dv.hscroll, 0.0);
                ui.key(&mut dv, Key::Enter, Modifiers::NONE);
            }
            assert!(dv.visible.contains(&far), "{:?}", dv.visible);
            assert!(dv.hscroll > 1000.0, "scrolled sideways past the tabs: {}", dv.hscroll);
            ui.key(&mut dv, Key::Enter, Modifiers::SHIFT);
            assert!(dv.visible.contains(&first));
            assert_eq!(dv.hscroll, 0.0);

            // The file changed on disk: the view stays where it is.
            let before = dv.visible.clone();
            dv.set_data(Ok((long_diff(), Highlight::default())));
            ui.frame(&mut dv, vec![]);
            assert_eq!(dv.visible, before);
            // Shorter content: old matches point past the end and must not be drawn or jumped to.
            dv.set_data(Ok((diff(vec![(LineKind::Add, "ş".into())]), Highlight::default())));
            ui.key(&mut dv, Key::Enter, Modifiers::NONE);

            ui.key(&mut dv, Key::Escape, Modifiers::NONE);
            assert!(dv.search.is_none());
        }
    }

    fn button(pos: egui::Pos2, pressed: bool) -> Event {
        Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed, modifiers: Modifiers::NONE }
    }

    #[test]
    fn dragging_out_of_the_view_scrolls_on() {
        let ui = Ui(egui::Context::default());
        for split in [true, false] {
            let mut dv = DiffView::new(DiffSource::WorkTree, "a.txt".into(), false, split);
            dv.set_data(Ok((long_diff(), Highlight::default())));
            dv.jump = None;
            ui.frame(&mut dv, vec![]);
            ui.frame(&mut dv, vec![]);
            let (start, below) = (pos2(400.0, 300.0), pos2(5000.0, 5000.0));
            ui.frame(&mut dv, vec![Event::PointerMoved(start)]);
            ui.frame(&mut dv, vec![button(start, true)]);
            ui.frame(&mut dv, vec![Event::PointerMoved(below)]);
            for _ in 0..60 {
                ui.frame(&mut dv, vec![]);
            }
            assert!(dv.visible.contains(&(dv.lines().last().unwrap().0)), "{:?}", dv.visible);
            assert!(dv.hscroll > 100.0, "{}", dv.hscroll);
            ui.frame(&mut dv, vec![button(below, false)]);
            assert!(dv.selected_text().unwrap().ends_with("line 198\nline 199"));

            let kept = dv.selected_text();
            dv.set_data(Ok((long_diff(), Highlight::default())));
            assert_eq!(dv.selected_text(), kept, "read again without a change");
            dv.set_data(Ok((diff(vec![(LineKind::Add, "ş".into())]), Highlight::default())));
            assert!(dv.text.is_none(), "the text is gone");
        }
    }

    #[test]
    fn stays_at_the_first_change_when_the_view_gets_longer() {
        let ui = Ui(egui::Context::default());
        let lines = |n: usize, change: usize| diff((0..n).map(|i| (if i == change { LineKind::Add } else { LineKind::Context }, format!("line {i}"))).collect());
        let mut dv = DiffView::new(DiffSource::WorkTree, "a.txt".into(), false, true);
        for (n, change) in [(100, 3), (6000, 399)] {
            dv.focus_first = true;
            dv.set_data(Ok((lines(n, change), Highlight::default())));
            for _ in 0..30 {
                ui.frame(&mut dv, vec![]);
            }
            assert!(dv.visible.contains(&change), "{:?}", dv.visible);
        }
    }

    #[test]
    fn find_works_in_blame_and_waits_for_content() {
        let ui = Ui(egui::Context::default());
        let mut dv = DiffView::new(DiffSource::WorkTree, "a.txt".into(), false, true);
        dv.mode = Mode::Blame;
        dv.open_search();
        ui.frame(&mut dv, vec![]);
        ui.frame(&mut dv, vec![Event::Text("needle".into())]);
        assert!(!dv.has_lines());
        let line = |i: usize| gc_git::BlameLine {
            id: gc_git::Oid::ZERO_SHA1,
            author: "a".into(),
            time: 0,
            first: i == 0,
            text: if i == 120 { "a needle".into() } else { "x".into() },
            path: "a.txt".into(),
            line: i + 1,
            message: "m".into(),
            root: false,
        };
        dv.set_blame(BlamePage { path: "a.txt".into(), at: None, lines: (0..200).map(line).collect(), spans: Vec::new() });
        ui.frame(&mut dv, vec![]);
        ui.key(&mut dv, Key::Enter, Modifiers::NONE);
        assert!(dv.visible.contains(&120), "{:?}", dv.visible);
    }
}
