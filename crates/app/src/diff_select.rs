//! Selecting text in a diff with the mouse, to copy it. In split view the selection stays on the side it was started on.

use std::ops::Range;

use eframe::egui::{self, pos2, vec2, Color32, CursorIcon, Event, FontId, Painter, Rect};

pub const SHORTCUT: &str = if cfg!(target_os = "macos") { "⌘C" } else { "Ctrl+C" };

/// Pixels scrolled per second for each pixel the pointer is outside.
const PULL: f32 = 10.0;

/// A place in the text: row, then byte in its line.
type Spot = (usize, usize);

pub struct TextSelection {
    /// The new side in split view; the inline view has only this one.
    pub right: bool,
    anchor: Spot,
    head: Spot,
    /// The mouse button is still down.
    dragging: bool,
    /// Where to scroll to, because the pointer was dragged over the edge.
    scroll_to: Option<f32>,
}

/// Where the lines were drawn in this frame.
pub struct Drawn {
    /// A drawn row and its place; all rows are as high as this one.
    pub row: usize,
    pub rect: Rect,
    /// The number of rows, drawn or not.
    pub rows: usize,
    /// The part of the list on screen.
    pub view: Rect,
    /// The code column of the side the selection is on.
    pub code: egui::Rangef,
}

impl TextSelection {
    pub fn start(right: bool) -> Self {
        Self { right, anchor: (0, 0), head: (0, 0), dragging: true, scroll_to: None }
    }

    pub fn dragging(&self) -> bool {
        self.dragging
    }

    pub fn take_scroll(&mut self) -> Option<f32> {
        self.scroll_to.take()
    }

    fn ends(&self) -> (Spot, Spot) {
        (self.anchor.min(self.head), self.anchor.max(self.head))
    }

    /// The selected part of a row, and whether the selection goes on below it.
    pub fn on(&self, row: usize, right: bool, text: &str) -> Option<(Range<usize>, bool)> {
        let (from, to) = self.ends();
        if from == to || right != self.right || !(from.0..=to.0).contains(&row) {
            return None;
        }
        let start = if row == from.0 { from.1 } else { 0 };
        let end = if row == to.0 { to.1 } else { text.len() };
        text.get(start..end).map(|_| (start..end, row < to.0))
    }

    /// The selected text; `line` gives the text of a row on the selection's side, if it has any there.
    pub fn text<'a>(&self, line: impl Fn(usize) -> Option<&'a str>) -> String {
        let (from, to) = self.ends();
        let part = |row| {
            let text = line(row)?;
            self.on(row, self.right, text).map(|(r, _)| &text[r])
        };
        (from.0..=to.0).filter_map(part).collect::<Vec<_>>().join("\n")
    }

    /// Follows the pointer until the button is released. `press`: it went down in this frame.
    pub fn follow<'a>(&mut self, ui: &egui::Ui, at: &Drawn, press: bool, hscroll: &mut f32, line: impl Fn(usize) -> Option<&'a str>) {
        if !self.dragging {
            return;
        }
        let (down, released, moved, pos, dt) = ui.input(|i| {
            let p = &i.pointer;
            (p.primary_down(), p.primary_released(), p.is_decidedly_dragging(), p.latest_pos(), i.stable_dt.min(0.1))
        });
        self.dragging = down;
        let Some(pos) = pos.filter(|_| down || released) else { return };
        let height = at.rect.height();
        let top = at.rect.top() - at.row as f32 * height;
        let spot = |pos: egui::Pos2| {
            let row = (pos.y - top) / height;
            if row < 0.0 {
                return (0, 0);
            }
            let (row, below) = ((row as usize).min(at.rows - 1), row >= at.rows as f32);
            let text = line(row).unwrap_or_default();
            (row, if below { text.len() } else { byte_at(ui.painter(), text, pos.x - at.code.min + *hscroll) })
        };
        if press {
            self.anchor = spot(ui.input(|i| i.pointer.press_origin()).unwrap_or(pos));
            self.head = self.anchor;
        }
        // The pointer of a click shakes a little; that selects nothing.
        if !moved {
            return;
        }
        ui.set_cursor_icon(CursorIcon::Text);
        let head = spot(pos);
        if std::mem::replace(&mut self.head, head) != head {
            ui.ctx().request_repaint();
        }
        if down {
            let outside = |v: f32, r: egui::Rangef| v - r.clamp(v);
            let offset = at.view.top() - top;
            let to = (offset + outside(pos.y, at.view.y_range()) * PULL * dt).clamp(0.0, (at.rows as f32 * height - at.view.height()).max(0.0));
            let aside = outside(pos.x, at.code) * PULL * dt;
            *hscroll += aside; // kept within the longest line by the diff view
            if (to - offset).abs() > 0.5 {
                self.scroll_to = Some(to);
            }
            if self.scroll_to.is_some() || aside != 0.0 {
                ui.ctx().request_repaint();
            }
        }
    }
}

