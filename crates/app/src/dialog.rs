//! Common skeleton of the dialogs (GitKraken style): title with an icon and a dim description; right-aligned buttons
//! at the bottom, the main action highlighted and rightmost, Cancel to its left.

use eframe::egui::{self, vec2, Align, Layout, RichText};

use crate::i18n::t;
use crate::tf;
use crate::theme;

#[derive(Clone, Copy, PartialEq)]
pub enum Kind {
    /// Blue; Enter also picks it.
    Primary,
    /// Red; an action that may lose something, not picked by Enter.
    Danger,
    /// Another way to go on, next to the main one; not picked with Enter.
    Plain,
}

pub enum Foot {
    None,
    Cancel,
    /// Position in `buttons`.
    Pick(usize),
}

pub fn head(ui: &mut egui::Ui, icon: &str, title: &str, sub: Option<&str>) {
    ui.horizontal(|ui| {
        ui.label(RichText::new(icon).size(22.0).color(theme::c().accent));
        ui.add_space(2.0);
        // A long branch name wraps; in a horizontal layout it would widen the window by default.
        ui.add(egui::Label::new(RichText::new(title).font(theme::semibold(18.0)).color(theme::c().text_strong)).wrap());
    });
    if let Some(sub) = sub {
        ui.label(RichText::new(sub).color(theme::c().text_dim));
    }
    ui.add_space(10.0);
}

/// Warning line (e.g. commits that will be lost).
pub fn warning(ui: &mut egui::Ui, text: &str) {
    ui.label(RichText::new(format!("{}  {text}", theme::icons::WARNING)).color(theme::c().yellow));
}

/// A warning about some files, with the first few named.
pub fn files(ui: &mut egui::Ui, text: &str, paths: &[&str]) {
    const NAMED: usize = 5;
    ui.add_space(8.0);
    warning(ui, text);
    for path in paths.iter().take(NAMED) {
        ui.add(egui::Label::new(RichText::new(*path).color(theme::c().text)).truncate());
    }
    if paths.len() > NAMED {
        ui.label(RichText::new(tf!("and {n} more", n = paths.len() - NAMED)).color(theme::c().text_dim));
    }
}

/// The bottom of a dialog that only informs: one button to close it. Returns whether it was clicked.
pub fn close(ui: &mut egui::Ui) -> bool {
    ui.add_space(14.0);
    let row = |ui: &mut egui::Ui| ui.add(egui::Button::new(t("Close")).min_size(vec2(88.0, 30.0)).corner_radius(4)).clicked();
    ui.allocate_ui_with_layout(vec2(ui.available_width(), 30.0), Layout::right_to_left(Align::Center), row).inner
}

/// `buttons` go from left to right (main action last). `enter`: in single-line forms Enter picks the first enabled
/// main action.
pub fn foot(ui: &mut egui::Ui, buttons: &[(&str, Kind, bool)], enter: bool) -> Foot {
    ui.add_space(14.0);
    let mut out = Foot::None;
    // Fixed height: `with_layout` takes all the remaining height, so the window wouldn't shrink when its content gets
    // shorter.
    ui.allocate_ui_with_layout(vec2(ui.available_width(), 30.0), Layout::right_to_left(Align::Center), |ui| {
        for (i, &(label, kind, enabled)) in buttons.iter().enumerate().rev() {
            let (fill, text) = match kind {
                Kind::Primary => (theme::c().accent, theme::lane_ink(theme::c().accent)),
                Kind::Danger => (theme::c().red, theme::lane_ink(theme::c().red)),
                Kind::Plain => (ui.visuals().widgets.inactive.weak_bg_fill, theme::c().text),
            };
            let button = egui::Button::new(RichText::new(label).color(text)).fill(fill).min_size(vec2(88.0, 30.0)).corner_radius(4);
            if ui.add_enabled(enabled, button).clicked() {
                out = Foot::Pick(i);
            }
        }
        if ui.add(egui::Button::new(t("Cancel")).min_size(vec2(80.0, 30.0)).corner_radius(4)).clicked() {
            out = Foot::Cancel;
        }
    });
    if enter
        && matches!(out, Foot::None)
        && ui.input(|i| i.key_pressed(egui::Key::Enter))
        && let Some(i) = buttons.iter().position(|&(_, k, e)| e && k == Kind::Primary)
    {
        out = Foot::Pick(i);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The button row doesn't take up the remaining height; otherwise the window would stay as tall as it was before.
    #[test]
    fn foot_keeps_its_own_height() {
        let mut height = 0.0;
        egui::Context::default()
            .run_ui(egui::RawInput::default(), |ui| {
                height = ui.scope(|ui| foot(ui, &[("OK", Kind::Primary, true)], false)).response.rect.height();
            })
            .drop_without_applying_deltas();
        assert!((44.0..80.0).contains(&height), "{height}");
    }
}
