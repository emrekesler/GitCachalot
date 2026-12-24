//! The "Lost commits" dialog: commits that no branch, tag or stash holds any more, and a way to
//! bring them back with a new branch.

use eframe::egui::{self, pos2, vec2, FontId, RichText, Sense, TextWrapMode, WidgetText};
use gc_git::{short, Changes, LostCommit, Oid, RepoSnapshot};

use crate::app::{Action, Dialog};
use crate::dialog::{self, Foot, Kind};
use crate::i18n::t;
use crate::theme::{self, icons};
use crate::{panel, tf};

const ROW_H: f32 = 42.0;
const LIST_H: f32 = 210.0;
const FILES_H: f32 = 112.0;
const FILE_ROW_H: f32 = 18.0;

#[derive(Default)]
pub struct LostCommits {
    /// `None` while searching.
    pub list: Option<Result<Vec<LostCommit>, String>>,
    pub selected: Option<Oid>,
    /// Files changed by the selected entry; `None` while loading.
    pub changes: Option<Result<Changes, String>>,
    show_replaced: bool,
}

/// Returns `false` when the dialog should close.
pub fn show(ui: &mut egui::Ui, st: &mut LostCommits, snap: Option<&RepoSnapshot>, actions: &mut Vec<Action>) -> bool {
    let sub = t("Commits that no branch, tag or stash holds any more, for example after a reset, an amend or a deleted branch. Git deletes them for good after a while, usually about 30 days.");
    dialog::head(ui, icons::CLOCK_COUNTER_CLOCKWISE, t("Lost commits"), Some(sub));
    let list = match &st.list {
        Some(Ok(list)) => list,
        Some(Err(e)) => {
            dialog::warning(ui, e);
            return !matches!(dialog::foot(ui, &[], false), Foot::Cancel);
        }
        None => {
            ui.horizontal(|ui| {
                ui.spinner();
                ui.label(t("Loading…"));
            });
            return !matches!(dialog::foot(ui, &[], false), Foot::Cancel);
        }
    };
    if list.is_empty() {
        ui.label(t("Nothing found. Dropped stashes and changes that were never committed can't be listed here."));
        return !matches!(dialog::foot(ui, &[], false), Foot::Cancel);
    }

    let replaced = list.iter().filter(|l| l.replaced).count();
    let rows: Vec<&LostCommit> = list.iter().filter(|l| st.show_replaced || !l.replaced).collect();
    let mut clicked = None;
    if rows.is_empty() {
        ui.label(t("No lost work found, only older versions of commits that are still in the history."));
    } else {
        egui::ScrollArea::vertical().id_salt("lost_list").max_height(LIST_H).auto_shrink([false, true]).show_rows(ui, ROW_H, rows.len(), |ui, range| {
            for l in &rows[range] {
                if row(ui, l, st.selected == Some(l.tip.id)) {
                    clicked = Some(*l);
                }
            }
        });
    }
    if let Some(l) = clicked.filter(|l| st.selected != Some(l.tip.id)) {
        (st.selected, st.changes) = (Some(l.tip.id), None);
        actions.push(Action::LoadLostChanges { base: l.base, tip: l.tip.id });
    }
    let selected = rows.iter().find(|l| st.selected == Some(l.tip.id)).copied();
    if replaced > 0 {
        ui.add_space(4.0);
        ui.checkbox(&mut st.show_replaced, tf!("Show older versions of commits that are still in the history ({n})", n = replaced));
    }
    if !rows.is_empty() {
        ui.add_space(6.0);
        ui.separator();
        // Always the same height, so the list doesn't move under the pointer.
        ui.allocate_ui(vec2(ui.available_width(), FILES_H), |ui| {
            ui.set_min_height(FILES_H);
            files(ui, selected, st.changes.as_ref());
        });
    }

    match dialog::foot(ui, &[(t("Create branch here…"), Kind::Primary, selected.is_some())], false) {
        Foot::Pick(_) => {
            if let Some(l) = selected {
                let taken: Vec<&str> = snap.iter().flat_map(|s| &s.branches).filter(|b| b.remote.is_none()).map(|b| b.name.as_str()).collect();
                actions.push(Action::Dialog(Dialog::CreateBranch {
                    at: l.tip.id.to_string(),
                    at_label: format!("{} {}", short(l.tip.id), l.tip.summary),
                    name: branch_name(&taken, l),
                    checkout: false,
                }));
            }
            false
        }
        Foot::Cancel => false,
        Foot::None => true,
    }
}

