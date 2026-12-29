//! Conflict resolution screen: ours / theirs side by side for each conflict, and a "Result" that is produced from the
//! choices and can be edited by hand. Saving writes the file and stages it (which counts as resolved).

use eframe::egui::{self, pos2, vec2, Align, Color32, Frame, Galley, Layout, Margin, Pos2, Rect, RichText, ScrollArea, Stroke, TextEdit};
use gc_git::{has_markers, parse_conflicts, places, resolve, Choice, Segment};

use crate::app::Action;
use crate::i18n::t;
use crate::tf;
use crate::theme::{self, icons};

pub struct ConflictView {
    pub path: String,
    segments: Vec<Segment>,
    choices: Vec<Choice>,
    output: String,
    /// The result was changed by hand, so the positions computed from the choices no longer fit it.
    edited: bool,
    /// Conflict the result should scroll to.
    scroll_to: Option<usize>,
}

impl ConflictView {
    pub fn new(path: String, content: &str) -> Self {
        let segments = parse_conflicts(content);
        let n = segments.iter().filter(|s| matches!(s, Segment::Conflict(_))).count();
        let choices = vec![Choice::default(); n];
        let output = resolve(&segments, &choices);
        Self { path, segments, choices, output, edited: false, scroll_to: Some(0) }
    }

    /// Whether closing it would lose a choice or an edit.
    pub fn unsaved(&self) -> bool {
        self.edited || self.choices.iter().any(|c| c.ours || c.theirs)
    }

    fn choose_all(&mut self, choice: Choice) {
        self.choices.fill(choice);
        self.regenerate();
    }

    #[cfg(test)]
    pub fn choose_all_ours(&mut self) {
        self.choose_all(Choice { ours: true, theirs: false });
    }

    fn regenerate(&mut self) {
        self.output = resolve(&self.segments, &self.choices);
        self.edited = false;
    }
}

pub fn show(ui: &mut egui::Ui, cv: &mut ConflictView, actions: &mut Vec<Action>) {
    let total = cv.choices.len();
    let done = cv.choices.iter().filter(|c| c.ours || c.theirs).count();
    let resolved = !has_markers(&cv.output);

    egui::Panel::top("conflict_header")
        .frame(Frame::NONE.fill(theme::c().panel).inner_margin(Margin::symmetric(10, 6)))
        .show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    let x = ui.button(icons::X).on_hover_text(t("Close"));
                    crate::rows::name(&x, t("Close"));
                    if x.clicked() {
                        actions.push(Action::CloseConflict);
                    }
                    let save = egui::Button::new(t("Save and mark resolved")).fill(theme::c().green.gamma_multiply(0.55));
                    let tip = if resolved { t("Writes the file and stages it") } else { t("All conflict markers must be gone first") };
                    if ui.add_enabled(resolved, save).on_hover_text(tip).on_disabled_hover_text(tip).clicked() {
                        actions.push(Action::SaveResolved { path: cv.path.clone(), content: cv.output.clone() });
                    }
                    ui.separator();
                    for (label, ours, theirs) in [(t("All theirs"), false, true), (t("All ours"), true, false)] {
                        if ui.button(label).clicked() {
                            cv.choose_all(Choice { ours, theirs });
                        }
                    }
                    // Last, so that a long path is cut instead of running under the buttons.
                    ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                        ui.label(RichText::new(icons::WARNING).color(theme::c().yellow));
                        let count = RichText::new(tf!("{done}/{total} conflicts chosen", done, total)).color(theme::c().text_dim);
                        ui.label(count);
                        ui.add(egui::Label::new(RichText::new(&cv.path).strong()).truncate());
                    });
                });
            });
        });

    let places = places(&cv.segments, &cv.choices);
    // The result is at the bottom; the conflicts scroll in the space left above it.
    egui::Panel::bottom("conflict_output")
        .resizable(true)
        .default_size(ui.available_height() * 0.45)
        .frame(Frame::NONE.fill(theme::c().panel).inner_margin(Margin::symmetric(10, 6)))
        .show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.label(RichText::new(t("Result")).strong());
                let (text, color) = if resolved { (t("no markers left"), theme::c().green) } else { (t("conflict markers remain"), theme::c().yellow) };
                ui.label(RichText::new(format!("· {text}")).color(color));
                ui.label(RichText::new(format!("· {}", t("you can edit it by hand; changing a choice regenerates the result"))).small().color(theme::c().text_dim));
            });
            Frame::NONE.fill(theme::c().input).corner_radius(4).show(ui, |ui| {
                ScrollArea::vertical().id_salt("conflict_out").auto_shrink(false).show(ui, |ui| result(ui, cv, &places));
            });
        });

    let mut changed = None;
    let area = ScrollArea::vertical().id_salt("conflicts").auto_shrink(false).content_margin(Margin::symmetric(10, 0));
    area.show(ui, |ui| {
        let mut n = 0;
        for seg in &cv.segments {
            let Segment::Conflict(c) = seg else { continue };
            let (choice, place) = (&mut cv.choices[n], &places[n]);
            n += 1;
            ui.add_space(8.0);
            ui.label(RichText::new(tf!("Conflict {n}/{total}", n, total)).color(theme::c().text_dim));
            ui.columns(2, |cols| {
                let ours = side(&mut cols[0], &mut choice.ours, "ours", &c.ours_label, &c.ours, place.ours, theme::c().del_bg);
                let theirs = side(&mut cols[1], &mut choice.theirs, "theirs", &c.theirs_label, &c.theirs, place.theirs, theme::c().add_bg);
                if ours || theirs {
                    changed = Some(n - 1);
                }
            });
        }
    });
    if changed.is_some() {
        cv.regenerate();
        cv.scroll_to = changed;
    }
}

