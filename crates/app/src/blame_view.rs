//! Blame: the commit that last changed each line. From a line you can go to its commit, or to the blame of the file as
//! it was before that commit, and so on until the line first appeared.

use std::path::Path;

use eframe::egui::{self, pos2, vec2, Align2, CursorIcon, FontId, Frame, Margin, Rect, RichText, Sense, Stroke};
use gc_git::{short, BlameLine, Oid};

use super::{code_text, columns, horizontal_scroll, DiffView, ROW_H};
use crate::app::Action;
use crate::highlight::{highlight_lines, Spans};
use crate::i18n::t;
use crate::tf;
use crate::theme::{self, icons};

const INFO_W: f32 = 300.0;

/// One version of the file.
pub struct BlamePage {
    pub path: String,
    /// `None`: the version the diff was opened for.
    pub(super) at: Option<Oid>,
    pub lines: Vec<BlameLine>,
    pub(super) spans: Vec<Spans>,
}

/// Reads the blame of a file as it is in commit `at` (otherwise HEAD).
pub fn read_blame(repo: &Path, file: &str, at: Option<Oid>) -> Result<BlamePage, String> {
    let lines = gc_git::blame(repo, file, at).map_err(|e| e.message().to_owned())?;
    let spans = highlight_lines(file, lines.iter().map(|l| l.text.as_str()));
    Ok(BlamePage { path: file.to_owned(), at, lines, spans })
}

/// The way back in time from the version the diff was opened for.
#[derive(Default)]
pub struct Walk {
    /// The newer versions, and the commit each was left at; the version on screen is in `DiffView::blame`.
    left: Vec<(BlamePage, Step)>,
    /// The step being loaded.
    loading: Option<Step>,
    /// Where to scroll the version that just came on screen: this row to this height.
    place: Option<(usize, f32)>,
}

/// To the version before a commit.
#[derive(Clone)]
pub struct Step {
    commit: Oid,
    /// Path of the file in that commit.
    path: String,
    summary: String,
    /// The height of the line on screen, so that it stays under the pointer.
    y: f32,
}

impl DiffView {
    pub fn set_blame(&mut self, page: BlamePage) {
        // Loaded twice (the user left and came back while it was loading): don't write over an older version.
        if self.walk.left.is_empty() {
            self.blame = Some(page);
            self.content_changed();
        }
    }

    /// The step that was loading, if it is this one; the user may have left the blame meanwhile.
    pub fn end_step(&mut self, commit: Oid, path: &str) -> Option<Step> {
        self.walk.loading.take_if(|s| s.commit == commit && s.path == path)
    }

    pub fn step_back(&mut self, step: Step, page: BlamePage, line: usize) {
        let Some(newer) = self.blame.replace(page) else { return };
        self.walk.place = Some((line.saturating_sub(1), step.y));
        self.walk.left.push((newer, step));
        self.hscroll = 0.0;
        self.content_changed();
    }

    /// Back to the version before the last step; egui still has its scroll position.
    fn step_forward(&mut self) {
        self.walk.loading = None;
        if let Some((page, _)) = self.walk.left.pop() {
            self.blame = Some(page);
            self.walk.place = None;
            self.hscroll = 0.0;
            self.content_changed();
        }
    }

    /// The next time, the blame starts at the version the diff was opened for.
    pub(super) fn leave_blame(&mut self) {
        self.walk.left.truncate(1);
        self.step_forward();
    }
}

