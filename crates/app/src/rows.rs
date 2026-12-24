//! Sol panel ve dosya ağacında ortak kullanılan, GitKraken tarzı tam genişlik satır.

use eframe::egui::{self, pos2, vec2, Align2, Color32, FontId, Rect, Response, Sense};

use crate::theme::{self, icons};

pub struct Row<'a> {
    pub depth: usize,
    /// Klasörse açık/kapalı durumu.
    pub caret: Option<bool>,
    pub icon: &'a str,
    pub icon_color: Color32,
    pub text: &'a str,
    pub text_color: Color32,
    pub bg: Option<Color32>,
    /// Satırın en solunda yeşil onay kutusu (checkout edilmiş branch).
    pub checked: bool,
    /// Sağa yaslı küçük etiketler (sayılar, ↑↓).
    pub right: Vec<(String, Color32)>,
    /// Metnin hemen ardından gelen küçük etiketler (kapalı klasördeki değişiklik sayıları).
    pub after: Vec<(String, Color32)>,
    pub height: f32,
    pub size: f32,
    /// Sürüklenebilir satırlar (branch) için `click_and_drag`.
    pub sense: Sense,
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
            height: size + 10.0,
            size,
            sense: Sense::click(),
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
        // Ok sütunu her satırda ayrılır: ok'suz satırın ikonu, aynı derinlikteki klasörün ikonuyla ve
        // bir üstteki başlığın ikonuyla hizalanır (GitKraken gibi). Onay kutusu en soldaki boşluğa düşer.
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
        let mut right_x = rect.right() - 8.0;
        for (text, color) in self.right.iter().rev() {
            let r = p.text(pos2(right_x, y), Align2::RIGHT_CENTER, text, FontId::proportional(self.size - 1.0), *color);
            right_x = r.left() - 6.0;
        }
        let clip = p.with_clip_rect(Rect::from_x_y_ranges(x..=right_x, rect.y_range()));
        let mut after_x = clip.text(pos2(x, y), Align2::LEFT_CENTER, self.text, font, self.text_color).right() + 10.0;
        for (text, color) in &self.after {
            after_x = clip.text(pos2(after_x, y), Align2::LEFT_CENTER, text, FontId::proportional(self.size - 1.0), *color).right() + 8.0;
        }
        name(&resp, self.text);
        resp
    }
}
