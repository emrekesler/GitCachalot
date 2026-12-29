//! The dialog that puts files whose conflict was already resolved back into conflict.

use std::collections::BTreeSet;

use eframe::egui::{self, Label, RichText, ScrollArea};
use gc_git::{Op, RepoSnapshot, ResolvedConflict};

use crate::app::Action;
use crate::dialog::{self, Foot, Kind};
use crate::i18n::t;
use crate::theme::{self, icons};

/// Only what is ticked: the files come from the snapshot, which changes when they are resolved again elsewhere.
#[derive(Default)]
pub struct ReopenConflicts {
    ticked: BTreeSet<String>,
}

impl ReopenConflicts {
    /// Returns false when the dialog is done, also when the operation it belongs to is over.
    pub fn show(&mut self, ui: &mut egui::Ui, snap: Option<&RepoSnapshot>, busy: bool, actions: &mut Vec<Action>) -> bool {
        let Some(files) = snap.map(|s| &s.resolved).filter(|f| !f.is_empty()) else { return false };
        self.ticked.retain(|path| files.iter().any(|f| f.path == *path));
        let sub = t("Pick the files you want to resolve again. Everything else in the operation stays as it is.");
        dialog::head(ui, icons::ARROW_COUNTER_CLOCKWISE, t("Bring back conflicts"), Some(sub));
        if files.len() > 1 {
            let mut all = self.ticked.len() == files.len();
            if ui.checkbox(&mut all, RichText::new(t("Select all")).strong()).changed() {
                self.ticked = files.iter().filter(|_| all).map(|f| f.path.clone()).collect();
            }
            ui.separator();
        }
        ScrollArea::vertical().max_height(260.0).show(ui, |ui| {
            for f in files {
                ui.horizontal_wrapped(|ui| {
                    let mut on = self.ticked.contains(&f.path);
                    if ui.checkbox(&mut on, &f.path).changed() {
                        if on { self.ticked.insert(f.path.clone()) } else { self.ticked.remove(&f.path) };
                    }
                    // After a long path it goes to the next line in one piece.
                    ui.add(Label::new(RichText::new(kind(f)).small().color(theme::c().text_dim)).extend());
                });
            }
        });
        ui.add_space(8.0);
        dialog::warning(ui, t("These files go back to how git left them at the conflict. How you resolved them, and anything you changed in them since, is lost."));
        match dialog::foot(ui, &[(t("Bring back"), Kind::Danger, !busy && !self.ticked.is_empty())], false) {
            Foot::Pick(_) => {
                let picked = files.iter().filter(|f| self.ticked.contains(&f.path)).cloned().collect();
                actions.push(Action::Op(Op::ReopenConflicts(picked)));
                false
            }
            Foot::Cancel => false,
            Foot::None => true,
        }
    }
}

fn kind(f: &ResolvedConflict) -> &'static str {
    match (&f.base, &f.ours, &f.theirs) {
        (_, None, _) | (_, _, None) => t("deleted on one side"),
        (None, ..) => t("added on both sides"),
        _ => t("changed on both sides"),
    }
}
