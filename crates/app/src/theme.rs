//! Themes (the built-in ones and the user's files), fonts and date format.
//!
//! Sizes: body 14 px, small 12 px, commit message 16 px, graph row 28 px; Open Sans is embedded (OFL), icons are
//! Phosphor.

use std::path::PathBuf;
use std::sync::{Arc, RwLock};

use eframe::egui::{self, Color32, FontData, FontFamily, FontId, TextStyle};
pub use egui_phosphor::regular as icons;

/// Shortcut that focuses the search box, shown in the hint texts.
pub const FIND_SHORTCUT: &str = if cfg!(target_os = "macos") { "Cmd + Option + F" } else { "Ctrl + Alt + F" };

/// The orange of the gear in the logo (#f15a19); independent of the theme.
pub const BRAND: Color32 = Color32::from_rgb(241, 90, 25);
/// Application version: `[workspace.package] version` in the root Cargo.toml.
pub const VERSION: &str = concat!("v", env!("CARGO_PKG_VERSION"));

const fn rgb(hex: u32) -> Color32 {
    Color32::from_rgb((hex >> 16) as u8, (hex >> 8) as u8, hex as u8)
}

/// All colors of a theme. The field names are the same as the `[colors]` keys in a theme file.
macro_rules! palette {
    ($($field:ident),* $(,)?) => {
        #[derive(Clone, Copy, Debug, PartialEq)]
        pub struct Palette {
            /// Whether to start from egui's dark or light look, and the syntax theme of diffs.
            pub dark: bool,
            $(pub $field: Color32,)*
            /// Graph lane colors; they repeat by column index.
            pub lanes: [Color32; 10],
        }

        impl Palette {
            /// Writes the `[colors]` table of a theme file over this palette.
            fn overlay(&mut self, colors: &toml::Table) -> Result<(), String> {
                for (key, value) in colors {
                    match key.as_str() {
                        $(stringify!($field) => self.$field = color(key, value)?,)*
                        "lanes" => {
                            let list = value.as_array().filter(|l| !l.is_empty()).ok_or("lanes: expected a list of colors")?;
                            // If fewer are given, the list repeats from the start.
                            for (i, slot) in self.lanes.iter_mut().enumerate() {
                                *slot = color(key, &list[i % list.len()])?;
                            }
                        }
                        _ => return Err(format!("unknown color: {key}")),
                    }
                }
                Ok(())
            }
        }
    };
}

palette! {
    bg, panel, panel_hi, toolbar, toolbar_hi, toolbar_hover, header, input, border,
    row_selected, row_hover, checked_out, warning_bg,
    text, text_dim, text_disabled, text_strong, selected_text,
    accent, green, red, orange, yellow, add_bg, del_bg,
    incoming, outgoing,
}

pub const DARK: Palette = Palette {
    dark: true,
    bg: rgb(0x1c1e23),
    panel: rgb(0x272a31),
    panel_hi: rgb(0x33363f),
    toolbar: rgb(0x282c35),
    toolbar_hi: rgb(0x313641),
    toolbar_hover: rgb(0x404756),
    header: rgb(0x22252b),
    input: rgb(0x1d1f25),
    border: rgb(0x383b41),
    row_selected: rgb(0x1f4e96),
    row_hover: rgb(0x242e42),
    checked_out: rgb(0x37553e),
    warning_bg: rgb(0x5c4814),
    text: rgb(0xc9cacc),
    text_dim: rgb(0xa0a2a6),
    text_disabled: rgb(0x787a7f),
    text_strong: rgb(0xffffff),
    selected_text: rgb(0xffffff),
    accent: rgb(0x4d88ff),
    green: rgb(0x5cb85c),
    red: rgb(0xd9413d),
    orange: rgb(0xde9b43),
    yellow: rgb(0xf2ca33),
    add_bg: rgb(0x214a2c),
    del_bg: rgb(0x5c2226),
    incoming: rgb(0xde9b43),
    outgoing: rgb(0x5cb85c),
    lanes: [
        rgb(0x19d9ff), rgb(0x529aff), rgb(0xc67aff), rgb(0xf565ff), rgb(0xff5ca6),
        rgb(0xff625f), rgb(0xff993d), rgb(0xffdf36), rgb(0xa3e63a), rgb(0x20e6a2),
    ],
};