/// The editable result: line numbers, and each conflict's lines in the color of the side they came from.
fn result(ui: &mut egui::Ui, cv: &mut ConflictView, places: &[gc_git::Place]) {
    let gutter = gutter(cv.output.matches('\n').count() + 1);
    // Reserved now so the bands end up behind the text.
    let bands = ui.painter().add(egui::Shape::Noop);
    let edit = TextEdit::multiline(&mut cv.output).code_editor().frame(Frame::NONE.inner_margin(Margin { left: gutter, right: 6, top: 4, bottom: 4 }));
    let out = edit.desired_width(f32::INFINITY).show(ui);
    let tops = line_numbers(ui, &out.galley, out.galley_pos, 0);
    cv.edited |= out.response.changed();
    if cv.edited {
        return;
    }
    let y = |line: usize| tops[line.min(tops.len() - 1)];
    let band = |lines: &std::ops::Range<usize>| Rect::from_x_y_ranges(ui.max_rect().x_range(), y(lines.start)..=y(lines.end));
    let mut shapes = Vec::new();
    for (place, choice) in places.iter().zip(&cv.choices) {
        let first = if choice.ours { theme::c().del_bg } else { theme::c().warning_bg };
        for (lines, color) in place.output.iter().zip([first, theme::c().add_bg]) {
            if !lines.is_empty() {
                shapes.push(egui::Shape::rect_filled(band(lines), 0.0, color));
            }
        }
    }
    ui.painter().set(bands, egui::Shape::Vec(shapes));
    if let Some(place) = cv.scroll_to.take().and_then(|n| places.get(n)) {
        ui.scroll_to_rect(band(&(place.output[0].start..place.output[1].end)), Some(Align::Center));
    }
}

/// Left margin that fits line numbers up to `last`.
fn gutter(last: usize) -> i8 {
    (last.to_string().len().min(9) * 8 + 18) as i8
}

/// Paints line numbers left of the text (none on wrapped rows), the first line being `before + 1`.
/// Returns the top of every line, and the bottom of the last one.
fn line_numbers(ui: &egui::Ui, galley: &Galley, origin: Pos2, before: usize) -> Vec<f32> {
    let clip = ui.clip_rect().y_range();
    let mut tops = Vec::new();
    let mut starts = true;
    for row in &galley.rows {
        let r = row.rect().translate(origin.to_vec2());
        if starts {
            tops.push(r.top());
            if clip.intersects(r.y_range()) {
                let number = (before + tops.len()).to_string();
                ui.painter().text(pos2(origin.x - 10.0, r.center().y), egui::Align2::RIGHT_CENTER, number, egui::FontId::monospace(11.5), theme::c().text_dim);
            }
        }
        starts = row.ends_with_newline;
    }
    tops.push(origin.y + galley.rect.bottom());
    tops
}

/// Checkbox and content of one side; `true` if the checkbox changed.
/// `before`: number of lines before the conflict in this side's file.
fn side(ui: &mut egui::Ui, picked: &mut bool, side: &str, label: &str, text: &str, before: usize, bg: Color32) -> bool {
    // A conflict that was brought back has only the names of the sides as labels.
    let title = if label.is_empty() || label == side { side.to_owned() } else { format!("{side}: {label}") };
    let changed = ui.checkbox(picked, RichText::new(title).strong()).changed();
    let stroke = Stroke::new(1.5, if *picked { theme::c().accent } else { theme::c().border });
    let left = if text.is_empty() { 6 } else { gutter(before + text.lines().count()) };
    Frame::NONE.fill(bg).stroke(stroke).corner_radius(3).inner_margin(Margin { left, right: 6, top: 6, bottom: 6 }).show(ui, |ui| {
        // Read-only text box: selectable like a label, and gives the layout the line numbers need.
        let mut body = if text.is_empty() { t("(empty)") } else { text.strip_suffix('\n').unwrap_or(text) };
        let edit = TextEdit::multiline(&mut body).code_editor().frame(Frame::NONE).text_color(theme::c().text);
        let out = edit.desired_rows(1).desired_width(f32::INFINITY).show(ui);
        if !text.is_empty() {
            line_numbers(ui, &out.galley, out.galley_pos, before);
        }
    });
    ui.add_space(vec2(0.0, 2.0).y);
    changed
}
