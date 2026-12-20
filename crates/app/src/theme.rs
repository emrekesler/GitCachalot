//! Koyu tema, renkler, font ve tarih biçimi.
//!
//! Ölçüler: gövde 14 px, küçük 12 px,
//! commit mesajı 16 px, graph satırı 28 px; Open Sans gömülü (OFL), ikonlar Phosphor.

use std::sync::Arc;

use eframe::egui::{self, Color32, FontData, FontFamily, FontId, TextStyle};
pub use egui_phosphor::regular as icons;

/// Arama kutusuna odaklanma kısayolu, ipucu metinlerinde gösterilir.
pub const FIND_SHORTCUT: &str = if cfg!(target_os = "macos") { "Cmd + Option + F" } else { "Ctrl + Alt + F" };

pub const BG: Color32 = Color32::from_rgb(28, 30, 35);
pub const PANEL: Color32 = Color32::from_rgb(39, 42, 49);
pub const PANEL_HI: Color32 = Color32::from_rgb(51, 54, 63);
pub const TOOLBAR: Color32 = Color32::from_rgb(40, 44, 53);
pub const TOOLBAR_HI: Color32 = Color32::from_rgb(49, 54, 65);
pub const TOOLBAR_HOVER: Color32 = Color32::from_rgb(64, 71, 86);
pub const HEADER: Color32 = Color32::from_rgb(34, 37, 43);
pub const INPUT: Color32 = Color32::from_rgb(29, 31, 37);
pub const BORDER: Color32 = Color32::from_rgb(56, 59, 65); // beyaz %8
pub const ROW_SELECTED: Color32 = Color32::from_rgb(31, 78, 150);
pub const ROW_HOVER: Color32 = Color32::from_rgb(36, 46, 66); // mavi %10
pub const CHECKED_OUT: Color32 = Color32::from_rgb(55, 85, 62); // yeşil %30
pub const TEXT: Color32 = Color32::from_rgb(201, 202, 204); // beyaz %75
pub const TEXT_DIM: Color32 = Color32::from_rgb(160, 162, 166); // beyaz %60
pub const TEXT_DISABLED: Color32 = Color32::from_rgb(120, 122, 127);
pub const ACCENT: Color32 = Color32::from_rgb(77, 136, 255); // blue
pub const GREEN: Color32 = Color32::from_rgb(92, 184, 92);
pub const RED: Color32 = Color32::from_rgb(217, 65, 61);
pub const ORANGE: Color32 = Color32::from_rgb(222, 155, 67);
pub const YELLOW: Color32 = Color32::from_rgb(242, 202, 51);
/// Logodaki dişli çarkın turuncusu (#f15a19).
pub const BRAND: Color32 = Color32::from_rgb(241, 90, 25);
/// Uygulama sürümü: kök Cargo.toml'daki `[workspace.package] version`.
pub const VERSION: &str = concat!("v", env!("CARGO_PKG_VERSION"));
pub const ADD_BG: Color32 = Color32::from_rgb(33, 74, 44);
pub const DEL_BG: Color32 = Color32::from_rgb(92, 34, 38);

/// Lane renkleri; kolon indeksine göre döner (GitKraken'in graph paleti).
const LANES: [Color32; 10] = [
    Color32::from_rgb(0x15, 0xa0, 0xbf),
    Color32::from_rgb(0x06, 0x69, 0xf7),
    Color32::from_rgb(0x8e, 0x00, 0xc2),
    Color32::from_rgb(0xc5, 0x17, 0xb6),
    Color32::from_rgb(0xd9, 0x01, 0x71),
    Color32::from_rgb(0xcd, 0x01, 0x01),
    Color32::from_rgb(0xf2, 0x5d, 0x2e),
    Color32::from_rgb(0xf2, 0xca, 0x33),
    Color32::from_rgb(0x7b, 0xd9, 0x38),
    Color32::from_rgb(0x2e, 0xce, 0x9d),
];

pub fn lane(col: usize) -> Color32 {
    LANES[col % LANES.len()]
}

const SEMIBOLD: &str = "semibold";

