//! The "Switch branch" dialog: type a part of a branch's name and press Enter. The branches used last come first, so
//! that going back to the previous one takes no typing.

use std::collections::HashSet;

use eframe::egui::{self, Key, Modifiers, RichText, ScrollArea, TextEdit};
use gc_git::{Branch, Op, RepoSnapshot};

use crate::app::Action;
use crate::dialog::{self, Foot, Kind};
use crate::i18n::t;
use crate::rows::Row;
use crate::theme::{self, icons};
use crate::{arrow_keys, sidebar, tf};

pub const SHORTCUT: &str = if cfg!(target_os = "macos") { "⌘B" } else { "Ctrl+B" };

const ROW_SIZE: f32 = 13.5;
const ROW_H: f32 = 25.0;
const LIST_H: f32 = 300.0;
/// Room for a note of two lines.
const NOTE_H: f32 = 36.0;

#[derive(Default)]
pub struct SwitchBranch {
    filter: String,
    /// Full ref of the chosen branch. By name, because the list can change while the dialog is open.
    pick: Option<String>,
}

impl SwitchBranch {
    /// Returns `false` when the dialog should close. `busy`: an operation is running, so nothing can be checked out.
    pub fn show(&mut self, ui: &mut egui::Ui, snap: Option<&RepoSnapshot>, busy: bool, actions: &mut Vec<Action>) -> bool {
        let Some(snap) = snap else { return false };
        let on = snap.head_branch.as_deref().map(|name| tf!("You are on '{name}'.", name));
        dialog::head(ui, icons::GIT_BRANCH, t("Switch branch"), on.as_deref());
        // Taken before the text box, which would move its cursor with them.
        let (down, up) = ui.input_mut(|i| (i.count_and_consume_key(Modifiers::NONE, Key::ArrowDown), i.count_and_consume_key(Modifiers::NONE, Key::ArrowUp)));
        let filter = ui.add(TextEdit::singleline(&mut self.filter).hint_text(t("Filter by name")).desired_width(f32::INFINITY));
        filter.request_focus();
        ui.add_space(4.0);

        let found = matching(snap, &self.filter);
        let picked = found.iter().position(|b| Some(b.full_ref()) == self.pick);
        // Typing chooses the first match, so that Enter never takes an earlier choice.
        let mut row = if filter.changed() { 0 } else { picked.unwrap_or(0) };
        let mut moved = filter.changed();
        if down != up {
            row = (row + down).saturating_sub(up).min(found.len().saturating_sub(1));
            moved = true;
        }
        self.pick = found.get(row).map(|b| b.full_ref());

        let mut open = false;
        // Always the same height: the centered dialog would move under the pointer while typing.
        ui.allocate_ui(egui::vec2(ui.available_width(), LIST_H), |ui| {
            ui.set_min_height(LIST_H);
            ui.spacing_mut().item_spacing.y = 0.0;
            if found.is_empty() {
                let empty = if self.filter.trim().is_empty() { t("There is no other branch.") } else { t("No matches") };
                ui.label(RichText::new(empty).color(theme::c().text_dim));
            }
            ScrollArea::vertical().id_salt("switch_branch").max_height(LIST_H).auto_shrink([false, true]).show_rows(ui, ROW_H, found.len(), |ui, range| {
                if moved {
                    arrow_keys::keep_in_view(ui, row, range.start, ROW_H);
                }
                for i in range {
                    let r = branch_row(ui, snap, found[i], i == row);
                    if r.clicked() {
                        self.pick = Some(found[i].full_ref());
                    }
                    open |= r.double_clicked();
                }
            });
        });

        let pick = found.iter().copied().find(|b| Some(b.full_ref()) == self.pick);
        let elsewhere = pick.is_some_and(|b| b.remote.is_none() && snap.worktree_of(&b.name).is_some());
        let note = match pick {
            _ if busy => t("Wait for the running git operation to finish."),
            Some(b) if b.remote.is_some() => t("A local branch that tracks it is created and checked out."),
            Some(_) if elsewhere => t("Another worktree is on this branch; it opens in a tab of its own."),
            _ => "",
        };
        ui.add_space(6.0);
        ui.scope(|ui| {
            ui.set_min_height(NOTE_H);
            ui.label(RichText::new(note).size(12.5).color(theme::c().text_dim));
        });
        let ok = !busy && pick.is_some_and(|b| !b.is_head);
        let label = if elsewhere { t("Open in a tab") } else { t("Checkout") };
        let foot = dialog::foot(ui, &[(label, Kind::Primary, ok)], true);
        if let Foot::Cancel = foot {
            return false;
        }
        if ok && (open || matches!(foot, Foot::Pick(_)))
            && let Some(b) = pick
        {
            // A branch another worktree holds is opened there by `Op::Checkout` itself.
            actions.push(Action::Op(if b.remote.is_some() { Op::CheckoutRemote(b.name.clone()) } else { Op::Checkout(b.name.clone()) }));
            return false;
        }
        true
    }
}

