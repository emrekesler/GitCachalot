//! The menu item and the dialog for moving the newest commits of the checked-out branch to a new one.

use eframe::egui::{self, Label, RichText, ScrollArea, TextEdit, TextStyle};
use gc_git::{short, CommitMove, Oid, Op, RepoOp, RepoSnapshot};

use crate::app::Action;
use crate::dialog::{self, Foot, Kind};
use crate::i18n::t;
use crate::tf;
use crate::theme::{self, icons};

pub fn menu_item(ui: &mut egui::Ui, snap: &RepoSnapshot, id: Oid, actions: &mut Vec<Action>) {
    let text = if snap.head_id == Some(id) { t("Move this commit to a new branch…") } else { t("Move this and later commits to a new branch…") };
    let blocked = blocked(snap, id);
    let r = ui.add_enabled(blocked.is_none(), egui::Button::new(text));
    if r.on_disabled_hover_text(blocked.unwrap_or_default()).clicked() {
        actions.push(Action::StartMoveCommits(id));
        ui.close();
    }
}

/// Why the commits from `id` on can't be moved; `None` if they can.
fn blocked(snap: &RepoSnapshot, id: Oid) -> Option<&'static str> {
    if snap.op != RepoOp::None || snap.conflicts() > 0 {
        return Some(t("Resolve the conflicts or finish the operation in progress first."));
    }
    if snap.head_branch.is_none() {
        return Some(t("Check out a branch first."));
    }
    let mut cur = snap.head_id;
    // Where the loaded history ends (or HEAD is out of focus), the lookup after the click checks the rest.
    while let Some(c) = cur.and_then(|c| snap.index_of.get(&c)).map(|&r| &snap.commits[r]) {
        cur = c.parents.first().copied();
        if c.id == id {
            return cur.is_none().then(|| t("The first commit can't be moved: the branch would be left without commits."));
        }
        if cur.is_none() {
            return Some(t("Only commits made or merged on the checked-out branch can be moved."));
        }
    }
    None
}

pub struct MoveCommits {
    info: CommitMove,
    name: String,
}

impl MoveCommits {
    pub fn new(info: CommitMove) -> Self {
        Self { info, name: String::new() }
    }

    /// Returns false when the dialog is done.
    pub fn show(&mut self, ui: &mut egui::Ui, snap: Option<&RepoSnapshot>, actions: &mut Vec<Action>) -> bool {
        let CommitMove { branch, head, base, base_summary, commits, pushed } = &self.info;
        let title = match commits.as_slice() {
            [(one, _)] => tf!("Move {sha} to a new branch", sha = short(*one)),
            all => tf!("Move {n} commits to a new branch", n = all.len()),
        };
        dialog::head(ui, icons::GIT_BRANCH, &title, Some(t("The new branch gets these commits and is checked out. Your files and uncommitted changes stay as they are.")));
        ui.add(TextEdit::singleline(&mut self.name).hint_text(t("branch name, e.g. feature/PVF-1234")).desired_width(f32::INFINITY)).request_focus();
        let name = self.name.trim();
        // `Main` next to `main` would be the same file on Windows and macOS.
        let taken = snap.is_some_and(|s| s.branches.iter().any(|b| b.remote.is_none() && b.name.to_lowercase() == name.to_lowercase()));
        let valid = gc_git::valid_branch_name(name);
        if taken {
            dialog::warning(ui, t("A branch with this name already exists."));
        } else if !name.is_empty() && !valid {
            dialog::warning(ui, t("This isn't a valid branch name."));
        }
        ui.add_space(8.0);
        let line = |id: &Oid, summary: &str| RichText::new(format!("{}  {summary}", short(*id))).color(theme::c().text_dim);
        ui.label(RichText::new(t("Commits to move")).color(theme::c().text_strong));
        let row = ui.text_style_height(&TextStyle::Body);
        ScrollArea::vertical().id_salt("commits_to_move").max_height(150.0).auto_shrink([false, true]).show_rows(ui, row, commits.len(), |ui, rows| {
            for (id, summary) in &commits[rows] {
                ui.add(Label::new(line(id, summary)).truncate());
            }
        });
        ui.add_space(8.0);
        ui.add(Label::new(tf!("'{branch}' goes back to {commit}", branch, commit = format!("{}  {base_summary}", short(*base)))).wrap());
        if let Some((remote, n)) = pushed {
            ui.add_space(8.0);
            dialog::warning(ui, &tf!("{n} of these commits are already on {remote} and stay there: the next pull brings them back to '{branch}'.", n, remote, branch));
        }
        match dialog::foot(ui, &[(t("Move commits"), Kind::Primary, valid && !taken)], true) {
            Foot::Pick(_) => {
                actions.push(Action::Op(Op::MoveToNewBranch { name: name.to_owned(), branch: branch.clone(), head: *head, base: *base }));
                false
            }
            Foot::Cancel => false,
            Foot::None => true,
        }
    }
}
