//! Find in the open diff or blame (Ctrl+F): a bar under the diff header that marks every match
//! in the lines shown and jumps between them.

use std::ops::Range;

use eframe::egui::text::{LayoutJob, LayoutSection};
use eframe::egui::{self, vec2, Margin, RichText, TextEdit};

use crate::commit_search::{fold_char, select_all};
use crate::i18n::t;
use crate::tf;
use crate::theme::{self, icons};

/// One match. The order (row, side, position) is the order in which the matches are visited.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct Hit {
    pub row: usize,
    /// Split view: the match is in the right column. A context line, shown in both columns,
    /// counts once, as the right one. Always true in the single-column views.
    pub right: bool,
    pub start: usize,
    pub end: usize,
}

/// What the matches were computed from.
#[derive(Clone, PartialEq, Eq)]
struct Key {
    query: String,
    /// Rows are numbered differently in the split, inline and blame views.
    layout: (bool, bool),
    /// Changes with the content; `None` while there is nothing to search (loading, binary…).
    version: Option<u64>,
}

#[derive(Default)]
pub struct DiffSearch {
    query: String,
    /// Focus the text field (and select its text) on the next frame.
    pub focus: bool,
    hits: Vec<Hit>,
    current: Option<usize>,
    /// Scroll to the current match on this frame.
    reveal: bool,
    key: Option<Key>,
}

/// Case-insensitive, non-overlapping matches of `needle` (already folded) as byte ranges of `text`.
fn find(text: &str, needle: &[char]) -> Vec<Range<usize>> {
    let mut out = Vec::new();
    if needle.is_empty() {
        return out;
    }
    let mut from = 0;
    for (at, _) in text.char_indices() {
        if at >= from
            && let Some(len) = prefix_len(&text[at..], needle)
        {
            from = at + len;
            out.push(at..from);
        }
    }
    out
}

/// Bytes of `text` that `needle` covers if `text` starts with it.
fn prefix_len(text: &str, needle: &[char]) -> Option<usize> {
    let mut rest = needle;
    for (at, c) in text.char_indices() {
        if rest.is_empty() {
            return Some(at);
        }
        for folded in fold_char(c) {
            let (want, tail) = rest.split_first()?;
            if *want != folded {
                return None;
            }
            rest = tail;
        }
    }
    rest.is_empty().then_some(text.len())
}

impl DiffSearch {
    pub fn new(query: String) -> Self {
        Self { query, focus: true, ..Self::default() }
    }