pub const LIGHT: Palette = Palette {
    dark: false,
    bg: rgb(0xf6f7f9),
    panel: rgb(0xffffff),
    panel_hi: rgb(0xeceef2),
    toolbar: rgb(0xe6e9ee),
    toolbar_hi: rgb(0xf2f4f7),
    toolbar_hover: rgb(0xdde1e8),
    header: rgb(0xf0f2f5),
    input: rgb(0xffffff),
    border: rgb(0xd6dae0),
    row_selected: rgb(0xcfe0fb),
    row_hover: rgb(0xedf2fa),
    checked_out: rgb(0xd4edda),
    warning_bg: rgb(0xfff3cd),
    text: rgb(0x24292f),
    text_dim: rgb(0x5f6873),
    text_disabled: rgb(0x9aa1ab),
    text_strong: rgb(0x0f1216),
    selected_text: rgb(0x0f1216),
    accent: rgb(0x0969da),
    green: rgb(0x1a7f37),
    red: rgb(0xcf222e),
    orange: rgb(0xbc6a0a),
    yellow: rgb(0x9a6700),
    add_bg: rgb(0xdafbe1),
    del_bg: rgb(0xffebe9),
    incoming: rgb(0xbc6a0a),
    outgoing: rgb(0x1a7f37),
    lanes: [
        rgb(0x0e8fa8), rgb(0x0661e0), rgb(0x7a00b0), rgb(0xb0149f), rgb(0xc2005f),
        rgb(0xb80000), rgb(0xd9481a), rgb(0xb8920a), rgb(0x4f9e1f), rgb(0x169b74),
    ],
};

pub const STUDIO_LIGHT: Palette = Palette {
    bg: rgb(0xffffff), panel: rgb(0xf3f5f9), panel_hi: rgb(0xe7ecf5),
    toolbar: rgb(0xf5f6fa), toolbar_hi: rgb(0xfafbfd), toolbar_hover: rgb(0xeaeef5),
    header: rgb(0xf7f9fc), input: rgb(0xffffff), border: rgb(0xdce2ed),
    row_selected: rgb(0xe1e9ff), row_hover: rgb(0xf0f4fc), checked_out: rgb(0xe1e9ff),
    text: rgb(0x172340), text_dim: rgb(0x586986), text_disabled: rgb(0x818ba2),
    text_strong: rgb(0x111c34), selected_text: rgb(0x142854), accent: rgb(0x3558b3),
    green: rgb(0x167654), red: rgb(0xb44846), add_bg: rgb(0xe4f4ec), del_bg: rgb(0xfbeaea),
    lanes: [
        rgb(0x426ace), rgb(0x087b6c), rgb(0x8551b5), rgb(0x995913), rgb(0xa13861),
        rgb(0x36719c), rgb(0xb74934), rgb(0x527b26), rgb(0x6d57a5), rgb(0x21778a),
    ],
    ..LIGHT
};

pub const STUDIO_DARK: Palette = Palette {
    bg: rgb(0x202022), panel: rgb(0x252527), panel_hi: rgb(0x333336),
    toolbar: rgb(0x212123), toolbar_hi: rgb(0x1b1b1d), toolbar_hover: rgb(0x313135),
    header: rgb(0x1b1b1d), input: rgb(0x1b1b1d), border: rgb(0x3d3d40),
    row_selected: rgb(0x383843), row_hover: rgb(0x2b2b30), checked_out: rgb(0x383843),
    text: rgb(0xeeedeb), text_dim: rgb(0xb7b6bb), text_disabled: rgb(0x858489),
    accent: rgb(0xb7bcff), green: rgb(0x78c99e), red: rgb(0xf9a69b),
    add_bg: rgb(0x253a31), del_bg: rgb(0x432c2e),
    lanes: [
        rgb(0x419fff), rgb(0x20e6a2), rgb(0xc778ff), rgb(0xffad24), rgb(0xff5ca6),
        rgb(0x24dcff), rgb(0xff7045), rgb(0xa3e63a), rgb(0xf565ff), rgb(0xffdf36),
    ],
    ..DARK
};