fn row(ui: &mut egui::Ui, l: &LostCommit, selected: bool) -> bool {
    let (rect, resp) = ui.allocate_exact_size(vec2(ui.available_width(), ROW_H), Sense::click());
    crate::rows::name(&resp, &l.tip.summary);
    let c = theme::c();
    if selected || resp.hovered() {
        ui.painter().rect_filled(rect.shrink2(vec2(0.0, 1.0)), 4.0, if selected { c.row_selected } else { c.row_hover });
    }
    let line = |text: String, size: f32, color, x: f32, right: f32, y: f32| {
        let text = WidgetText::from(RichText::new(text).color(color));
        let galley = text.into_galley(ui, Some(TextWrapMode::Truncate), (right - x).max(0.0), FontId::proportional(size));
        let width = galley.size().x;
        ui.painter().galley(pos2(x, y - galley.size().y / 2.0), galley, color);
        width
    };
    let (left, right) = (rect.left() + 8.0, rect.right() - 8.0);
    let (title, dim) = if selected { (c.selected_text, c.selected_text) } else { (c.text, c.text_dim) };
    line(l.tip.summary.clone(), 13.5, title, left, right, rect.top() + 13.0);
    let mut about = vec![theme::fmt_time(l.seen)];
    if l.count > 1 {
        about.push(tf!("{n} lost commits", n = l.count));
    }
    about.push(short(l.tip.id));
    about.extend(l.branch.clone());
    about.push(l.tip.author.clone());
    line(about.join("  ·  "), 11.5, dim, left, right, rect.top() + 30.0);
    resp.on_hover_text(&l.tip.summary).clicked()
}

fn files(ui: &mut egui::Ui, selected: Option<&LostCommit>, changes: Option<&Result<Changes, String>>) {
    let dim = |text: String| RichText::new(text).size(12.5).color(theme::c().text_dim);
    if selected.is_none() {
        ui.label(dim(t("Select a commit to see the files it changes.").into()));
        return;
    }
    let changes = match changes {
        Some(Ok(changes)) => changes,
        Some(Err(e)) => return dialog::warning(ui, e),
        None => {
            ui.spinner();
            return;
        }
    };
    ui.label(dim(format!("{}   +{}  −{}", tf!("Changed files: {n}", n = changes.files.len()), changes.additions, changes.deletions)));
    // Otherwise a row is as high as a button, and the list scrolls to the wrong place.
    ui.spacing_mut().interact_size.y = FILE_ROW_H;
    egui::ScrollArea::vertical().id_salt(("lost_files", selected.map(|l| l.tip.id))).max_height(FILES_H - 24.0).auto_shrink([false, true]).show_rows(ui, FILE_ROW_H, changes.files.len(), |ui, range| {
        for f in &changes.files[range] {
            let row = ui.horizontal(|ui| {
                let (icon, color) = panel::change_icon(f.change);
                ui.label(RichText::new(icon).size(12.5).color(color));
                ui.add(egui::Label::new(RichText::new(&f.path).size(12.5)).truncate());
            });
            debug_assert!(row.response.rect.height() <= FILE_ROW_H, "{}", row.response.rect.height());
        }
    });
}