/// Author · date · sha at the start of a group, and a stripe in the commit's own color on the left.
pub(super) fn show(ui: &mut egui::Ui, dv: &mut DiffView, actions: &mut Vec<Action>) {
    let jump = dv.reveal_match(ui);
    if !dv.walk.left.is_empty() || dv.walk.loading.is_some() {
        walk_bar(ui, dv);
    }
    let Some(page) = &dv.blame else {
        if dv.show_failed(ui) {
            return;
        }
        ui.centered_and_justified(|ui| ui.spinner());
        return;
    };
    ui.spacing_mut().item_spacing = vec2(0.0, 0.0);
    let hscroll = dv.hscroll;
    let mut area = egui::ScrollArea::vertical().id_salt(("blame", &page.path, page.at)).auto_shrink(false);
    // Measured on the screen, because the bar above moves the top of the list.
    let place = dv.walk.place.take().map(|(row, y)| (row, y - ui.available_rect_before_wrap().top()));
    if let Some((row, below_top)) = jump.map(|row| (row, 80.0)).or(place) {
        area = area.vertical_scroll_offset((row as f32 * ROW_H - below_top).max(0.0));
    }
    let search = dv.search.as_ref();
    let busy = dv.walk.loading.is_some();
    let mut before = None;
    let mut visible = 0..0;
    let out = area.show_rows(ui, ROW_H, page.lines.len(), |ui, range| {
        visible = range.clone();
        for i in range {
            let l = &page.lines[i];
            let (rect, resp) = ui.allocate_exact_size(vec2(ui.available_width(), ROW_H), Sense::click());
            crate::rows::name(&resp, &format!("{}: {}", l.author, l.text));
            let p = ui.painter_at(rect);
            let info = rect.with_max_x(rect.left() + INFO_W);
            let on_info = resp.hover_pos().is_some_and(|pos| pos.x < info.right());
            p.rect_filled(info, 0.0, if on_info { theme::c().panel_hi } else { theme::c().panel });
            p.rect_filled(Rect::from_min_size(pos2(info.right() - 3.0, rect.top()), vec2(3.0, ROW_H)), 0.0, theme::lane(l.id.as_bytes()[0] as usize));
            if l.first {
                p.hline(rect.x_range(), rect.top(), Stroke::new(1.0, theme::c().border));
                let meta = format!("{} · {}", l.author, theme::fmt_time(l.time));
                let ip = p.with_clip_rect(info.shrink2(vec2(8.0, 0.0)).with_max_x(info.right() - 64.0));
                ip.text(pos2(info.left() + 8.0, rect.center().y), Align2::LEFT_CENTER, meta, FontId::proportional(11.5), theme::c().text_dim);
                p.text(pos2(info.right() - 10.0, rect.center().y), Align2::RIGHT_CENTER, short(l.id), FontId::monospace(11.0), theme::c().text_dim);
            }
            if resp.hovered() {
                p.rect_filled(rect.with_min_x(info.right()), 0.0, theme::c().text.gamma_multiply(0.05));
            }
            let font = FontId::monospace(11.5);
            p.text(pos2(info.right() + 44.0, rect.center().y), Align2::RIGHT_CENTER, (i + 1).to_string(), font, theme::c().text_dim);
            code_text(&p, rect, info.right() + 56.0, &l.text, page.spans.get(i), hscroll, search.map(|s| (s, (i, true))));

            // Without a pointer: chosen with the keyboard.
            if resp.clicked() && resp.interact_pointer_pos().is_none_or(|pos| pos.x < info.right()) {
                actions.push(Action::Reveal(l.id));
            }
            resp.context_menu(|ui| {
                if ui.button(t("Show commit in the graph")).clicked() {
                    actions.push(Action::Reveal(l.id));
                    ui.close();
                }
                let r = ui.add_enabled(!l.root && !busy, egui::Button::new(t("Blame before this commit")));
                let r = if l.root { r.on_disabled_hover_text(t("Nothing came before this commit in this repo.")) } else { r };
                if r.clicked() {
                    before = Some(i);
                    ui.close();
                }
                ui.separator();
                if ui.button(t("Copy SHA")).clicked() {
                    actions.push(Action::Copy(l.id.to_string()));
                    ui.close();
                }
            });
            if on_info {
                resp.on_hover_cursor(CursorIcon::PointingHand).on_hover_ui_at_pointer(|ui| commit_tip(ui, l));
            }
        }
    });
    if let Some(i) = before {
        let l = &page.lines[i];
        let y = out.inner_rect.top() + i as f32 * ROW_H - out.state.clamped_offset().y;
        let summary = l.message.lines().next().unwrap_or_default().to_owned();
        actions.push(Action::BlameBefore { commit: l.id, path: l.path.to_string(), line: l.line });
        dv.walk.loading = Some(Step { commit: l.id, path: l.path.to_string(), summary, y });
    }
    let view = out.inner_rect;
    dv.visible = visible;
    dv.longest = page.lines.iter().map(|l| columns(&l.text)).max().unwrap_or(0);
    horizontal_scroll(ui, dv, view, view.left() + INFO_W + 56.0);
}