/// The website's colors; the values are the same as `sea-dark` in `site/main.css`.
pub const NIGHT_SEA: Palette = Palette {
    bg: rgb(0x080f19), panel: rgb(0x101b27), panel_hi: rgb(0x1b2a39),
    toolbar: rgb(0x0c1622), toolbar_hi: rgb(0x101b27), toolbar_hover: rgb(0x223041),
    header: rgb(0x060c15), input: rgb(0x0a131e), border: rgb(0x263a4a),
    row_selected: rgb(0x123737), row_hover: rgb(0x14212e), checked_out: rgb(0x123737), warning_bg: rgb(0x4a3417),
    text: rgb(0xdce7f0), text_dim: rgb(0xa2b3c4), text_disabled: rgb(0x6f8294),
    text_strong: rgb(0xf2f7fb), selected_text: rgb(0xe9fffa), accent: rgb(0x45e1c8),
    green: rgb(0x6fdc9f), red: rgb(0xff9d92), orange: rgb(0xff9659), yellow: rgb(0xffd166),
    add_bg: rgb(0x0f3a33), del_bg: rgb(0x43242a), incoming: rgb(0xff9659), outgoing: rgb(0x6fdc9f),
    lanes: [
        rgb(0x45e1c8), rgb(0x69b7ff), rgb(0xb79bff), rgb(0xff9659), rgb(0xff7fa8),
        rgb(0x4fc3e8), rgb(0xffb86b), rgb(0x9fe06a), rgb(0xe08bff), rgb(0xffd166),
    ],
    ..DARK
};

fn color(key: &str, value: &toml::Value) -> Result<Color32, String> {
    let s = value.as_str().ok_or_else(|| format!("{key}: expected a \"#rrggbb\" string"))?;
    let hex = s.strip_prefix('#').filter(|h| h.len() == 6).and_then(|h| u32::from_str_radix(h, 16).ok());
    hex.map(rgb).ok_or_else(|| format!("{key}: \"{s}\" is not a #rrggbb color"))
}

// Built-in themes share their constant palettes. Custom palettes loaded from a file stay valid for the life of the
// process.
static CURRENT: RwLock<&'static Palette> = RwLock::new(&STUDIO_LIGHT);

/// Back to the default, for tests.
#[cfg(test)]
pub fn reset() {
    *CURRENT.write().unwrap_or_else(|e| e.into_inner()) = &STUDIO_LIGHT;
}

/// Colors of the active theme.
pub fn c() -> &'static Palette {
    *CURRENT.read().unwrap_or_else(|e| e.into_inner())
}

pub fn lane(col: usize) -> Color32 {
    c().lanes[col % 10]
}

/// Use dark text on bright backgrounds. Takes custom theme colors into account too.
pub fn lane_ink(color: Color32) -> Color32 {
    if !c().dark { return Color32::WHITE; }
    let luma = u32::from(color.r()) * 299 + u32::from(color.g()) * 587 + u32::from(color.b()) * 114;
    if luma >= 135_000 { Color32::from_rgb(14, 18, 27) } else { Color32::WHITE }
}

/// The built-in themes; the name is stored in the config.
pub const BUILT_IN: [(&str, &Palette); 5] = [
    ("Studio Light", &STUDIO_LIGHT), ("Studio Dark", &STUDIO_DARK), ("Night Sea", &NIGHT_SEA),
    ("Dark", &DARK), ("Light", &LIGHT),
];

/// Folder of the user's themes: `<config>/GitCachalot/themes`, one `.toml` per theme.
pub fn themes_dir() -> Option<PathBuf> {
    Some(crate::system::config_dir()?.join("GitCachalot").join("themes"))
}

/// Names of the themes to choose from: the built-in ones and the files in the folder (without the extension).
pub fn names() -> Vec<String> {
    let mut out: Vec<String> = BUILT_IN.iter().map(|(n, _)| (*n).to_owned()).collect();
    let mut files: Vec<String> = themes_dir()
        .and_then(|d| std::fs::read_dir(d).ok())
        .into_iter()
        .flatten()
        .filter_map(|e| {
            let p = e.ok()?.path();
            if p.extension()? != "toml" {
                return None;
            }
            Some(p.file_stem()?.to_string_lossy().into_owned())
        })
        .filter(|n| !out.contains(n))
        .collect();
    files.sort();
    out.extend(files);
    out
}

/// Loads a theme by name: directly if it is built in, otherwise `<name>.toml` in the folder.
pub fn load(name: &str) -> Result<Palette, String> {
    if let Some((_, p)) = BUILT_IN.iter().find(|(n, _)| *n == name) {
        return Ok(**p);
    }
    let path = themes_dir().ok_or("config folder not found")?.join(format!("{name}.toml"));
    let text = std::fs::read_to_string(&path).map_err(|e| format!("{}: {e}", path.display()))?;
    parse(&text)
}

