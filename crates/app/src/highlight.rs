//! Syntax highlighting for diff lines (syntect, pure Rust regex; the same on every platform).
//! Computed on a background thread while the diff loads; the old and the new side are processed in order with
//! separate states, so that multi-line comments and strings are colored correctly.

use std::collections::HashMap;
use std::ops::Range;
use std::path::Path;
use std::sync::LazyLock;

use eframe::egui::Color32;
use gc_git::{FileDiff, Line, LineKind};
use syntect::easy::HighlightLines;
use syntect::highlighting::{Theme, ThemeSet};
use syntect::parsing::{SyntaxReference, SyntaxSet};

pub type Spans = Vec<(Range<usize>, Color32)>;

static SYNTAXES: LazyLock<SyntaxSet> = LazyLock::new(SyntaxSet::load_defaults_newlines);
static THEMES: LazyLock<ThemeSet> = LazyLock::new(ThemeSet::load_defaults);

/// The syntax theme that suits the active theme (dark or light background).
fn theme() -> &'static Theme {
    &THEMES.themes[if crate::theme::c().dark { "base16-ocean.dark" } else { "InspiredGitHub" }]
}

/// What is prepared in the background to draw a diff. Color ranges by line number: deleted lines by their old number,
/// the others by the new one.
#[derive(Default)]
pub struct Highlight {
    old: HashMap<u32, Spans>,
    new: HashMap<u32, Spans>,
    /// Both versions of a binary file that is an image.
    pub images: Option<crate::image_diff::ImageDiff>,
}

impl Highlight {
    pub fn get(&self, l: &Line) -> Option<&Spans> {
        match l.kind {
            LineKind::Del => self.old.get(&l.old_no?),
            _ => self.new.get(&l.new_no?),
        }
    }
}

fn syntax_for(path: &str) -> Option<&'static SyntaxReference> {
    let p = Path::new(path);
    let ext = p.extension().and_then(|e| e.to_str()).or_else(|| p.file_name().and_then(|n| n.to_str()))?;
    SYNTAXES.find_syntax_by_extension(ext)
}

fn spans(h: &mut HighlightLines, text: &str) -> Spans {
    let line = format!("{text}\n");
    let Ok(parts) = h.highlight_line(&line, &SYNTAXES) else { return Vec::new() };
    let mut out = Vec::with_capacity(parts.len());
    let mut pos = 0;
    for (style, s) in parts {
        let end = (pos + s.len()).min(text.len());
        if end > pos {
            let c = style.foreground;
            out.push((pos..end, Color32::from_rgb(c.r, c.g, c.b)));
        }
        pos += s.len();
    }
    out
}

/// Lines of a whole file (blame); empty if the language isn't recognized.
pub fn highlight_lines<'a>(path: &str, lines: impl Iterator<Item = &'a str>) -> Vec<Spans> {
    let Some(syntax) = syntax_for(path) else { return Vec::new() };
    let mut h = HighlightLines::new(syntax, theme());
    lines.map(|l| spans(&mut h, l)).collect()
}

pub fn highlight(fd: &FileDiff, path: &str) -> Highlight {
    let mut out = Highlight::default();
    let Some(syntax) = syntax_for(path) else { return out };
    for hunk in &fd.hunks {
        // Every hunk starts independently (we don't see the lines in between).
        let mut old = HighlightLines::new(syntax, theme());
        let mut new = HighlightLines::new(syntax, theme());
        for l in &hunk.lines {
            if l.kind != LineKind::Add
                && let Some(no) = l.old_no
            {
                let s = spans(&mut old, &l.text);
                if l.kind == LineKind::Del {
                    out.old.insert(no, s);
                }
            }
            if l.kind != LineKind::Del
                && let Some(no) = l.new_no
            {
                out.new.insert(no, spans(&mut new, &l.text));
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn spans_cover_text_without_newline() {
        let mut h = HighlightLines::new(syntax_for("a.rs").unwrap(), theme());
        let text = "fn main() { let x = \"ş\"; }";
        let s = spans(&mut h, text);
        assert!(s.len() > 1);
        assert_eq!(s.last().unwrap().0.end, text.len());
        assert!(s.iter().all(|(r, _)| text.is_char_boundary(r.start) && text.is_char_boundary(r.end)));
        assert!(syntax_for("README").is_none() || syntax_for("x.unknownext").is_none());
    }
}
