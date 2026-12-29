//! The menu item and the dialog for taking commits out of the checked-out branch.

use std::collections::HashSet;

use eframe::egui::{self, Label, RichText, ScrollArea, TextStyle};
use gc_git::{short, CommitDrop, Oid, Op, RepoOp, RepoSnapshot};

use crate::app::Action;
use crate::dialog::{self, Foot, Kind};
use crate::i18n::t;
use crate::rebase_guard::stash_note;
use crate::tf;
use crate::theme::{self, icons};

pub fn menu_item(ui: &mut egui::Ui, snap: &RepoSnapshot, ids: &[Oid], actions: &mut Vec<Action>) {
    let text = if ids.len() == 1 { t("Drop commit…").to_owned() } else { tf!("Drop {n} commits…", n = ids.len()) };
    let blocked = blocked(snap, ids);
    let r = ui.add_enabled(blocked.is_none(), egui::Button::new(text));
    if r.on_disabled_hover_text(blocked.unwrap_or_default()).clicked() {
        actions.push(Action::StartDropCommits(ids.to_vec()));
        ui.close();
    }
}

/// Why these commits can't be dropped; `None` if they can.
fn blocked(snap: &RepoSnapshot, ids: &[Oid]) -> Option<&'static str> {
    if snap.op != RepoOp::None || snap.conflicts() > 0 {
        return Some(t("Resolve the conflicts or finish the operation in progress first."));
    }
    let mut missing: HashSet<Oid> = ids.iter().copied().collect();
    let mut cur = snap.head_id;
    // Where the loaded history ends (or HEAD is out of focus), the lookup after the click checks the rest.
    while let Some(c) = cur.and_then(|c| snap.index_of.get(&c)).map(|&r| &snap.commits[r]) {
        let found = missing.remove(&c.id);
        cur = c.parents.first().copied();
        if c.parents.len() > 1 {
            return Some(if found { t("A merge commit can't be dropped. Revert it instead.") } else { t("Only commits in the checked-out branch's history, with no merge commit after them, can be dropped.") });
        }
        if found && cur.is_none() {
            return Some(t("The first commit can't be dropped: the later ones have nothing else to build on."));
        }
        if missing.is_empty() {
            return None;
        }
        if cur.is_none() {
            return Some(t("Only commits in the checked-out branch's history, with no merge commit after them, can be dropped."));
        }
    }
    None
}

pub struct DropCommits(pub CommitDrop);

impl DropCommits {
    /// Returns false when the dialog is done. `wip`: there are uncommitted changes.
    pub fn show(&mut self, ui: &mut egui::Ui, wip: bool, actions: &mut Vec<Action>) -> bool {
        let CommitDrop { branch, head, commits, later, pushed } = &self.0;
        let title = match commits.as_slice() {
            [(one, _)] => tf!("Drop commit {sha}", sha = short(*one)),
            all => tf!("Drop {n} commits", n = all.len()),
        };
        dialog::head(ui, icons::TRASH, &title, Some(t("Dropped commits leave the branch together with their changes. Other branches and tags that contain them keep them.")));
        ui.label(RichText::new(t("Commits to drop")).color(theme::c().text_strong));
        let row = ui.text_style_height(&TextStyle::Body);
        ScrollArea::vertical().id_salt("commits_to_drop").max_height(150.0).auto_shrink([false, true]).show_rows(ui, row, commits.len(), |ui, rows| {
            for (id, summary) in &commits[rows] {
                ui.add(Label::new(RichText::new(format!("{}  {summary}", short(*id))).color(theme::c().text_dim)).truncate());
            }
        });
        if *later > 0 {
            ui.add_space(8.0);
            ui.label(tf!("Later commits that are applied again: {n}. They get a new SHA, and you will be asked to resolve conflicts where they build on the dropped changes.", n = later));
        }
        if *pushed {
            ui.add_space(8.0);
            dialog::warning(ui, t("Some of these commits are already pushed: after changing them you'll need to force push."));
        }
        stash_note(ui, wip);
        match dialog::foot(ui, &[(t("Drop"), Kind::Danger, true)], false) {
            Foot::Pick(_) => {
                let ids = commits.iter().map(|(id, _)| *id).collect();
                actions.push(Action::Op(Op::DropCommits { ids, branch: branch.clone(), head: *head }));
                false
            }
            Foot::Cancel => false,
            Foot::None => true,
        }
    }
}
