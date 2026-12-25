//! The dialog for a commit that a hook refused: what the hook wrote, and committing without the hooks.

use eframe::egui::{self, Label, RichText, ScrollArea};
use gc_git::{HeadState, Op};

use crate::app::Action;
use crate::dialog::{self, Foot, Kind};
use crate::i18n::t;
use crate::theme::{self, icons};

/// The end of a longer output is shown; a hook that runs all tests can write megabytes.
const SHOWN_LINES: usize = 400;
const SHOWN_CHARS: usize = 40_000;

pub struct HookRejected {
    op: Op,
    head: HeadState,
    /// Which hook it was, as a sentence.
    title: String,
    output: String,
}

impl HookRejected {
    /// `message`: a sentence that names the hook, then what the hook wrote.
    pub fn new(op: Op, head: HeadState, message: &str) -> Self {
        let (title, output) = message.split_once('\n').unwrap_or((message, ""));
        Self { op, head, title: title.to_owned(), output: without_colors(output) }
    }

    /// Returns false when the dialog is done.
    pub fn show(&self, ui: &mut egui::Ui, busy: bool, actions: &mut Vec<Action>) -> bool {
        dialog::head(ui, icons::WARNING, t(&self.title), Some(t("Nothing was committed, and your message is kept.")));
        if self.output.is_empty() {
            ui.label(t("The hook didn't say why."));
        } else {
            let shown = tail(&self.output);
            egui::Frame::NONE.fill(theme::c().input).corner_radius(4).inner_margin(8).show(ui, |ui| {
                ScrollArea::vertical().max_height(260.0).auto_shrink([false, true]).show(ui, |ui| {
                    ui.add(Label::new(RichText::new(shown).monospace().size(12.5)).wrap().selectable(true));
                });
            });
            ui.add_space(4.0);
            ui.horizontal(|ui| {
                theme::copy_button(ui, &self.output, t("Copy the whole output"));
                if shown.len() < self.output.len() {
                    ui.label(RichText::new(t("Only the end is shown.")).color(theme::c().text_dim));
                }
            });
        }
        ui.add_space(8.0);
        dialog::warning(ui, t("Committing without hooks skips this repository's own checks, for this commit only."));
        match dialog::foot(ui, &[(t("Commit without hooks"), Kind::Plain, !busy)], false) {
            Foot::Pick(_) => {
                actions.push(Action::Op(Op::WithoutHooks { op: Box::new(self.op.clone()), head: self.head.clone() }));
                false
            }
            Foot::Cancel => false,
            Foot::None => true,
        }
    }
}

/// The last lines, as many as can be drawn without slowing the window down.
fn tail(text: &str) -> &str {
    let lines = text.rmatch_indices('\n').nth(SHOWN_LINES - 1).map_or(0, |(i, _)| i + 1);
    let chars = text.char_indices().rev().nth(SHOWN_CHARS - 1).map_or(0, |(i, _)| i);
    &text[lines.max(chars)..]
}

/// Without the terminal's color codes (`ESC [ … m` and the like), which many hooks write even into a pipe.
fn without_colors(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '\u{1b}' if chars.next_if_eq(&'[').is_some() => {
                // Ends with a letter; what comes before are its numbers.
                while chars.next().is_some_and(|c| !('@'..='~').contains(&c)) {}
            }
            '\u{1b}' | '\r' => {}
            c => out.push(c),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn color_codes_and_carriage_returns_are_removed() {
        assert_eq!(without_colors("\u{1b}[1;31mşu [x] failed\u{1b}[0m\r\nend\u{1b}[K"), "şu [x] failed\nend");
        assert_eq!(without_colors("cut \u{1b}[3"), "cut ");
    }

    #[test]
    fn long_output_keeps_its_end() {
        assert_eq!(tail("a\nb"), "a\nb");
        let lines: String = (0..1000).map(|i| format!("line {i}\n")).collect();
        let shown = tail(lines.trim_end());
        assert!(shown.starts_with("line 600\n") && shown.ends_with("line 999"), "{shown}");
        assert_eq!(tail(&"ü".repeat(SHOWN_CHARS + 5)).chars().count(), SHOWN_CHARS);
    }
}
