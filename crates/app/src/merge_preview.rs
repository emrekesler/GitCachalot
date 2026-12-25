//! The "Merge preview" dialog: whether merging a branch would conflict, and where, before doing it.

use eframe::egui::{self, RichText, ScrollArea, Sense};
use gc_git::{ConflictKind, MergeTrial, Oid, Op, RepoOp, RepoSnapshot};

use crate::app::Action;
use crate::dialog::{self, Foot, Kind};
use crate::i18n::t;
use crate::rows::Row;
use crate::tf;
use crate::theme::{self, icons};

const ROW_SIZE: f32 = 13.0;
const LIST_H: f32 = 230.0;
/// How many files a warning names.
const NAMED: usize = 5;

/// Previews merging a branch into the checked-out one. Kept by name, so it follows both when they move.
pub struct MergePreview {
    name: String,
    remote: bool,
    /// The checked-out commit and the tip of the branch the result is for.
    ids: Option<(Oid, Oid)>,
    /// `None` while git is trying.
    result: Option<Result<gc_git::MergePreview, String>>,
}

impl MergePreview {
    pub fn new(name: String, remote: bool) -> Self {
        Self { name, remote, ids: None, result: None }
    }

    /// Ignores the result for commits the branches have left since.
    pub fn loaded(&mut self, ids: (Oid, Oid), result: Result<gc_git::MergePreview, String>) {
        if self.ids == Some(ids) {
            self.result = Some(result);
        }
    }

    /// Returns false when the dialog is done.
    pub fn show(&mut self, ui: &mut egui::Ui, snap: Option<&RepoSnapshot>, actions: &mut Vec<Action>) -> bool {
        let name = self.name.as_str();
        let cur = snap.and_then(|s| s.head_branch.as_deref()).unwrap_or("HEAD");
        dialog::head(ui, icons::GIT_MERGE, t("Merge preview"), Some(&format!("{name}  →  {cur}")));
        let tip = snap.and_then(|s| s.branches.iter().find(|b| b.name == name && b.remote.is_some() == self.remote)).map(|b| b.target);
        let (Some(snap), Some(ids)) = (snap, snap.and_then(|s| s.head_id).zip(tip)) else {
            dialog::warning(ui, &tf!("The branch '{name}' no longer exists.", name));
            return !dialog::close(ui);
        };
        if self.ids != Some(ids) {
            (self.ids, self.result) = (Some(ids), None);
            actions.push(Action::LoadMergePreview { ours: ids.0, theirs: ids.1 });
        }
        let trial = match &self.result {
            None => {
                ui.horizontal(|ui| {
                    ui.spinner();
                    ui.label(t("Trying the merge…"));
                });
                None
            }
            Some(Err(e)) => {
                dialog::warning(ui, t(e));
                return !dialog::close(ui);
            }
            Some(Ok(gc_git::MergePreview::UpToDate)) => {
                ui.label(tf!("'{cur}' already contains everything in '{name}', so there is nothing to merge.", cur, name));
                return !dialog::close(ui);
            }
            Some(Ok(gc_git::MergePreview::Unrelated)) => {
                dialog::warning(ui, &tf!("'{name}' and '{cur}' have no common history, so git won't merge them.", name, cur));
                return !dialog::close(ui);
            }
            Some(Ok(gc_git::MergePreview::Trial(trial))) => Some(trial),
        };
        let mut ready = false;
        if let Some(trial) = trial {
            outcome(ui, trial, name, cur);
            ready = blockers(ui, trial, snap);
        }
        match dialog::foot(ui, &[(t("Merge"), Kind::Primary, ready)], false) {
            Foot::Pick(_) => {
                actions.push(Action::Op(Op::Merge(self.name.clone())));
                false
            }
            Foot::Cancel => false,
            Foot::None => true,
        }
    }
}