/// The branch the work was on if that name is free again, else a new name made from the commit.
fn branch_name(taken: &[&str], l: &LostCommit) -> String {
    let free = |name: &str| {
        // Branches are files on disk: `Fix` is `fix` on Windows and macOS, and `a` and `a/b` can't both exist.
        let name = name.to_lowercase();
        taken.iter().map(|b| b.to_lowercase()).all(|b| b != name && !b.starts_with(&format!("{name}/")) && !name.starts_with(&format!("{b}/")))
    };
    match &l.branch {
        Some(b) if gc_git::valid_branch_name(b) && free(b) => b.clone(),
        _ => format!("recovered-{}", short(l.tip.id)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gc_git::{Change, Commit, FileChange};

    fn lost(n: u8, branch: Option<&str>, replaced: bool) -> LostCommit {
        let id = Oid::from_str(&format!("{n:02x}").repeat(20)).unwrap();
        let tip = Commit { id, parents: vec![], summary: format!("commit {n} {}", "long ".repeat(60)), author: "a".into(), email: "e".into(), time: 0 };
        LostCommit { tip, count: 2, base: None, branch: branch.map(str::to_owned), seen: 0, replaced }
    }

    #[test]
    fn suggests_the_old_branch_name_only_while_it_is_free() {
        let name = |taken: &[&str], branch| branch_name(taken, &lost(0xab, branch, false));
        assert_eq!(name(&["main"], Some("fix/a")), "fix/a");
        for taken in ["fix/a", "Fix/A", "fix", "fix/a/b"] {
            assert_eq!(name(&["main", taken], Some("fix/a")), "recovered-abababa", "{taken}");
        }
        assert_eq!(name(&["fix/ab"], Some("fix/a")), "fix/a");
        assert_eq!(name(&[], None), "recovered-abababa");
    }

    /// Draws the dialog, clicking at `at` if given; returns its height, whether it stays open and its actions.
    fn frame(ctx: &egui::Context, st: &mut LostCommits, at: Option<egui::Pos2>) -> (f32, bool, Vec<Action>) {
        let (mut height, mut open, mut actions) = (0.0, true, Vec::new());
        let button = |pressed| at.map(|pos| egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed, modifiers: Default::default() });
        let moved = at.map(egui::Event::PointerMoved);
        for events in [vec![], moved.into_iter().chain(button(true)).collect(), button(false).into_iter().collect()] {
            let input = egui::RawInput { screen_rect: Some(egui::Rect::from_min_size(pos2(0.0, 0.0), vec2(520.0, 600.0))), events, ..Default::default() };
            ctx.run_ui(input, |ui| height = ui.scope(|ui| open &= show(ui, st, None, &mut actions)).response.rect.height())
                .drop_without_applying_deltas();
        }
        (height, open, actions)
    }

    #[test]
    fn selecting_a_commit_offers_a_branch_there() {
        let ctx = egui::Context::default();
        let mut st = LostCommits { list: Some(Ok(vec![lost(1, None, true), lost(2, Some("topic"), false)])), ..Default::default() };
        let (height, open, actions) = frame(&ctx, &mut st, None);
        assert!(open && actions.is_empty());

        // The old version is hidden, so the first row is the lost work.
        let mut hit = None;
        for y in (60..300).step_by(10) {
            let (.., actions) = frame(&ctx, &mut st, Some(pos2(100.0, y as f32)));
            if let [Action::LoadLostChanges { base: None, tip }] = actions[..] {
                hit = Some(tip);
                break;
            }
        }
        assert_eq!(hit, Some(lost(2, None, false).tip.id));
        assert!(st.selected == hit && st.changes.is_none());
        let files = (0..500).map(|i| FileChange { path: format!("{i}/{}", "x".repeat(200)), change: Change::Added }).collect();
        for changes in [None, Some(Err("no".to_owned())), Some(Ok(Changes { files, additions: 1, deletions: 2 }))] {
            st.changes = changes;
            assert_eq!(frame(&ctx, &mut st, None).0, height, "the list must not move when files appear");
        }

        let (_, open, actions) = frame(&ctx, &mut st, Some(pos2(460.0, height - 15.0)));
        let [Action::Dialog(Dialog::CreateBranch { at, name, checkout: false, .. })] = &actions[..] else { panic!("no branch dialog") };
        assert!(!open && *at == hit.unwrap().to_string() && name == "topic");
    }
}