fn branch_row(ui: &mut egui::Ui, snap: &RepoSnapshot, b: &Branch, picked: bool) -> egui::Response {
    let c = theme::c();
    let mut row = Row::new(&b.name, ROW_SIZE);
    row.height = ROW_H;
    row.icon = if b.remote.is_some() { icons::CLOUD } else { icons::GIT_BRANCH };
    if picked {
        (row.bg, row.text_color) = (Some(c.row_selected), c.selected_text);
    }
    if b.is_head {
        row.right.push((t("current").into(), c.text_dim));
    } else if b.remote.is_none() && snap.worktree_of(&b.name).is_some() {
        row.right.push((icons::TREE_STRUCTURE.into(), c.text_dim));
    }
    row.show(ui)
}

/// The branches whose name contains every word of `filter`, best match first. A remote branch is listed only while
/// there is no local one of that name: git would refuse to create it again. The checked-out branch is listed only when
/// it is searched for.
fn matching<'a>(snap: &'a RepoSnapshot, filter: &str) -> Vec<&'a Branch> {
    let filter = filter.trim().to_lowercase();
    let words: Vec<&str> = filter.split_whitespace().collect();
    let local: HashSet<&str> = snap.branches.iter().filter(|b| b.remote.is_none()).map(|b| b.name.as_str()).collect();
    let mut found: Vec<_> = snap
        .branches
        .iter()
        .filter_map(|b| {
            // `origin/x` → `x`.
            let short = match b.remote {
                Some(_) => sidebar::remote_of(snap.remotes.iter().map(|(n, _)| n.as_str()), b).map_or(b.name.as_str(), |(_, name)| name),
                None => &b.name,
            };
            let name = b.name.to_lowercase();
            let hidden = if b.remote.is_some() { local.contains(short) } else { b.is_head && words.is_empty() };
            if hidden || !words.iter().all(|w| name.contains(w)) {
                return None;
            }
            let short = short.to_lowercase();
            let rank = match () {
                _ if short == filter || name == filter => 0,
                _ if short.split('/').any(|part| part.starts_with(&filter)) || short.starts_with(&filter) => 1,
                _ => 2,
            };
            let used = snap.recent_branches.iter().position(|r| b.remote.is_none() && *r == b.name).unwrap_or(usize::MAX);
            Some(((rank, b.is_head, b.remote.is_some(), used, name), b))
        })
        .collect();
    found.sort_by(|a, b| a.0.cmp(&b.0));
    found.into_iter().map(|(_, b)| b).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui_kittest::{kittest::Queryable, Harness};
    use gc_git::GitEnv;

    #[test]
    fn recent_branches_come_first_and_better_matches_before_them() {
        let dir = std::env::temp_dir().join(format!("gc-switch-branch-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let env = GitEnv { identity: Some(("t".into(), "t@example.com".into())), ..GitEnv::default() };
        gc_git::init_repo(&dir, &env).unwrap();
        let git = |args: &[&str]| {
            let mut cmd = env.command(&dir, false);
            cmd.args(args);
            let out = gc_git::run(cmd, None).unwrap();
            assert!(out.ok, "{args:?}: {}", out.stderr);
        };
        git(&["commit", "-q", "--allow-empty", "-m", "a"]);
        git(&["branch", "-M", "main"]);
        for branch in ["alpha", "dev", "feature/dev-tools", "feature/ödeme(1)", "zeta"] {
            git(&["branch", branch]);
        }
        // A remote whose name has a slash.
        for remote in ["origin", "team/fork"] {
            git(&["remote", "add", remote, "nowhere"]);
        }
        for name in ["origin/dev", "origin/only-there", "team/fork/zeta", "team/fork/theirs"] {
            git(&["update-ref", &format!("refs/remotes/{name}"), "HEAD"]);
        }
        for branch in ["dev", "zeta", "feature/dev-tools", "main"] {
            git(&["switch", "-q", branch]);
        }
        let snap = gc_git::load(&dir, 10).unwrap();
        let _ = std::fs::remove_dir_all(&dir);
        let names = |filter: &str| matching(&snap, filter).into_iter().map(|b| b.name.as_str()).collect::<Vec<_>>();

        // Without the current branch, and without remote branches that already exist here.
        assert_eq!(names(""), ["feature/dev-tools", "zeta", "dev", "alpha", "feature/ödeme(1)", "origin/only-there", "team/fork/theirs"]);
        assert_eq!(names(" DEV "), ["dev", "feature/dev-tools"], "the exact name first, though the other was used later");
        assert_eq!(names("tools feat"), ["feature/dev-tools"], "words in any order");
        assert_eq!(names("ÖDEME("), ["feature/ödeme(1)"]);
        assert_eq!(names("only-there"), ["origin/only-there"]);
        assert_eq!(names("team/"), ["team/fork/theirs"]);
        assert_eq!(names("main"), ["main"]);
        assert!(names("nothing").is_empty());

        // While something else runs, Enter waits and the dialog says why.
        let mut d = SwitchBranch::default();
        let mut h = Harness::builder().with_size(egui::vec2(520.0, 700.0)).allow_missing_glyphs().build_ui(move |ui| {
            let mut actions = Vec::new();
            assert!(d.show(ui, Some(&snap), true, &mut actions) && actions.is_empty());
        });
        h.key_press(Key::Enter);
        h.run_steps(3);
        assert!(h.query_by_label_contains("Wait for the running git operation").is_some());
    }
}