fn outcome(ui: &mut egui::Ui, trial: &MergeTrial, name: &str, cur: &str) {
    let c = theme::c();
    let dim = |text: String| RichText::new(text).color(c.text_dim);
    let title = |icon: &str, text: String, color| RichText::new(format!("{icon}  {text}")).font(theme::semibold(14.0)).color(color);
    if !trial.conflicts {
        ui.label(title(icons::CHECK_CIRCLE, t("No conflicts").into(), c.green));
    } else if trial.conflicted.is_empty() {
        ui.label(title(icons::WARNING, t("The merge will stop with conflicts").into(), c.yellow));
    } else {
        ui.label(title(icons::WARNING, tf!("Files that will conflict: {n}", n = trial.conflicted.len()), c.yellow));
    }
    ui.label(dim(tf!("The merge brings {commits} commits and changes {files} files.", commits = trial.commits, files = trial.touched.len())));
    if trial.conflicted.is_empty() {
        return;
    }
    ui.add_space(6.0);
    let height = Row::new("", ROW_SIZE).height;
    // Rows without gaps, as in the sidebar.
    ui.scope(|ui| {
        ui.spacing_mut().item_spacing.y = 0.0;
        ScrollArea::vertical().id_salt("merge_conflicts").max_height(LIST_H).auto_shrink([false, true]).show_rows(ui, height, trial.conflicted.len(), |ui, rows| {
            for (path, kind) in &trial.conflicted[rows] {
                let why = match kind {
                    ConflictKind::BothChanged => t("changed on both sides").to_owned(),
                    ConflictKind::BothAdded => t("added on both sides").to_owned(),
                    ConflictKind::DeletedByUs => tf!("deleted in {branch}", branch = cur),
                    ConflictKind::DeletedByThem => tf!("deleted in {branch}", branch = name),
                    ConflictKind::Moved => t("renamed or moved").to_owned(),
                };
                // The name first: in a deep folder only the end of the path tells the files apart.
                let text = path.rsplit_once('/').map_or(path.clone(), |(folder, file)| format!("{file}   {folder}"));
                let mut row = Row::new(&text, ROW_SIZE);
                (row.icon, row.icon_color, row.sense, row.tip) = (icons::WARNING, c.yellow, Sense::hover(), false);
                row.right = vec![(why.clone(), c.text_dim)];
                row.show(ui).on_hover_text(format!("{path}\n{why}"));
            }
        });
    });
    ui.add_space(6.0);
    ui.label(dim(t("If you merge, you resolve these files next. You can also abort the merge then.").into()));
}

/// Says what the merge would cost or what keeps git from starting it now; returns whether it can start.
fn blockers(ui: &mut egui::Ui, trial: &MergeTrial, snap: &RepoSnapshot) -> bool {
    if snap.op != RepoOp::None || snap.conflicts() > 0 {
        ui.add_space(8.0);
        dialog::warning(ui, t("Resolve the conflicts or finish the operation in progress first."));
        return false;
    }
    if !trial.overwritten.is_empty() {
        let paths: Vec<&str> = trial.overwritten.iter().map(String::as_str).collect();
        files(ui, t("The merge writes over these ignored files on your disk, and your version is lost. Copy them first if you need them:"), &paths);
    }
    let paths = trial.in_the_way(&snap.staged, &snap.unstaged);
    if !paths.is_empty() {
        files(ui, t("These uncommitted changes are in the way of the merge. Commit or stash them first:"), &paths);
    }
    paths.is_empty()
}

fn files(ui: &mut egui::Ui, warning: &str, paths: &[&str]) {
    ui.add_space(8.0);
    dialog::warning(ui, warning);
    for path in paths.iter().take(NAMED) {
        ui.add(egui::Label::new(RichText::new(*path).color(theme::c().text)).truncate());
    }
    if paths.len() > NAMED {
        ui.label(RichText::new(tf!("and {n} more", n = paths.len() - NAMED)).color(theme::c().text_dim));
    }
}