fn layout(p: &Painter, text: &str) -> std::sync::Arc<egui::Galley> {
    p.layout_no_wrap(text.to_owned(), FontId::monospace(12.5), Color32::WHITE)
}

/// The byte of `text` whose left edge is nearest to `x`.
fn byte_at(p: &Painter, text: &str, x: f32) -> usize {
    let galley = layout(p, text);
    let char = galley.cursor_from_pos(vec2(x, galley.size().y / 2.0)).index;
    text.char_indices().nth(char.0).map_or(text.len(), |(i, _)| i)
}

/// Marks the selected part of a line that is drawn from `left` on. `more`: the line break is selected too.
pub fn paint(p: &Painter, row: Rect, left: f32, text: &str, (part, more): (Range<usize>, bool), hscroll: f32) {
    let p = p.with_clip_rect(p.clip_rect().intersect(row.with_min_x(left - 2.0)));
    let x = |byte: usize| left - hscroll + layout(&p, &text[..byte]).size().x;
    let end = x(part.end) + if more { 6.0 } else { 0.0 };
    let rect = Rect::from_min_max(pos2(x(part.start), row.top()), pos2(end, row.bottom()));
    p.rect_filled(rect, 0.0, crate::theme::c().accent.gamma_multiply(0.3));
}

/// Whether Ctrl+C is meant for the diff: no text box and no dialog is using it.
pub fn copy_pressed(ui: &egui::Ui) -> bool {
    if ui.memory(|m| m.focused().is_some() || m.top_modal_layer().is_some()) {
        return false;
    }
    ui.input(|i| i.events.iter().any(|e| matches!(e, Event::Copy)))
}

#[cfg(test)]
mod tests {
    use super::*;

    const LINES: [Option<&str>; 5] = [Some("let ş = 1;"), None, Some(""), Some("\tdone()"), Some("}")];

    fn select(anchor: Spot, head: Spot) -> TextSelection {
        TextSelection { anchor, head, ..TextSelection::start(true) }
    }

    fn text(s: &TextSelection) -> String {
        s.text(|row| LINES[row])
    }

    #[test]
    fn takes_parts_of_lines_in_either_direction() {
        assert_eq!(text(&select((0, 4), (0, 6))), "ş");
        // The gap in row 1 has no line on this side; the empty line in row 2 is one.
        assert_eq!(text(&select((0, 10), (3, 5))), ";\n\n\tdone");
        assert_eq!(text(&select((3, 5), (0, 10))), ";\n\n\tdone");
        assert_eq!(text(&select((3, 0), (4, 0))), "\tdone()\n", "with its line break");
        assert_eq!(text(&select((0, 4), (0, 4))), "");
    }

    #[test]
    fn stays_on_its_side_and_never_cuts_a_character() {
        let s = select((0, 4), (3, 2));
        assert_eq!(s.on(0, true, "let ş = 1;"), Some((4..11, true)));
        assert_eq!(s.on(0, false, "let ş = 1;"), None);
        assert_eq!(s.on(3, true, "\tdone()"), Some((0..2, false)));
        assert_eq!(s.on(4, true, "}"), None);
        // The file changed meanwhile.
        assert_eq!(s.on(0, true, "ab"), None);
        assert_eq!(s.on(0, true, "abcş"), None);
    }
}
