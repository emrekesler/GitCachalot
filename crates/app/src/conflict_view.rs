//! Çakışma çözüm ekranı: her çakışma için ours / theirs yan yana, seçime göre üretilen ve elle
//! düzenlenebilen "Sonuç". Kaydedince dosya yazılır ve stage'lenir (çözüldü sayılır).

use eframe::egui::{self, vec2, Align, Color32, Frame, Layout, Margin, RichText, ScrollArea, Stroke, TextEdit};
use gc_git::{has_markers, parse_conflicts, resolve, Choice, Segment};

use crate::app::Action;
use crate::i18n::t;
use crate::tf;
use crate::theme::{self, icons};

pub struct ConflictView {
    pub path: String,
    segments: Vec<Segment>,
    choices: Vec<Choice>,
    output: String,
}

impl ConflictView {
    pub fn new(path: String, content: &str) -> Self {
        let segments = parse_conflicts(content);
        let n = segments.iter().filter(|s| matches!(s, Segment::Conflict(_))).count();
        let choices = vec![Choice::default(); n];
        let output = resolve(&segments, &choices);
        Self { path, segments, choices, output }
    }

    fn regenerate(&mut self) {
        self.output = resolve(&self.segments, &self.choices);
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
                ui.label(RichText::new(icons::WARNING).color(theme::c().yellow));
                ui.label(RichText::new(&cv.path).strong());
                ui.label(RichText::new(format!("  {}", tf!("{done}/{total} conflicts chosen", done, total))).color(theme::c().text_dim));
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if ui.button(icons::X).on_hover_text(t("Close")).clicked() {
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
                            cv.choices.iter_mut().for_each(|c| *c = Choice { ours, theirs });
                            cv.regenerate();
                        }
                    }
                });
            });
        });

    // Sonuç altta; çakışmalar üstte kalan alanda kayar.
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
            ScrollArea::both().id_salt("conflict_out").auto_shrink(false).show(ui, |ui| {
                ui.add(TextEdit::multiline(&mut cv.output).code_editor().desired_width(f32::INFINITY));
            });
        });

    let mut changed = false;
    ScrollArea::vertical().id_salt("conflicts").auto_shrink(false).show(ui, |ui| {
        let mut n = 0;
        for seg in &cv.segments {
            let Segment::Conflict(c) = seg else { continue };
            let choice = &mut cv.choices[n];
            n += 1;
            ui.add_space(8.0);
            ui.label(RichText::new(tf!("Conflict {n}/{total}", n, total)).color(theme::c().text_dim));
            ui.columns(2, |cols| {
                changed |= side(&mut cols[0], &mut choice.ours, "ours", &c.ours_label, &c.ours, theme::c().del_bg);
                changed |= side(&mut cols[1], &mut choice.theirs, "theirs", &c.theirs_label, &c.theirs, theme::c().add_bg);
            });
        }
    });
    if changed {
        cv.regenerate();
    }
}

/// Bir tarafın onay kutusu ve içeriği; kutu değiştiyse `true`.
fn side(ui: &mut egui::Ui, picked: &mut bool, side: &str, label: &str, text: &str, bg: Color32) -> bool {
    let title = if label.is_empty() { side.to_owned() } else { format!("{side}: {label}") };
    let changed = ui.checkbox(picked, RichText::new(title).strong()).changed();
    let stroke = Stroke::new(1.5, if *picked { theme::c().accent } else { theme::c().border });
    Frame::NONE.fill(bg).stroke(stroke).corner_radius(3).inner_margin(Margin::same(6)).show(ui, |ui| {
        ui.set_width(ui.available_width());
        let body = if text.is_empty() { t("(empty)") } else { text.trim_end_matches(['\n', '\r']) };
        ui.add(egui::Label::new(RichText::new(body).monospace().color(theme::c().text)).wrap());
    });
    ui.add_space(vec2(0.0, 2.0).y);
    changed
}