/// Which older version is on screen, and the way back.
fn walk_bar(ui: &mut egui::Ui, dv: &mut DiffView) {
    let mut back = false;
    egui::Panel::top("blame_walk").frame(Frame::NONE.fill(theme::c().panel_hi).inner_margin(Margin::symmetric(10, 4))).show(ui, |ui| {
        ui.horizontal(|ui| {
            // First, so that a long summary can't push it out.
            if dv.walk.loading.is_some() {
                ui.spinner();
                ui.label(RichText::new(t("Loading…")).color(theme::c().text_dim));
            }
            if let Some((_, step)) = dv.walk.left.last() {
                back = ui.button(format!("{}  {}", icons::ARROW_LEFT, t("Back"))).on_hover_text(t("Back to the newer version")).clicked();
                let text = tf!("Before {sha}: {summary}", sha = short(step.commit), summary = step.summary);
                // The header shows the name of the version the diff was opened for.
                let path = dv.blame.as_ref().map(|p| p.path.as_str()).filter(|p| *p != dv.path);
                let text = path.map_or(text.clone(), |p| format!("{p}  ·  {text}"));
                ui.add(egui::Label::new(RichText::new(&text).color(theme::c().text)).truncate());
            }
        });
    });
    if back {
        dv.step_forward();
    }
}

/// The commit of a line. A very long message is cut, so that the hint below it stays on screen.
fn commit_tip(ui: &mut egui::Ui, l: &BlameLine) {
    const LINES: usize = 12;
    const CHARS: usize = 800;
    ui.set_max_width(460.0);
    let mut text: String = l.message.lines().take(LINES).collect::<Vec<_>>().join("\n").chars().take(CHARS).collect();
    if text.len() < l.message.len() {
        text.push('…');
    }
    if !text.is_empty() {
        ui.label(RichText::new(text).color(theme::c().text));
    }
    ui.label(RichText::new(format!("{} · {} · {}", l.author, theme::fmt_time(l.time), short(l.id))).color(theme::c().text_dim));
    ui.label(RichText::new(t("Click to show the commit in the graph, right-click for more")).small().color(theme::c().text_dim));
}

#[cfg(test)]
mod tests {
    use super::*;
    use gc_git::DiffSource;

    fn page(path: &str) -> BlamePage {
        BlamePage { path: path.into(), at: None, lines: Vec::new(), spans: Vec::new() }
    }

    fn step() -> Step {
        Step { commit: Oid::ZERO_SHA1, path: "new".into(), summary: String::new(), y: 0.0 }
    }

    #[test]
    fn late_answers_do_not_disturb_the_walk() {
        let mut dv = DiffView::new(DiffSource::WorkTree, "new".into(), false, false);
        let shown = |dv: &DiffView| dv.blame.as_ref().map(|p| p.path.clone()).unwrap();
        dv.set_blame(page("new"));
        dv.walk.loading = Some(step());
        assert!(dv.end_step(Oid::ZERO_SHA1, "other").is_none(), "the answer to an earlier question");
        let done = dv.end_step(Oid::ZERO_SHA1, "new").unwrap();
        dv.step_back(done, page("old"), 1);
        // The blame was asked for twice; the second answer comes only now.
        dv.set_blame(page("new"));
        assert_eq!(shown(&dv), "old");

        dv.walk.loading = Some(step());
        dv.step_back(step(), page("older"), 1);
        dv.walk.loading = Some(step());
        dv.leave_blame();
        assert_eq!(shown(&dv), "new", "all the way back");
        assert!(dv.end_step(Oid::ZERO_SHA1, "new").is_none(), "no longer wanted");
    }
}
