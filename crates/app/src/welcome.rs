//! What the app shows on its very first start: a choice of language and theme.

use eframe::egui::{self, vec2, Frame, Key, RichText};

use crate::i18n::{self, t, Lang};
use crate::profile::Config;
use crate::settings::{heading, option, theme_preview};
use crate::theme;

const WIDTH: f32 = 760.0;
/// The theme a new installation starts with. `None` in the settings of earlier versions still means Studio Light.
const THEME: &str = "Studio Dark";

/// A new installation starts in English with a dark theme.
pub fn defaults(config: &mut Config) {
    (config.language, config.theme) = (Some(Lang::En), Some(THEME.into()));
}

/// Applies each choice at once. Returns true when the user is done.
pub fn show(ui: &mut egui::Ui, config: &mut Config) -> bool {
    let mut done = ui.input(|i| i.key_pressed(Key::Enter)) && ui.memory(|m| m.focused().is_none());
    egui::CentralPanel::default().frame(Frame::NONE.fill(theme::c().bg)).show(ui, |ui| {
        let full = ui.available_rect_before_wrap();
        let mut bounds = full.shrink2(vec2(((full.width() - WIDTH) * 0.5).max(26.0), 20.0));
        bounds.min.y += ((full.height() - 560.0) * 0.4).max(0.0);
        ui.scope_builder(egui::UiBuilder::new().max_rect(bounds), |ui| {
            let c = theme::c();
            ui.vertical_centered(|ui| {
                ui.add(egui::Image::new(egui::include_image!("../../../logo/Logo.svg")).fit_to_exact_size(vec2(84.0, 84.0)));
                ui.add_space(8.0);
                ui.label(RichText::new(t("Welcome to GitCachalot")).font(theme::semibold(28.0)).color(c.text_strong));
                ui.label(RichText::new(t("Choose a language and a theme. You can change both later in the settings.")).color(c.text_dim));
            });
            ui.add_space(26.0);
            heading(ui, t("Language"));
            ui.horizontal(|ui| {
                let width = share(ui, Lang::ALL.len());
                for lang in Lang::ALL {
                    let chosen = config.language == Some(lang);
                    let text = RichText::new(lang.name()).font(theme::semibold(14.0)).color(if chosen { c.selected_text } else { c.text });
                    let button = egui::Button::selectable(chosen, text)
                        .fill(if chosen { c.row_selected } else { c.panel })
                        .stroke(egui::Stroke::new(if chosen { 1.6 } else { 1.0 }, if chosen { c.accent } else { c.border }))
                        .corner_radius(8);
                    if ui.add_sized([width, 42.0], button).clicked() {
                        choose(config, lang);
                    }
                }
            });
            ui.add_space(18.0);
            heading(ui, t("Theme"));
            ui.horizontal(|ui| {
                let width = share(ui, theme::BUILT_IN.len());
                for (name, palette) in theme::BUILT_IN {
                    if option(ui, width, t(name), config.theme.as_deref() == Some(name), |p, r| theme_preview(p, r, palette)) {
                        theme::set(ui.ctx(), *palette);
                        config.theme = Some(name.to_owned());
                    }
                }
            });
            ui.add_space(28.0);
            ui.vertical_centered(|ui| {
                let text = RichText::new(t("Get started")).font(theme::semibold(15.0)).color(theme::lane_ink(c.accent));
                done |= ui.add(egui::Button::new(text).fill(c.accent).corner_radius(7).min_size(vec2(180.0, 40.0))).clicked();
            });
        });
    });
    done
}

/// The width of each of `n` choices in a row.
fn share(ui: &egui::Ui, n: usize) -> f32 {
    (ui.available_width() - (n - 1) as f32 * ui.spacing().item_spacing.x) / n as f32
}

/// The first profiles are named in the language, too.
fn choose(config: &mut Config, lang: Lang) {
    config.language = Some(lang);
    i18n::set(lang);
    for (new, p) in Config::default().profiles.into_iter().zip(&mut config.profiles) {
        p.name = new.name;
    }
}