/// Theme file: `base = "dark" | "light"` (dark by default) and `[colors]` with only the colors that change.
fn parse(text: &str) -> Result<Palette, String> {
    let table: toml::Table = text.parse().map_err(|e: toml::de::Error| e.message().to_owned())?;
    let mut p = match table.get("base").map(|b| b.as_str()) {
        None | Some(Some("dark")) => DARK,
        Some(Some("light")) => LIGHT,
        _ => return Err("base: expected \"dark\" or \"light\"".into()),
    };
    if let Some(colors) = table.get("colors") {
        p.overlay(colors.as_table().ok_or("colors: expected a table")?)?;
    }
    Ok(p)
}

/// Activates the theme and sets up egui's look to match.
pub fn set(ctx: &egui::Context, palette: Palette) {
    let active = BUILT_IN.into_iter().find_map(|(_, p)| (*p == palette).then_some(p))
        .unwrap_or_else(|| Box::leak(Box::new(palette)));
    *CURRENT.write().unwrap_or_else(|e| e.into_inner()) = active;
    style(ctx);
}

const SEMIBOLD: &str = "semibold";

/// Bold text (egui has no font weights; this is a separate font family).
pub fn semibold(size: f32) -> FontId {
    FontId::new(size, FontFamily::Name(SEMIBOLD.into()))
}

pub const COPY_WIDTH: f32 = 110.0;

pub fn copy_button(ui: &mut egui::Ui, text: &str, tooltip: &str) {
    use crate::i18n::t;

    let id = ui.next_auto_id().with(("copied", text));
    let now = ui.input(|i| i.time);
    let copied = ui.data(|d| d.get_temp::<f64>(id)).is_some_and(|until| now < until);
    let p = c();
    let (icon, label, color) = if copied {
        (icons::CHECK, t("Copied"), p.green)
    } else {
        (icons::COPY, t("Copy"), p.accent)
    };
    let button = egui::Button::new(egui::RichText::new(format!("{icon}  {label}")).font(semibold(13.0)).color(color))
        .min_size(egui::vec2(COPY_WIDTH, 28.0))
        .corner_radius(6)
        .stroke(egui::Stroke::new(1.0, color.gamma_multiply(0.65)));
    ui.scope(|ui| {
        ui.spacing_mut().button_padding = egui::vec2(7.0, 4.0);
        ui.visuals_mut().widgets.inactive.weak_bg_fill = p.bg;
        ui.visuals_mut().widgets.hovered.weak_bg_fill = p.row_selected;
        let response = ui.add(button).on_hover_text(tooltip).on_hover_cursor(egui::CursorIcon::PointingHand);
        if response.clicked() {
            ui.ctx().copy_text(text.to_owned());
            ui.data_mut(|d| d.insert_temp(id, now + 1.5));
            ui.ctx().request_repaint();
            ui.ctx().request_repaint_after(std::time::Duration::from_millis(1500));
        }
    });
}

pub fn apply(ctx: &egui::Context) {
    let mut fonts = egui::FontDefinitions::default();
    let regular = Arc::new(FontData::from_static(include_bytes!("../assets/fonts/OpenSans-Regular.ttf")));
    let semi = Arc::new(FontData::from_static(include_bytes!("../assets/fonts/OpenSans-Semibold.ttf")));
    fonts.font_data.insert("open-sans".into(), regular);
    fonts.font_data.insert("open-sans-semibold".into(), semi);
    fonts.families.entry(FontFamily::Proportional).or_default().insert(0, "open-sans".into());
    // Consolas on Windows; egui's embedded monospace font on other platforms.
    if let Ok(win) = std::env::var("WINDIR")
        && let Ok(bytes) = std::fs::read(format!("{win}/Fonts/consola.ttf"))
    {
        fonts.font_data.insert("consolas".into(), Arc::new(FontData::from_owned(bytes)));
        fonts.families.entry(FontFamily::Monospace).or_default().insert(0, "consolas".into());
    }
    egui_phosphor::add_to_fonts(&mut fonts, egui_phosphor::Variant::Regular);
    // Bold family: semibold first, then the regular family's fallbacks for missing glyphs (icons, emoji).
    let mut bold = vec!["open-sans-semibold".to_owned()];
    bold.extend(fonts.families[&FontFamily::Proportional].iter().skip(1).cloned());
    fonts.families.insert(FontFamily::Name(SEMIBOLD.into()), bold);
    ctx.set_fonts(fonts);
    style(ctx);
}

