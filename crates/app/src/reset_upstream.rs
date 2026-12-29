//! The menu item and the dialog that make a local branch the same as its remote branch again.

use eframe::egui::{self, Label, RichText, ScrollArea, TextStyle};
use gc_git::{short, Branch, Op, RepoOp, RepoSnapshot, UpstreamReset};

use crate::app::Action;
use crate::dialog::{self, Foot, Kind};
use crate::i18n::t;
use crate::tf;
use crate::theme::{self, icons};
use crate::upstream::plain;

/// Only for a branch with commits that its remote branch of the same name doesn't have; without any, Pull does the same.
/// A branch that follows another name (a new one made from `origin/main`) would lose all of its work.
pub fn menu_item(ui: &mut egui::Ui, snap: &RepoSnapshot, b: &Branch, actions: &mut Vec<Action>) {
    let Some(up) = b.upstream.as_ref().filter(|up| snap.remotes.iter().any(|(r, _)| **up == format!("{r}/{}", b.name))) else { return };
    // Without a commit on the checked-out branch there would be no Undo.
    if b.ahead == 0 || snap.head_id.is_none() || (!b.is_head && snap.worktree_of(&b.name).is_some()) {
        return;
    }
    let free = snap.op == RepoOp::None && snap.conflicts() == 0;
    let r = ui.add_enabled(free, egui::Button::new(tf!("Reset '{name}' to '{upstream}'…", name = b.name, upstream = up)));
    if r.on_disabled_hover_text(t("Resolve the conflicts or finish the operation in progress first.")).clicked() {
        actions.push(Action::StartUpstreamReset(b.name.clone()));
        ui.close();
    }
}

/// Returns false when the dialog is done.
pub fn show(ui: &mut egui::Ui, info: &UpstreamReset, snap: Option<&RepoSnapshot>, actions: &mut Vec<Action>) -> bool {
    let UpstreamReset { branch, from, upstream, to, commits } = info;
    let name = plain(upstream);
    let sub = tf!("Your branch becomes the same as '{upstream}' was at the last fetch. This helps after someone rewrote it with a force push.", upstream = name);
    dialog::head(ui, icons::ARROW_COUNTER_CLOCKWISE, &tf!("Reset '{name}' to '{upstream}'?", name = branch, upstream = name), Some(&sub));
    ui.label(RichText::new(tf!("Commits that leave the branch: {n}", n = commits.len())).color(theme::c().text_strong));
    // `horizontal` makes each row at least this high; with a lower value the list would jump while scrolling.
    let row = ui.text_style_height(&TextStyle::Body).max(ui.spacing().interact_size.y);
    ScrollArea::vertical().id_salt("leaving_commits").max_height(150.0).auto_shrink([false, true]).show_rows(ui, row, commits.len(), |ui, rows| {
        for c in &commits[rows] {
            ui.horizontal(|ui| {
                if !c.kept {
                    ui.label(RichText::new(icons::WARNING).color(theme::c().yellow));
                }
                ui.add(Label::new(RichText::new(format!("{}  {}", short(c.id), c.summary)).color(theme::c().text_dim)).truncate());
            });
        }
    });
    ui.add_space(8.0);
    let lost = commits.iter().filter(|c| !c.kept).count();
    if lost > 0 {
        dialog::warning(ui, &tf!("Commits whose changes are on no other branch or tag: {n}. Undo brings them back.", n = lost));
    } else {
        ui.label(t("Nothing is lost: the changes of these commits are also on the remote branch, another branch or a tag."));
    }
    if snap.is_some_and(|s| s.has_wip() && s.head_branch.as_ref() == Some(branch)) {
        ui.add_space(8.0);
        ui.label(RichText::new(t("Your uncommitted changes are kept. If one of them is in the way, nothing is changed.")).color(theme::c().text_dim));
    }
    match dialog::foot(ui, &[(t("Reset branch"), if lost > 0 { Kind::Danger } else { Kind::Primary }, true)], false) {
        Foot::Pick(_) => {
            actions.push(Action::Op(Op::ResetToUpstream { branch: branch.clone(), from: *from, upstream: upstream.clone(), to: *to }));
            false
        }
        Foot::Cancel => false,
        Foot::None => true,
    }
}