    /// Recomputes the matches when the query or the content changed. `top`: first visible row.
    /// Typing moves on to the nearest match; new content never scrolls the view by itself.
    pub fn refresh<'a, I: Iterator<Item = (usize, bool, &'a str)>>(&mut self, layout: (bool, bool), version: Option<u64>, top: usize, rows: impl FnOnce() -> I) {
        let key = Key { query: self.query.clone(), layout, version };
        if self.key.as_ref() == Some(&key) {
            return;
        }
        let old = self.key.replace(key);
        let was = self.current.take().map(|i| self.hits[i].clone());
        self.hits.clear();
        self.reveal = false;
        let needle: Vec<char> = self.query.chars().flat_map(fold_char).collect();
        let typed = old.as_ref().map_or("", |k| &k.query) != self.query;
        if version.is_none() || needle.is_empty() {
            if typed && version.is_none() {
                // Still to be searched for, once the lines arrive.
                self.key = None;
            }
            return;
        }
        for (row, right, text) in rows() {
            self.hits.extend(find(text, &needle).into_iter().map(|r| Hit { row, right, start: r.start, end: r.end }));
        }
        let was = was.filter(|_| old.as_ref().is_some_and(|k| k.layout == layout));
        if typed {
            let from = was.map_or((top, false, 0), |h| (h.row, h.right, h.start));
            let next = self.hits.partition_point(|h| (h.row, h.right, h.start) < from);
            self.current = (!self.hits.is_empty()).then_some(if next < self.hits.len() { next } else { 0 });
            self.reveal = self.current.is_some();
        } else {
            self.current = was.and_then(|h| self.hits.binary_search(&h).ok());
        }
    }

    /// Next or previous match, wrapping around; without a current one, counted from row `top`.
    fn step(&mut self, forward: bool, top: usize) {
        let n = self.hits.len();
        if n == 0 {
            return;
        }
        let first_visible = self.hits.partition_point(|h| h.row < top);
        self.current = Some(match (self.current, forward) {
            (Some(i), true) => (i + 1) % n,
            (Some(i), false) => (i + n - 1) % n,
            (None, true) => first_visible % n,
            (None, false) => (first_visible + n - 1) % n,
        });
        self.reveal = true;
    }

    /// The match to scroll to, once per jump.
    pub fn take_reveal(&mut self) -> Option<Hit> {
        std::mem::take(&mut self.reveal).then(|| self.current.map(|i| self.hits[i].clone())).flatten()
    }

    /// Gives the matches in one line of text a background; the current one stands out.
    pub fn mark(&self, job: &mut LayoutJob, row: usize, right: bool) {
        let from = self.hits.partition_point(|h| (h.row, h.right) < (row, right));
        let len = self.hits[from..].partition_point(|h| (h.row, h.right) == (row, right));
        if len == 0 {
            return;
        }
        let c = theme::c();
        let mut hits = (from..from + len).map(|i| (&self.hits[i], self.current == Some(i))).peekable();
        let mut sections = Vec::with_capacity(job.sections.len() + 2 * len);
        for s in job.sections.drain(..) {
            let (mut pos, end) = (s.byte_range.start.0, s.byte_range.end.0);
            while pos < end {
                while hits.next_if(|(h, _)| h.end <= pos).is_some() {}
                let mut format = s.format.clone();
                let stop = match hits.peek() {
                    Some((h, current)) if h.start <= pos => {
                        if *current {
                            (format.background, format.color) = (c.orange, c.bg);
                        } else {
                            format.background = c.yellow.gamma_multiply(0.35);
                        }
                        h.end.min(end)
                    }
                    Some((h, _)) => h.start.min(end),
                    None => end,
                };
                sections.push(LayoutSection::new(egui::text::ByteIndex(pos)..egui::text::ByteIndex(stop), format));
                pos = stop;
            }
        }
        job.sections = sections;
    }

    /// Draws the bar; false when it was closed. `refresh` runs after typing, before the count is shown.
    pub fn show(&mut self, ui: &mut egui::Ui, top: usize, refresh: impl FnOnce(&mut Self)) -> bool {
        let mut open = true;
        let frame = egui::Frame::NONE.fill(theme::c().header).inner_margin(Margin::symmetric(8, 5));
        egui::Panel::top("diff_find").frame(frame).show(ui, |ui| {
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing = vec2(6.0, 4.0);
                ui.label(RichText::new(icons::MAGNIFYING_GLASS).color(theme::c().text_dim));
                let width = (ui.available_width() - 200.0).clamp(160.0, 340.0);
                let mut out = TextEdit::singleline(&mut self.query).hint_text(t("Find in the lines shown")).desired_width(width).show(ui);
                if std::mem::take(&mut self.focus) {
                    select_all(ui.ctx(), &mut out, &self.query);
                }
                let field = &out.response;
                // A single-line field gives up focus on Enter and Escape.
                let mut go = None;
                if field.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                    go = Some(ui.input(|i| !i.modifiers.shift));
                    field.request_focus();
                }
                // Escape belongs to an open menu or dialog first.
                let escape = (field.lost_focus() || ui.memory(|m| m.focused().is_none() && m.top_modal_layer().is_none()))
                    && !egui::Popup::is_any_open(ui.ctx())
                    && ui.input(|i| i.key_pressed(egui::Key::Escape));

                refresh(self);
                if !self.query.is_empty() && self.key.as_ref().is_some_and(|k| k.version.is_some()) {
                    let count = match self.current {
                        _ if self.hits.is_empty() => t("No matches").to_owned(),
                        Some(at) => format!("{} / {}", at + 1, self.hits.len()),
                        None => tf!("{n} matches", n = self.hits.len()),
                    };
                    ui.label(RichText::new(count).color(theme::c().text_dim));
                }
                let any = !self.hits.is_empty();
                if ui.add_enabled(any, egui::Button::new(icons::CARET_UP)).on_hover_text(t("Previous match (Shift+Enter)")).clicked() {
                    go = Some(false);
                }
                if ui.add_enabled(any, egui::Button::new(icons::CARET_DOWN)).on_hover_text(t("Next match (Enter)")).clicked() {
                    go = Some(true);
                }
                if let Some(forward) = go {
                    self.step(forward, top);
                    ui.ctx().request_repaint(); // the count above is from before the step
                }
                open = !(escape | ui.button(icons::X).on_hover_text(t("Close (Esc)")).clicked());
            });
        });
        open
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use eframe::egui::{Color32, FontId, TextFormat};

    fn found(text: &str, query: &str) -> Vec<String> {
        let needle: Vec<char> = query.chars().flat_map(fold_char).collect();
        find(text, &needle).into_iter().map(|r| text[r].to_owned()).collect()
    }

    #[test]
    fn finds_without_case_and_keeps_byte_positions() {
        assert_eq!(found("Foo fOO bar", "foo"), ["Foo", "fOO"]);
        assert_eq!(found("aaaa", "aa"), ["aa", "aa"], "matches do not overlap");
        assert_eq!(found("aab", "ab"), ["ab"]);
        assert_eq!(found("İLK ılık ilk", "ilk"), ["İLK", "ilk"]);
        assert_eq!(found("çöp ŞIK", "şik"), ["ŞIK"]);
        assert_eq!(found("a  b a b", "a  b"), ["a  b"], "spaces are searched literally");
        assert_eq!(found("ab", "abc"), Vec::<String>::new());
        assert_eq!(found("ab", ""), Vec::<String>::new());
    }

    const TEXT: [(usize, bool, &str); 4] = [(1, false, "one"), (1, true, "one one"), (5, true, "two"), (9, true, "one")];

    fn search(query: &str, top: usize) -> DiffSearch {
        let mut s = DiffSearch::default();
        s.refresh((false, true), Some(1), top, || TEXT.into_iter());
        s.query = query.into();
        s.refresh((false, true), Some(1), top, || TEXT.into_iter());
        s
    }

    #[test]
    fn typing_goes_to_the_nearest_match_and_stepping_wraps() {
        let mut s = search("one", 3);
        assert_eq!((s.hits.len(), s.current), (4, Some(3)), "first one from the visible rows on");
        assert_eq!(s.take_reveal().map(|h| h.row), Some(9));
        assert_eq!(s.take_reveal(), None, "scrolls once");
        s.step(true, 3);
        assert_eq!(s.current, Some(0));
        s.step(false, 3);
        assert_eq!(s.current, Some(3));
        assert_eq!(search("one", 100).current, Some(0), "wraps to the top");

        let mut none = search("nothing", 0);
        none.step(true, 0);
        assert_eq!((none.current, none.take_reveal()), (None, None));
    }

    #[test]
    fn new_content_keeps_the_match_but_never_scrolls() {
        let mut s = search("one", 3);
        s.take_reveal();
        s.refresh((false, true), Some(2), 0, || TEXT.into_iter());
        assert_eq!((s.current, s.take_reveal()), (Some(3), None));
        // Other content: the old position is gone, the next step starts from the visible rows.
        s.refresh((false, true), Some(3), 0, || TEXT[..3].iter().copied());
        assert_eq!((s.hits.len(), s.current, s.take_reveal()), (3, None, None));
        s.step(true, 5);
        assert_eq!(s.current, Some(0));
        // Row numbers mean something else in another layout.
        s.refresh((false, false), Some(3), 0, || TEXT.into_iter());
        assert_eq!(s.current, None);
        s.refresh((false, false), None, 0, || TEXT.into_iter());
        assert!(s.hits.is_empty(), "nothing to jump to while loading");
    }

    #[test]
    fn marking_splits_the_colored_sections_and_keeps_the_text() {
        let mut s = search("one", 0);
        // "ab|cşfg": a match across the color border, then the current one.
        s.hits = vec![Hit { row: 1, right: true, start: 1, end: 5 }, Hit { row: 1, right: true, start: 5, end: 6 }];
        s.current = Some(1);
        let fmt = |c| TextFormat { font_id: FontId::monospace(12.5), color: c, ..Default::default() };
        let mut job = LayoutJob::default();
        job.append("ab", 0.0, fmt(Color32::RED));
        job.append("cşfg", 0.0, fmt(Color32::BLUE));
        s.mark(&mut job, 1, false);
        assert_eq!(job.sections.len(), 2, "the other column has no matches");
        s.mark(&mut job, 1, true);
        let parts: Vec<_> = job.sections.iter().map(|x| (&job.text[x.byte_range.start.0..x.byte_range.end.0], x.format.background != Color32::TRANSPARENT)).collect();
        assert_eq!(parts, [("a", false), ("b", true), ("cş", true), ("f", true), ("g", false)]);
        assert_eq!(job.sections[2].format.color, Color32::BLUE);
        assert_eq!(job.sections[3].format.background, theme::c().orange);
    }
}