/// Kalın yazı (egui'de font ağırlığı yok; ayrı font ailesi).
pub fn semibold(size: f32) -> FontId {
    FontId::new(size, FontFamily::Name(SEMIBOLD.into()))
}

pub fn apply(ctx: &egui::Context) {
    let mut fonts = egui::FontDefinitions::default();
    let regular = Arc::new(FontData::from_static(include_bytes!("../assets/fonts/OpenSans-Regular.ttf")));
    let semi = Arc::new(FontData::from_static(include_bytes!("../assets/fonts/OpenSans-Semibold.ttf")));
    fonts.font_data.insert("open-sans".into(), regular);
    fonts.font_data.insert("open-sans-semibold".into(), semi);
    fonts.families.entry(FontFamily::Proportional).or_default().insert(0, "open-sans".into());
    // Windows'ta Consolas; diğer platformlarda egui'nin gömülü monospace fontu.
    if let Ok(win) = std::env::var("WINDIR")
        && let Ok(bytes) = std::fs::read(format!("{win}/Fonts/consola.ttf"))
    {
        fonts.font_data.insert("consolas".into(), Arc::new(FontData::from_owned(bytes)));
        fonts.families.entry(FontFamily::Monospace).or_default().insert(0, "consolas".into());
    }
    egui_phosphor::add_to_fonts(&mut fonts, egui_phosphor::Variant::Regular);
    // Kalın aile: önce semibold, eksik glifler (ikon, emoji) için normal ailenin yedekleri.
    let mut bold = vec!["open-sans-semibold".to_owned()];
    bold.extend(fonts.families[&FontFamily::Proportional].iter().skip(1).cloned());
    fonts.families.insert(FontFamily::Name(SEMIBOLD.into()), bold);
    ctx.set_fonts(fonts);

    ctx.set_theme(egui::Theme::Dark);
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
        *v = egui::Visuals::dark();
        v.panel_fill = PANEL;
        v.window_fill = PANEL;
        v.extreme_bg_color = INPUT;
        v.faint_bg_color = HEADER;
        v.selection.bg_fill = ROW_SELECTED;
        v.override_text_color = Some(TEXT);
        v.widgets.noninteractive.bg_stroke.color = BORDER;
        v.widgets.inactive.weak_bg_fill = PANEL_HI;
        v.widgets.hovered.weak_bg_fill = Color32::from_rgb(62, 66, 77);
        // egui hover/basılıyken düğmeyi 1 px büyütür; sabit yerleştirilen düğmeler zıplıyordu.
        v.widgets.hovered.expansion = 0.0;
        v.widgets.active.expansion = 0.0;
        v.widgets.open.expansion = 0.0;
    });
}

/// `17.12.2026 @ 14:55` — bu makinenin yerel saatiyle (yaz saati dahil).
/// Commit'in kendi offset'i kullanılmaz: GitHub'ın merge commit'leri +0000
/// ile yazıldığı için aksi halde saatler kayık görünür.
pub fn fmt_time(secs: i64) -> String {
    use chrono::{Local, Offset, TimeZone};
    let offset_min = Local
        .timestamp_opt(secs, 0)
        .single()
        .map_or(0, |d| d.offset().fix().local_minus_utc() / 60);
    fmt_at(secs, offset_min)
}

/// `fmt_time`'ın saf hali: verilen offset'le (dakika) biçimlendirir.
fn fmt_at(secs: i64, offset_min: i32) -> String {
    let t = secs + offset_min as i64 * 60;
    let (days, rem) = (t.div_euclid(86_400), t.rem_euclid(86_400));
    // Howard Hinnant'ın civil_from_days algoritması.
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
    use super::fmt_at;

    #[test]
    fn formats_dates_with_offset() {
        assert_eq!(fmt_at(0, 0), "01.01.1970 @ 00:00");
        assert_eq!(fmt_at(1_797_552_000, 0), "18.12.2026 @ 00:00");
        assert_eq!(fmt_at(1_797_552_000, 180), "18.12.2026 @ 03:00");
        assert_eq!(fmt_at(1_797_552_000, -60), "17.12.2026 @ 23:00");
    }
}