/// Writes the colors and sizes of the active theme into egui's style.
fn style(ctx: &egui::Context) {
    let p = c();
    ctx.set_theme(if p.dark { egui::Theme::Dark } else { egui::Theme::Light });
    ctx.all_styles_mut(|s| {
        s.text_styles = [
            (TextStyle::Heading, FontId::proportional(18.0)),
            (TextStyle::Body, FontId::proportional(14.0)),
            (TextStyle::Button, FontId::proportional(14.0)),
            (TextStyle::Small, FontId::proportional(12.0)),
            (TextStyle::Monospace, FontId::monospace(13.0)),
        ]
        .into();
        s.spacing.item_spacing = egui::vec2(6.0, 4.0);
        s.spacing.button_padding = egui::vec2(8.0, 4.0);
        s.spacing.interact_size.y = 24.0;
        let v = &mut s.visuals;
        *v = if p.dark { egui::Visuals::dark() } else { egui::Visuals::light() };
        v.panel_fill = p.panel;
        v.window_fill = p.panel;
        v.extreme_bg_color = p.input;
        v.faint_bg_color = p.header;
        v.selection.bg_fill = p.row_selected;
        v.selection.stroke.color = p.selected_text;
        v.override_text_color = Some(p.text);
        v.widgets.noninteractive.bg_stroke.color = p.border;
        v.widgets.inactive.weak_bg_fill = p.panel_hi;
        // The box of an empty checkbox or radio button; egui's gray hardly shows on the light panels.
        v.widgets.inactive.bg_fill = p.border.blend(p.text_disabled.gamma_multiply(0.35));
        v.widgets.hovered.weak_bg_fill = p.toolbar_hover;
        // A button with its own outline is laid out as if it had the one from here. egui's only appears on hover, so
        // such buttons became narrower and moved their neighbors.
        v.widgets.inactive.bg_stroke = egui::Stroke::new(1.0, Color32::TRANSPARENT);
        // egui makes a button 1 px larger while hovered/pressed; buttons at fixed positions jumped.
        v.widgets.hovered.expansion = 0.0;
        v.widgets.active.expansion = 0.0;
        v.widgets.open.expansion = 0.0;
    });
}

/// `17.12.2026 @ 14:55` — in this computer's local time (including daylight saving).
/// The commit's own offset isn't used: GitHub writes merge commits with +0000, so their times would look shifted.
pub fn fmt_time(secs: i64) -> String {
    use chrono::{Local, Offset, TimeZone};
    let offset_min = Local
        .timestamp_opt(secs, 0)
        .single()
        .map_or(0, |d| d.offset().fix().local_minus_utc() / 60);
    fmt_at(secs, offset_min)
}

/// Pure version of `fmt_time`: formats with the given offset (minutes).
fn fmt_at(secs: i64, offset_min: i32) -> String {
    let t = secs + offset_min as i64 * 60;
    let (days, rem) = (t.div_euclid(86_400), t.rem_euclid(86_400));
    // Howard Hinnant's civil_from_days algorithm.
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + i64::from(m <= 2);
    format!("{d:02}.{m:02}.{y} @ {:02}:{:02}", rem / 3600, rem % 3600 / 60)
}

#[cfg(test)]
mod tests {
    use super::{fmt_at, parse, rgb, DARK, LIGHT};

    #[test]
    fn theme_file_overrides_base_colors() {
        let p = parse("base = \"light\"\n[colors]\nincoming = \"#112233\"\noutgoing = \"#AABBCC\"\nlanes = [\"#010203\", \"#040506\"]").unwrap();
        assert_eq!((p.incoming, p.outgoing), (rgb(0x112233), rgb(0xaabbcc)));
        assert_eq!((p.lanes[0], p.lanes[1], p.lanes[2]), (rgb(0x010203), rgb(0x040506), rgb(0x010203)));
        assert_eq!((p.text, p.dark), (LIGHT.text, false));
        assert_eq!(parse("").unwrap(), DARK);
        assert!(parse("[colors]\ntext = \"red\"").is_err());
        assert!(parse("[colors]\ntxet = \"#000000\"").is_err());
        assert!(parse("base = \"blue\"").is_err());
    }

    #[test]
    fn formats_dates_with_offset() {
        assert_eq!(fmt_at(0, 0), "01.01.1970 @ 00:00");
        assert_eq!(fmt_at(1_797_552_000, 0), "18.12.2026 @ 00:00");
        assert_eq!(fmt_at(1_797_552_000, 180), "18.12.2026 @ 03:00");
        assert_eq!(fmt_at(1_797_552_000, -60), "17.12.2026 @ 23:00");
    }
}
