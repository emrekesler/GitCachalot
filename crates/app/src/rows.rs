//! The full-width, GitKraken-style row shared by the left panel and the file tree.

use eframe::egui::text::{LayoutJob, TextWrapping};
use eframe::egui::{self, pos2, vec2, Align2, Color32, FontId, Rect, Response, Sense};

use crate::theme::{self, icons};

pub struct Row<'a> {
    pub depth: usize,
    /// For a folder, whether it is open or closed.
    pub caret: Option<bool>,
    pub icon: &'a str,
    pub icon_color: Color32,
    pub text: &'a str,
    pub text_color: Color32,
    pub bg: Option<Color32>,
    /// Green check box at the far left of the row (the checked-out branch).
    pub checked: bool,
    /// Small right-aligned labels (counts, ↑↓).
    pub right: Vec<(String, Color32)>,
    /// Small labels right after the text (change counts of a closed folder).
    pub after: Vec<(String, Color32)>,
    /// Width kept free at the right end, for a button drawn over the row.
    pub reserved: f32,
    pub height: f32,
    pub size: f32,
    /// `click_and_drag` for rows that can be dragged (branches).
    pub sense: Sense,
    /// Show the whole text on hover when it doesn't fit; off for rows that have a tooltip of their own.
    pub tip: bool,
}

/// Lays out a single line, cut with "…" at `width`.
pub fn one_line(p: &egui::Painter, text: &str, font: FontId, color: Color32, width: f32) -> std::sync::Arc<egui::Galley> {
    let mut job = LayoutJob::simple_singleline(text.to_owned(), font, color);
    job.wrap = TextWrapping { max_width: width.max(0.0), max_rows: 1, break_anywhere: true, overflow_character: Some('…') };
    p.layout_job(job)
}

/// Names something drawn by hand, or a button that shows only an icon, for screen readers and UI tests.
pub fn name(r: &Response, label: &str) {
    r.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, r.enabled(), label));
}

impl<'a> Row<'a> {
    pub fn new(text: &'a str, size: f32) -> Self {
        Self {
            depth: 0,
            caret: None,
            icon: "",
            icon_color: theme::c().text_dim,
            text,
            text_color: theme::c().text,
            bg: None,
            checked: false,
            right: Vec::new(),
            after: Vec::new(),
            reserved: 0.0,
            height: size + 10.0,
            size,
            sense: Sense::click(),
            tip: true,
        }
    }

    pub fn show(self, ui: &mut egui::Ui) -> Response {
        let (rect, resp) = ui.allocate_exact_size(vec2(ui.available_width(), self.height), self.sense);
        let p = ui.painter_at(rect);
        if let Some(bg) = self.bg.or_else(|| resp.hovered().then_some(theme::c().row_hover)) {
            p.rect_filled(rect.shrink2(vec2(4.0, 1.0)), 4.0, bg);
        }
        let y = rect.center().y;
        let font = FontId::proportional(self.size);
        if self.checked {
            let b = Rect::from_center_size(pos2(rect.left() + 13.0, y), vec2(14.0, 14.0));
            p.rect_filled(b, 3.0, theme::c().accent);
            p.text(b.center(), Align2::CENTER_CENTER, icons::CHECK, FontId::proportional(11.0), Color32::WHITE);
        }
        // Every row reserves the arrow column: the icon of a row without an arrow lines up with the icon of a folder
        // at the same depth and with that of the header above (like GitKraken). The check box falls into the space at
        // the far left.
        let mut x = rect.left() + 8.0 + self.depth as f32 * 16.0;
        if let Some(open) = self.caret {
            let caret = if open { icons::CARET_DOWN } else { icons::CARET_RIGHT };
            p.text(pos2(x, y), Align2::LEFT_CENTER, caret, FontId::proportional(self.size - 2.0), theme::c().text_dim);
        }
        x += 16.0;
        if !self.icon.is_empty() {
            p.text(pos2(x, y), Align2::LEFT_CENTER, self.icon, font.clone(), self.icon_color);
            x += self.size + 6.0;
        }
        let mut right_x = rect.right() - 8.0 - self.reserved;
        for (text, color) in self.right.iter().rev() {
            // A label can be a branch name; it leaves at least half of the row to the text.
            let label = one_line(&p, text, FontId::proportional(self.size - 1.0), *color, rect.width() * 0.5);
            right_x -= label.size().x;
            p.galley(pos2(right_x, y - label.size().y / 2.0), label, *color);
            right_x -= 6.0;
        }
        let clip = p.with_clip_rect(Rect::from_x_y_ranges(x..=right_x, rect.y_range()));
        let galley = one_line(&clip, self.text, font, self.text_color, right_x - x);
        let cut = galley.elided;
        let mut after_x = x + galley.size().x + 10.0;
        clip.galley(pos2(x, y - galley.size().y / 2.0), galley, self.text_color);
        for (text, color) in &self.after {
            after_x = clip.text(pos2(after_x, y), Align2::LEFT_CENTER, text, FontId::proportional(self.size - 1.0), *color).right() + 8.0;
        }
        name(&resp, self.text);
        if cut && self.tip { resp.on_hover_text(self.text) } else { resp }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_long_name_stays_clear_of_the_reserved_end() {
        let cut = |reserved: f32| {
            let ctx = egui::Context::default();
            let mut open = false;
            ctx.global_style_mut(|s| s.interaction.tooltip_delay = 0.0);
            for _ in 0..6 {
                let input = egui::RawInput {
                    screen_rect: Some(Rect::from_min_size(pos2(0.0, 0.0), vec2(340.0, 400.0))),
                    events: vec![egui::Event::PointerMoved(pos2(60.0, 12.0))],
                    ..Default::default()
                };
                ctx.run_ui(input, |ui| {
                    let mut row = Row::new("Unstaged Files (1000/10000)", 14.5);
                    row.reserved = reserved;
                    open = row.show(ui).is_tooltip_open();
                })
                .drop_without_applying_deltas();
            }
            open
        };
        assert!(!cut(0.0));
        assert!(cut(150.0), "cut, with the whole text on hover");
    }

    #[test]
    fn a_name_that_does_not_fit_is_shown_whole_on_hover() {
        let long = "feature/a-branch-name-that-is-far-too-long-for-the-panel";
        let shown = |text: &str, tip: bool| {
            let ctx = egui::Context::default();
            ctx.global_style_mut(|s| s.interaction.tooltip_delay = 0.0);
            let mut open = false;
            for _ in 0..6 {
                let input = egui::RawInput {
                    screen_rect: Some(Rect::from_min_size(pos2(0.0, 0.0), vec2(180.0, 400.0))),
                    events: vec![egui::Event::PointerMoved(pos2(60.0, 12.0))],
                    ..Default::default()
                };
                ctx.run_ui(input, |ui| {
                    let mut row = Row::new(text, 13.0);
                    row.tip = tip;
                    let r = row.show(ui);
                    open = r.is_tooltip_open();
                })
                .drop_without_applying_deltas();
            }
            open
        };
        assert!(shown(long, true));
        assert!(!shown("main", true));
        assert!(!shown(long, false), "the row has its own tooltip");
    }
}
