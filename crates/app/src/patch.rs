//! Patch files: the menu entry that saves commits as one, and the dialog that shows what is in one before
//! it is applied.

use std::sync::Arc;

use eframe::egui::{self, Label, RichText, ScrollArea, TextWrapMode};
use gc_git::{short, Change, Oid, Op, PatchFile, RepoOp, RepoSnapshot};

use crate::app::Action;
use crate::dialog::{self, Foot, Kind};
use crate::i18n::t;
use crate::tf;
use crate::theme::{self, icons};

const ROW_H: f32 = 20.0;

/// `ids`: oldest first; `merges`: one of them is a merge, which a patch can't hold.
pub fn save_item(ui: &mut egui::Ui, label: String, ids: Vec<Oid>, merges: bool, actions: &mut Vec<Action>) {
    let r = ui.add_enabled(!merges, egui::Button::new(label)).on_disabled_hover_text(t("Merge commits can't be saved as a patch."));
    if r.clicked() {
        actions.push(Action::SavePatch(ids));
        ui.close();
    }
}

pub fn open_item(ui: &mut egui::Ui, actions: &mut Vec<Action>) {
    if ui.button(t("Apply patch file…")).clicked() {
        actions.push(Action::OpenPatch);
        ui.close();
    }
}

/// Starts with the SHA, so that it is never empty or a name Windows reserves.
pub fn file_name(ids: &[Oid], summary: &str) -> String {
    let Some(first) = ids.first() else { return "commits.patch".into() };
    if ids.len() > 1 {
        return format!("{}-{}-commits.patch", short(*first), ids.len());
    }
    let words: Vec<&str> = summary.split(|c: char| !c.is_alphanumeric()).filter(|w| !w.is_empty()).collect();
    let words: String = words.join("-").chars().take(50).collect();
    format!("{}-{}", short(*first), words).trim_end_matches('-').to_owned() + ".patch"
}

/// Why the patch can't be applied right now.
fn blocked(snap: &RepoSnapshot, patch: &PatchFile) -> Option<&'static str> {
    if snap.op != RepoOp::None || snap.conflicts() > 0 {
        return Some(t("Resolve the conflicts or finish the operation in progress first."));
    }
    let changed = !snap.staged.is_empty() || snap.unstaged.iter().any(|f| f.change != Change::Added);
    (changed && !patch.commits.is_empty()).then(|| t("There are uncommitted changes in the working directory; commit or stash them first."))
}

/// Returns false when the dialog is done.
pub fn show(ui: &mut egui::Ui, patch: &Arc<PatchFile>, snap: Option<&RepoSnapshot>, actions: &mut Vec<Action>) -> bool {
    let branch = snap.and_then(|s| s.head_branch.as_deref()).unwrap_or("HEAD");
    let sub = if patch.commits.is_empty() {
        t("The changes go to your working directory; nothing is committed.").to_owned()
    } else {
        tf!("These commits are added to '{branch}' with their author and message.", branch)
    };
    dialog::head(ui, icons::FILE_ARROW_DOWN, &tf!("Apply {name}?", name = patch.name), Some(&sub));
    ui.scope(|ui| {
        ui.style_mut().wrap_mode = Some(TextWrapMode::Truncate);
        // Otherwise a row is as high as a button, and the list scrolls to the wrong place.
        ui.spacing_mut().interact_size.y = ROW_H;
        let dim = |text: String| RichText::new(text).size(12.5).color(theme::c().text_dim);
        if !patch.commits.is_empty() {
            list(ui, "patch_commits", patch.commits.len(), |ui, i| {
                let c = &patch.commits[i];
                // A long summary leaves no room for the author.
                ui.add(Label::new(format!("{}  ·  {}", c.summary, c.author))).on_hover_text(format!("{}\n{}", c.summary, c.author));
            });
            ui.add_space(8.0);
        }
        ui.label(dim(tf!("Changed files: {n}", n = patch.files.len())));
        list(ui, "patch_files", patch.files.len(), |ui, i| {
            let f = &patch.files[i];
            let lines = f.lines.map_or_else(|| t("binary").to_owned(), |(added, removed)| format!("+{added}  −{removed}"));
            ui.add(Label::new(dim(format!("{lines}   {}", f.path)))).on_hover_text(&f.path);
        });
    });
    let blocked = snap.and_then(|s| blocked(s, patch));
    if let Some(why) = blocked {
        ui.add_space(8.0);
        dialog::warning(ui, why);
    }
    match dialog::foot(ui, &[(t("Apply patch"), Kind::Primary, snap.is_some() && blocked.is_none())], false) {
        Foot::Pick(_) => {
            actions.push(Action::Op(Op::ApplyPatchFile(patch.clone())));
            false
        }
        Foot::Cancel => false,
        Foot::None => true,
    }
}

fn list(ui: &mut egui::Ui, id: &str, rows: usize, mut row: impl FnMut(&mut egui::Ui, usize)) {
    ScrollArea::vertical().id_salt(id).max_height(150.0).auto_shrink([false, true]).show_rows(ui, ROW_H, rows, |ui, range| {
        for i in range {
            ui.horizontal(|ui| row(ui, i));
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn file_names_work_on_every_system() {
        let id = |n: u8| Oid::from_str(&format!("{n:02x}").repeat(20)).unwrap();
        assert_eq!(file_name(&[id(1)], "Fix: login/out <again>?"), "0101010-Fix-login-out-again.patch");
        assert_eq!(file_name(&[id(1)], "Giriş düzeltildi"), "0101010-Giriş-düzeltildi.patch");
        assert_eq!(file_name(&[id(1)], "../.."), "0101010.patch");
        assert_eq!(file_name(&[id(1)], &"ş".repeat(300)).chars().count(), 64);
        assert_eq!(file_name(&[id(1), id(2)], "x"), "0101010-2-commits.patch");
    }
}
