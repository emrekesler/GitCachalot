//! The dialog that asks which side of a merge stays when the merge is reverted.

use eframe::egui::{self, Label, RichText, ScrollArea, TextWrapMode};
use gc_git::{short, MergeSide, Oid, Op};

use crate::app::Action;
use crate::dialog::{self, Foot, Kind};
use crate::i18n::t;
use crate::tf;
use crate::theme::{self, icons};

pub struct RevertMerge {
    id: Oid,
    sides: Vec<MergeSide>,
    /// Index in `sides`. Starts at the first parent even when nothing is left to undo there:
    /// the other side would be the opposite of what is usually wanted.
    keep: usize,
}

impl RevertMerge {
    pub fn new(id: Oid, sides: Vec<MergeSide>) -> Self {
        Self { id, sides, keep: 0 }
    }

    /// Returns false when the dialog is done.
    pub fn show(&mut self, ui: &mut egui::Ui, actions: &mut Vec<Action>) -> bool {
        let sub = t("A new commit undoes what the merge brought in. The merge and its commits stay in the history.");
        dialog::head(ui, icons::ARROW_COUNTER_CLOCKWISE, &tf!("Revert merge {sha}?", sha = short(self.id)), Some(sub));
        ui.label(RichText::new(t("Which side should stay?")).color(theme::c().text_strong));
        ui.add_space(4.0);
        ScrollArea::vertical().max_height(220.0).show(ui, |ui| {
            ui.style_mut().wrap_mode = Some(TextWrapMode::Truncate);
            for (i, s) in self.sides.iter().enumerate() {
                let name = format!("{}  {}", short(s.parent), s.summary);
                ui.add_enabled_ui(!s.nothing, |ui| ui.radio_value(&mut self.keep, i, name));
                let role = if i == 0 { t("received the merge") } else { t("was merged in") };
                let effect = if s.nothing { t("nothing to undo").to_owned() } else { tf!("undoes {commits} commits, {files} files", commits = s.commits, files = s.files) };
                ui.indent(i, |ui| ui.add(Label::new(RichText::new(format!("{role} · {effect}")).color(theme::c().text_dim))));
                ui.add_space(4.0);
            }
        });
        ui.add_space(4.0);
        dialog::warning(ui, t("Merging the same branch again won't bring these changes back. To get them back, revert the new commit."));
        let side = self.sides.get(self.keep).filter(|s| !s.nothing);
        if let Some(side) = side.filter(|s| !s.conflicts.is_empty()) {
            let paths: Vec<&str> = side.conflicts.iter().map(String::as_str).collect();
            dialog::files(ui, t("These files were changed again after the merge. Git will stop there and you resolve them next, or abort:"), &paths);
        }
        match dialog::foot(ui, &[(t("Revert merge"), Kind::Primary, side.is_some())], false) {
            Foot::Pick(_) => {
                actions.extend(side.map(|s| Action::Op(Op::RevertMerge { id: self.id, keep: s.parent })));
                false
            }
            Foot::Cancel => false,
            Foot::None => true,
        }
    }
}
