//! Left panel: LOCAL / REMOTE / STASHES as separate sections (like in GitKraken), with the branches in a tree of
//! folders.

use std::collections::BTreeMap;

use eframe::egui::{self, vec2, RichText, ScrollArea, Stroke, TextEdit};
use gc_git::{Branch, Oid, Op, RefKind, RepoOp, RepoSnapshot};

use crate::app::{branch_dnd, Action, Dialog, DragBranch, DragSection, TabUi, TAGS_SECTION};
use crate::compare;
use crate::patch;
use crate::remote_status::Failing;
use crate::reset_upstream;
use crate::rows::Row;
use crate::tag_details::TagDetails;
use crate::theme::{self, icons};
use crate::merge_preview::MergePreview;
use crate::github::{self, PullRequest};
use crate::i18n::t;
use crate::tf;
use crate::upstream::UpstreamDialog;

/// The repository data passed to the tree functions.
struct Cx<'a> {
    snap: &'a RepoSnapshot,
    prs: &'a [PullRequest],
    /// Set while the last fetch of a remote failed.
    fetch_error: Option<Failing<'a>>,
}

impl Cx<'_> {
    /// Open PR for a branch (local: the same name; remote: the same after the prefix). A fork's branch says nothing
    /// about ours of the same name, unless ours is pushed to that fork.
    fn pr_for(&self, b: &Branch) -> Option<&PullRequest> {
        match &b.remote {
            Some(remote) if crate::hosting::primary(self.snap)?.0 != *remote => None,
            Some(remote) => self.prs.iter().find(|p| !p.fork && p.head == remote_leaf(&b.name, remote)),
            None => self.prs.iter().find(|p| p.local_branch() == b.name || (p.fork && p.head == b.name && self.pushed_to_fork(b, p))),
        }
    }

    fn pushed_to_fork(&self, b: &Branch, pr: &PullRequest) -> bool {
        let (Some(up), Some(fork)) = (&b.upstream, &pr.head_repo) else { return false };
        self.snap.remotes.iter().any(|(name, url)| {
            up.strip_prefix(name.as_str()).and_then(|s| s.strip_prefix('/')) == Some(pr.head.as_str())
                && crate::hosting::parse(url).is_some_and(|(_, owner, repo)| format!("{owner}/{repo}").eq_ignore_ascii_case(fork))
        })
    }
}

const SIZE: f32 = 13.0;

#[allow(clippy::too_many_arguments)]
pub fn show(ui: &mut egui::Ui, snap: &RepoSnapshot, prs: &[PullRequest], prs_error: Option<&str>, fetch_error: Option<Failing>, selected: Option<Oid>, st: &mut TabUi, actions: &mut Vec<Action>) {
    let cx = Cx { snap, prs, fetch_error };
    ui.spacing_mut().item_spacing = vec2(0.0, 0.0);
    let f = st.filter.to_lowercase();
    let filtering = !f.is_empty();
    let visible = |b: &&Branch| !filtering || b.name.to_lowercase().contains(&f);
    let mut tags = sorted_tags(snap);
    let total = snap.branches.len() + tags.len();
    tags.retain(|(name, _)| !filtering || name.to_lowercase().contains(&f));
    let matched = snap.branches.iter().filter(visible).count() + tags.len();

    // Top strip; blue while a filter is on, like GitKraken: "Filtering matches/total" + Clear filter.
    // Orange while in focus: "In focus: 1/197" + Show all branches.
    let focusing = !snap.focused_refs.is_empty();
    let fill = match (filtering, focusing) {
        (true, _) => theme::c().accent.gamma_multiply(0.45),
        (_, true) => theme::c().orange.gamma_multiply(0.45),
        _ => theme::c().panel,
    };
    egui::Frame::NONE.fill(fill).inner_margin(egui::Margin { left: 8, right: 8, top: 8, bottom: 8 }).show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.horizontal(|ui| {
            if filtering {
                ui.label(RichText::new(tf!("Filtering {matched}/{total}", matched, total)).size(13.0).color(theme::c().text_strong));
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui.add(egui::Button::new(RichText::new(t("Clear filter")).size(13.0)).frame(false)).clicked() {
                        st.filter.clear();
                    }
                });
            } else if focusing {
                ui.label(RichText::new(tf!("In focus: {n}/{total}", n = snap.focused_refs.len(), total = snap.branches.len())).size(13.0).color(theme::c().text_strong));
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui.add(egui::Button::new(RichText::new(t("Show all branches")).size(13.0)).frame(false)).clicked() {
                        actions.push(Action::FocusBranch(None));
                    }
                });
            } else {
                ui.label(RichText::new(tf!("Viewing {n}", n = snap.commits.len())).size(12.0).color(theme::c().text_dim));
            }
        });
        ui.add_space(6.0);
        ui.horizontal(|ui| {
            let hint = format!("{}  {}", icons::MAGNIFYING_GLASS, tf!("Filter ({shortcut})", shortcut = theme::FIND_SHORTCUT));
            let w = ui.available_width();
            let edit = ui.add(TextEdit::singleline(&mut st.filter).hint_text(hint).desired_width(w));
            if std::mem::take(&mut st.focus_filter) {
                edit.request_focus();
            }
            // × at the right inside the box (only while there is text).
            if !st.filter.is_empty() {
                let x_rect = egui::Rect::from_center_size(edit.rect.right_center() - vec2(12.0, 0.0), vec2(18.0, 18.0));
                let x = ui.interact(x_rect, edit.id.with("clear"), egui::Sense::click()).on_hover_cursor(egui::CursorIcon::PointingHand);
                let color = if x.hovered() { theme::c().text_strong } else { theme::c().text_dim };
                ui.painter().text(x_rect.center(), egui::Align2::CENTER_CENTER, icons::X, egui::FontId::proportional(12.0), color);
                if x.clicked() {
                    st.filter.clear();
                }
            }
            // egui itself takes the focus from the box in the frame where Escape is pressed.
            if ui.input(|i| i.key_pressed(egui::Key::Escape)) && edit.lost_focus() {
                st.filter.clear();
            }
        });
    });

    let locals: Vec<&Branch> = snap.branches.iter().filter(|b| b.remote.is_none()).filter(visible).collect();
    let mut remotes: BTreeMap<&str, Vec<&Branch>> = BTreeMap::new();
    for b in snap.branches.iter().filter(visible) {
        if let Some(r) = &b.remote {
            remotes.entry(r).or_default().push(b);
        }
    }
    // A remote with no branches yet (just added, not fetched) still needs its row.
    if !filtering {
        for (name, _) in &snap.remotes {
            remotes.entry(name).or_default();
        }
    }
    let remote_count: usize = remotes.values().map(Vec::len).sum();

    // The default order; the user can change it by dragging the headers. Open sections share the space, and what
    // is left over comes after the last open one (so the closed headers after it stack at the bottom).
    let sections = [
        (Sec::Local, "sec:local", icons::LAPTOP, t("LOCAL"), locals.len()),
        (Sec::Remote, "sec:remote", icons::CLOUD, t("REMOTE"), remote_count),
        (Sec::Worktree, "sec:worktree", icons::TREE_STRUCTURE, t("WORKTREES"), snap.worktrees.len()),
        (Sec::Stash, "sec:stash", icons::TRAY, t("STASHES"), snap.stashes.len()),
        (Sec::Pr, "sec:pr", icons::GIT_PULL_REQUEST, t("PULL REQUESTS"), prs.len()),
        (Sec::Tag, TAGS_SECTION, icons::TAG, t("TAGS"), tags.len()),
    ];
    let order = section_order(&st.section_order, &sections.map(|s| s.1));
    // Only repositories that use worktrees get the section.
    let mut sections: Vec<_> = sections.into_iter().filter(|s| !matches!(s.0, Sec::Worktree) || s.4 > 0).collect();
    sections.sort_by_key(|s| order.iter().position(|k| *k == s.1));
    // Read before the rows below are drawn: a branch row under the pointer clears any payload on release.
    let dragged = egui::DragAndDrop::payload::<DragSection>(ui.ctx());
    // While searching, show the matches in closed sections too, and keep the saved preference.
    let reveal = |sec, count| filtering && count > 0 && matches!(sec, Sec::Local | Sec::Remote | Sec::Tag);
    let open: Vec<usize> = (0..sections.len()).filter(|&i| {
        let (sec, key, _, _, count) = sections[i];
        st.is_open(key) || reveal(sec, count)
    }).collect();
    let body = (ui.available_height() - HEADER_H * sections.len() as f32).max(0.0);
    let last_open = open.last().copied();
    // A manually set height comes first; otherwise as tall as the content (previous frame), but at least SECTION_MIN.
    // The last open section has no handle below it, so a height set while it was higher up is not used.
    let handles = open.len().saturating_sub(1) as f32 * HANDLE_H;
    let wants: Vec<f32> = open
        .iter()
        .map(|&i| {
            let slot = sections[i].0 as usize;
            st.section_user_h[slot].filter(|_| Some(i) != last_open).unwrap_or_else(|| st.section_h[slot].unwrap_or(f32::INFINITY).max(SECTION_MIN))
        })
        .collect();
    let heights = share_height(&wants, (body - handles).max(0.0));
    let mut tops = Vec::with_capacity(sections.len());
    for (i, &(sec, key, icon, title, count)) in sections.iter().enumerate() {
        let warning = fetch_error.filter(|_| matches!(sec, Sec::Remote));
        tops.push(ui.cursor().top());
        let header = section_header(ui, st, key, icon, title, count, reveal(sec, count), warning);
        if header.drag_started_by(egui::PointerButton::Primary) {
            egui::DragAndDrop::set_payload(ui.ctx(), DragSection { key, icon, title });
        }
        if dragged.as_ref().is_some_and(|d| d.key == key) {
            ui.painter().rect_filled(header.rect, 0.0, theme::c().panel.gamma_multiply(0.6));
        }
        if matches!(sec, Sec::Local) {
            header.context_menu(|ui| {
                update_branches_item(ui, snap, actions);
                cleanup_item(ui, snap, actions);
                lost_commits_item(ui, actions);
                patch::open_item(ui, actions);
            });
        }
        if let Some(n) = open.iter().position(|&o| o == i) {
            let h = heights[n];
            let area = ScrollArea::vertical().id_salt(key).min_scrolled_height(h).max_height(h).auto_shrink([false, false]);
            let nothing = match sec {
                Sec::Local | Sec::Remote if filtering => t("No matches"),
                Sec::Local => t("No branches yet"),
                Sec::Stash => t("No stashes"),
                Sec::Tag if filtering => t("No matches"),
                Sec::Tag => t("No tags"),
                // The others say it themselves or always have a row.
                _ => "",
            };
            let out = area.show(ui, |ui| match sec {
                _ if count == 0 && !nothing.is_empty() => note(ui, nothing),
                Sec::Local => branch_tree(ui, st, "local", locals.iter().map(|b| (b.name.as_str(), *b)), 0, filtering, &cx, actions),
                Sec::Remote => remote_tree(ui, st, &remotes, filtering, &cx, actions),
                Sec::Worktree => worktree_list(ui, snap, actions),
                Sec::Stash => stash_list(ui, snap, selected, actions),
                Sec::Pr => pr_list(ui, &cx, prs_error, actions),
                Sec::Tag => tag_list(ui, snap, &tags, selected, actions),
            });
            st.section_h[sec as usize] = Some(out.content_size.y);
            // Draggable separator between this and the next open section.
            if n + 1 < open.len() {
                let (rect, resp) = ui.allocate_exact_size(vec2(ui.available_width(), HANDLE_H), egui::Sense::drag());
                let resp = resp.on_hover_cursor(egui::CursorIcon::ResizeVertical);
                let color = if resp.hovered() || resp.dragged() { theme::c().accent } else { theme::c().border };
                ui.painter().rect_filled(rect.shrink2(vec2(0.0, 2.0)), 0.0, color);
                if resp.dragged() {
                    st.section_user_h[sec as usize] = Some((h + resp.drag_delta().y).max(SECTION_MIN));
                }
            }
        }
        if Some(i) == last_open {
            let after = (sections.len() - 1 - i) as f32 * HEADER_H;
            ui.add_space((ui.available_height() - after).max(0.0));
        }
    }

    // With every section closed there is empty space below this; a drop there goes to the end too.
    let bottom = ui.cursor().top();
    if let Some(drag) = dragged
        && let Some(from) = sections.iter().position(|s| s.1 == drag.key)
        && let Some(pos) = ui.ctx().pointer_latest_pos()
        && ui.max_rect().contains(pos)
        && let Some(to) = drop_slot(&tops, bottom, from, pos.y)
    {
        let y = tops.get(to).copied().unwrap_or(bottom - 2.0);
        ui.painter().hline(ui.max_rect().x_range(), y, Stroke::new(3.0, theme::c().accent));
        if ui.input(|i| i.pointer.primary_released()) {
            st.section_order = moved_section(&order, drag.key, sections.get(to).map(|s| s.1));
        }
    }
}

/// All section keys in the user's order. A key the saved order doesn't have (a section added in a
/// later version) follows the section it follows by default; unknown and repeated keys are ignored.
fn section_order(saved: &[String], default: &[&'static str]) -> Vec<&'static str> {
    let mut order: Vec<&'static str> = Vec::with_capacity(default.len());
    for key in saved.iter().filter_map(|s| default.iter().find(|k| *k == s)) {
        if !order.contains(key) {
            order.push(key);
        }
    }
    for (i, key) in default.iter().enumerate() {
        if !order.contains(key) {
            let at = i.checked_sub(1).and_then(|p| order.iter().position(|k| *k == default[p])).map_or(0, |p| p + 1);
            order.insert(at, key);
        }
    }
    order
}

/// Index of the section a dragged one would land before (`tops.len()`: at the end), given the top of
/// every section on screen and where the last one ends. `None` above the sections or where nothing would change.
fn drop_slot(tops: &[f32], bottom: f32, from: usize, y: f32) -> Option<usize> {
    if y < *tops.first()? {
        return None;
    }
    let ends = tops.iter().skip(1).copied().chain([bottom]);
    let to = tops.iter().zip(ends).filter(|(top, end)| (*top + end) / 2.0 < y).count();
    (to != from && to != from + 1).then_some(to)
}

/// `order` with `key` moved right before `before`, or to the end.
fn moved_section(order: &[&str], key: &str, before: Option<&str>) -> Vec<String> {
    let mut out: Vec<String> = order.iter().filter(|k| **k != key).map(|k| (*k).to_owned()).collect();
    let at = before.and_then(|b| out.iter().position(|k| k == b)).unwrap_or(out.len());
    out.insert(at, key.to_owned());
    out
}

/// A dim line in a section, in place of its rows; long text wraps.
fn note(ui: &mut egui::Ui, text: &str) {
    egui::Frame::NONE.inner_margin(egui::Margin { left: 8, right: 8, top: 4, bottom: 4 }).show(ui, |ui| {
        ui.add(egui::Label::new(RichText::new(text).size(12.0).color(theme::c().text_dim)).wrap());
    });
}

#[derive(Clone, Copy)]
enum Sec {
    Local,
    Remote,
    Stash,
    Pr,
    Tag,
    Worktree,
}

const HEADER_H: f32 = 30.0;
const HANDLE_H: f32 = 6.0;
const SECTION_MIN: f32 = 140.0;

/// Water filling: a section with little content gets what it needs, the remaining space is split equally among the
/// others.
fn share_height(wants: &[f32], avail: f32) -> Vec<f32> {
    let mut order: Vec<usize> = (0..wants.len()).collect();
    order.sort_by(|&a, &b| wants[a].total_cmp(&wants[b]));
    let (mut out, mut left) = (vec![0.0; wants.len()], avail);
    for (k, &i) in order.iter().enumerate() {
        let h = wants[i].min(left / (wants.len() - k) as f32);
        out[i] = h;
        left -= h;
    }
    out
}

fn remote_tree(
    ui: &mut egui::Ui,
    st: &mut TabUi,
    remotes: &BTreeMap<&str, Vec<&Branch>>,
    filtering: bool,
    cx: &Cx,
    actions: &mut Vec<Action>,
) {
    let snap = cx.snap;
    for (remote, list) in remotes {
        let key = format!("rem:{remote}");
        let open = filtering || st.is_open(&key);
        let is_github = snap.remotes.iter().any(|(n, u)| n == remote && github::parse_github(u).is_some());
        let mut row = Row::new(remote, SIZE);
        row.caret = Some(open);
        row.tip = false;
        row.icon = if is_github { icons::GITHUB_LOGO } else { icons::CLOUD };
        // With the note below folded away, the row itself says it.
        if !open && cx.fetch_error.is_some_and(|f| f.has(remote)) {
            row.right.push((t("not updating").into(), theme::c().orange));
        }
        let r = row.show(ui);
        if r.clicked() && !filtering {
            st.toggle(&key);
        }
        if let Some((_, url)) = snap.remotes.iter().find(|(n, _)| n == remote) {
            r.on_hover_text(url).context_menu(|ui| remote_menu(ui, snap, remote, url, actions));
        }
        if open {
            if let Some(f) = cx.fetch_error.filter(|_| !filtering) {
                f.note(ui, remote, actions);
            }
            let children = list.iter().map(|b| (remote_leaf(&b.name, remote), *b));
            branch_tree(ui, st, &key, children, 1, filtering, cx, actions);
        }
    }
    if !filtering {
        let mut row = Row::new(t("Add remote…"), SIZE);
        row.icon = icons::PLUS;
        row.text_color = theme::c().text_dim;
        if row.show(ui).clicked() {
            let name = if snap.remotes.iter().any(|(n, _)| n == "origin") { "" } else { "origin" };
            actions.push(Action::Dialog(Dialog::Remote { edit: None, name: name.into(), url: String::new() }));
        }
    }
}

fn remote_menu(ui: &mut egui::Ui, snap: &RepoSnapshot, name: &str, url: &str, actions: &mut Vec<Action>) {
    if ui.button(tf!("Fetch {remote}", remote = name)).clicked() {
        actions.push(Action::Op(Op::FetchRemote(name.to_owned())));
        ui.close();
    }
    if ui.button(t("Copy URL")).clicked() {
        actions.push(Action::Copy(url.to_owned()));
        ui.close();
    }
    ui.separator();
    if ui.button(t("Edit…")).clicked() {
        let edit = Some((name.to_owned(), url.to_owned()));
        actions.push(Action::Dialog(Dialog::Remote { edit, name: name.to_owned(), url: url.to_owned() }));
        ui.close();
    }
    if ui.button(t("Remove…")).clicked() {
        // If this fails the dialog would claim nothing is affected, so it isn't opened.
        actions.push(match gc_git::remote_usage(&snap.workdir, name) {
            Ok(usage) => Action::Dialog(Dialog::ConfirmRemoveRemote { name: name.to_owned(), url: url.to_owned(), usage }),
            Err(e) => Action::Failed(format!("{}\n{}", tf!("{op} failed", op = tf!("Remove remote: {name}", name)), e.message())),
        });
        ui.close();
    }
}

/// Every checkout of the repository; double-click opens one in its own tab.
fn worktree_list(ui: &mut egui::Ui, snap: &RepoSnapshot, actions: &mut Vec<Action>) {
    for w in &snap.worktrees {
        let name = w.folder_name();
        let mut row = Row::new(&name, SIZE);
        row.tip = false;
        row.icon = if w.locked { icons::LOCK } else { icons::FOLDER };
        if w.current {
            row.bg = Some(theme::c().checked_out);
            row.checked = true;
            row.text_color = theme::c().text_strong;
        }
        let at = w.branch.clone().or_else(|| w.head.map(gc_git::short)).unwrap_or_default();
        if w.missing {
            row.text_color = theme::c().text_disabled;
            row.right.push((t("missing").into(), theme::c().orange));
        } else {
            row.right.push((at.clone(), theme::c().text_dim));
        }
        let r = row.show(ui).on_hover_text(format!("{}\n{at}", w.path.display()));
        if r.clicked()
            && let Some(head) = w.head
        {
            actions.push(Action::Reveal(head));
        }
        let can_open = !w.current && !w.missing;
        if r.double_clicked() && can_open {
            actions.push(Action::OpenWorktree(w.path.clone()));
        }
        r.context_menu(|ui| {
            let mut item = |ui: &mut egui::Ui, text: &str, a: Action| {
                if ui.button(text).clicked() {
                    actions.push(a);
                    ui.close();
                }
            };
            if can_open {
                item(ui, t("Open in a tab"), Action::OpenWorktree(w.path.clone()));
            }
            if !w.missing {
                item(ui, t("Open folder"), Action::OpenUrl(w.path.to_string_lossy().into_owned()));
            }
            item(ui, t("Copy path"), Action::Copy(w.path.to_string_lossy().into_owned()));
            // git refuses to remove the main worktree and locked ones; the open one stays too.
            if !w.main && !w.current && !w.locked {
                ui.separator();
                if ui.button(t("Remove…")).clicked() {
                    let removal = gc_git::worktree_removal(&snap.workdir, w);
                    actions.push(Action::Dialog(Dialog::ConfirmRemoveWorktree { worktree: w.clone(), removal }));
                    ui.close();
                }
            }
        });
    }
}

fn stash_list(ui: &mut egui::Ui, snap: &RepoSnapshot, selected: Option<Oid>, actions: &mut Vec<Action>) {
    for s in &snap.stashes {
        let mut row = Row::new(&s.message, SIZE);
        row.icon = icons::TRAY;
        row.right.push((format!("#{}", s.index), theme::c().text_disabled));
        if selected == Some(s.id) {
            row.bg = Some(theme::c().row_selected);
            row.text_color = theme::c().selected_text;
        }
        let r = row.show(ui);
        if r.clicked() {
            actions.push(Action::Select(s.id));
        }
        r.context_menu(|ui| {
            for (label, op) in [(t("Apply"), Op::StashApply(s.index, s.id)), (t("Pop"), Op::StashPop(s.index, s.id))] {
                if ui.button(label).clicked() {
                    actions.push(Action::Op(op));
                    ui.close();
                }
            }
            if ui.button(t("Create branch from stash…")).clicked() {
                actions.push(Action::Dialog(Dialog::StashBranch { index: s.index, id: s.id, current: s.message.clone(), name: String::new() }));
                ui.close();
            }
            if ui.button(t("Rename…")).clicked() {
                let name = gc_git::stash_name(&s.message).to_owned();
                actions.push(Action::Dialog(Dialog::RenameStash { index: s.index, id: s.id, current: s.message.clone(), name }));
                ui.close();
            }
            if ui.button(t("Delete…")).clicked() {
                actions.push(Action::Dialog(Dialog::ConfirmDropStash(s.index, s.id)));
                ui.close();
            }
        });
    }
}

/// Tag names and their commits: in graph order (newest first), those on commits that aren't loaded at the end.
fn sorted_tags(snap: &RepoSnapshot) -> Vec<(&str, Oid)> {
    let mut tags: Vec<(&str, Oid)> = snap
        .refs
        .iter()
        .flat_map(|(id, labels)| labels.iter().filter(|l| l.kind == RefKind::Tag).map(|l| (l.name.as_str(), *id)))
        .collect();
    let row = |id: &Oid| snap.index_of.get(id).copied().unwrap_or(usize::MAX);
    tags.sort_by(|a, b| row(&a.1).cmp(&row(&b.1)).then_with(|| b.0.cmp(a.0)));
    tags
}

fn tag_list(ui: &mut egui::Ui, snap: &RepoSnapshot, tags: &[(&str, Oid)], selected: Option<Oid>, actions: &mut Vec<Action>) {
    for &(name, target) in tags {
        let mut row = Row::new(name, SIZE);
        row.icon = icons::TAG;
        if selected == Some(target) {
            row.bg = Some(theme::c().row_selected);
            row.text_color = theme::c().selected_text;
        }
        let r = row.show(ui);
        if r.clicked() {
            actions.push(Action::Reveal(target));
        }
        r.context_menu(|ui| tag_menu(ui, snap, name, target, actions));
    }
}

/// Right-click menu of a tag (shared by the left panel and the graph).
pub fn tag_menu(ui: &mut egui::Ui, snap: &RepoSnapshot, name: &str, target: Oid, actions: &mut Vec<Action>) {
    if ui.button(t("Tag details…")).clicked() {
        actions.push(Action::Dialog(Dialog::TagDetails(TagDetails::new(snap, name))));
        ui.close();
    }
    let remote = crate::hosting::primary(snap).map(|(remote, _)| remote.clone());
    let mut item = |ui: &mut egui::Ui, text: String, a: Action| {
        if ui.button(text).clicked() {
            actions.push(a);
            ui.close();
        }
    };
    item(ui, t("Copy tag name").into(), Action::Copy(name.to_owned()));
    ui.separator();
    item(ui, t("Checkout (detached HEAD)").into(), Action::Op(Op::CheckoutDetached(target)));
    item(ui, t("Compare with current files").into(), compare::with_files(target, name.to_owned()));
    if let Some(remote) = &remote {
        let op = Op::PushTag { remote: remote.clone(), name: name.to_owned() };
        item(ui, tf!("Push tag to {remote}", remote), Action::Op(op));
    }
    ui.separator();
    if ui.button(t("Delete…")).clicked() {
        let orphaned = gc_git::tag_only_count(&snap.workdir, name).ok();
        let dialog = Dialog::ConfirmDeleteTag { name: name.to_owned(), orphaned, remote, on_remote: false };
        actions.push(Action::Dialog(dialog));
        ui.close();
    }
}

#[allow(clippy::too_many_arguments)]
fn section_header(ui: &mut egui::Ui, st: &mut TabUi, key: &str, icon: &str, title: &str, count: usize, filtering: bool, warning: Option<Failing>) -> egui::Response {
    let top = ui.cursor().top();
    // Full-width band: top-level folders share the header's indent and would look like sections.
    let band = egui::Rect::from_x_y_ranges(ui.max_rect().x_range(), top..=top + HEADER_H);
    ui.painter().rect_filled(band, 0.0, theme::c().panel_hi);
    ui.painter().hline(ui.max_rect().x_range(), top, Stroke::new(1.0, theme::c().border));
    let count = if filtering { format!("{} {count}", icons::FUNNEL) } else { count.to_string() };
    let mut row = Row::new(title, 12.5);
    row.height = HEADER_H;
    row.caret = Some(filtering || st.is_open(key));
    row.icon = icon;
    row.text_color = theme::c().text_strong;
    row.sense = egui::Sense::click_and_drag();
    row.right.push((count, theme::c().text_dim));
    if warning.is_some() {
        row.after.push((t("not updating").into(), theme::c().orange));
    }
    let mut r = row.show(ui);
    if let Some(failing) = warning {
        r = r.on_hover_text(failing.summary());
    }
    if r.clicked() && !filtering {
        st.toggle(key);
    }
    r
}

/// Only offered if a branch other than the checked-out one follows a remote branch.
pub fn update_branches_item(ui: &mut egui::Ui, snap: &RepoSnapshot, actions: &mut Vec<Action>) {
    if snap.remotes.is_empty() || !snap.branches.iter().any(|b| b.remote.is_none() && !b.is_head && b.upstream.is_some()) {
        return;
    }
    let button = ui
        .add_enabled(snap.op == RepoOp::None, egui::Button::new(t("Update all other branches")))
        .on_hover_text(t("Fetches, then fast-forwards every local branch that is only behind. The checked-out branch and your files stay as they are."))
        .on_disabled_hover_text(t("Resolve the conflicts or finish the operation in progress first."));
    if button.clicked() {
        actions.push(Action::Op(Op::UpdateBranches));
        ui.close();
    }
}

fn cleanup_item(ui: &mut egui::Ui, snap: &RepoSnapshot, actions: &mut Vec<Action>) {
    if ui.button(t("Clean up branches…")).clicked() {
        let list = gc_git::stale_branches(&snap.workdir).map_err(|e| e.message().to_owned());
        let items = list.map(|l| l.into_iter().map(|b| (b.clone(), b.suggested)).collect());
        actions.push(Action::Dialog(Dialog::CleanupBranches(items)));
        ui.close();
    }
}

fn lost_commits_item(ui: &mut egui::Ui, actions: &mut Vec<Action>) {
    if ui.button(t("Find lost commits…")).clicked() {
        actions.push(Action::FindLostCommits);
        ui.close();
    }
}

enum Entry<'a> {
    Branch(&'a str, &'a Branch),
    Dir(&'a str, Vec<(&'a str, &'a Branch)>),
}

fn remote_leaf<'a>(name: &'a str, remote: &str) -> &'a str {
    name.strip_prefix(remote).and_then(|s| s.strip_prefix('/')).unwrap_or(name)
}

/// Split the name for display only. Git operations always use the original Branch.
fn entries<'a>(list: impl Iterator<Item = (&'a str, &'a Branch)>) -> Vec<Entry<'a>> {
    let mut dirs: BTreeMap<&str, Vec<(&str, &Branch)>> = BTreeMap::new();
    let mut entries = Vec::new();
    for (name, b) in list {
        match name.split_once('/') {
            Some((dir, rest)) => dirs.entry(dir).or_default().push((rest, b)),
            None => entries.push(Entry::Branch(name, b)),
        }
    }
    entries.extend(dirs.into_iter().map(|(d, items)| Entry::Dir(d, items)));
    entries.sort_by_key(|e| match e {
        Entry::Branch(n, _) | Entry::Dir(n, _) => n.to_lowercase(),
    });
    entries
}

#[allow(clippy::too_many_arguments)]
fn branch_tree<'a>(
    ui: &mut egui::Ui,
    st: &mut TabUi,
    key: &str,
    list: impl Iterator<Item = (&'a str, &'a Branch)>,
    depth: usize,
    filtering: bool,
    cx: &Cx,
    actions: &mut Vec<Action>,
) {
    for e in entries(list) {
        match e {
            Entry::Branch(name, b) => branch_row(ui, name, b, depth, cx, actions),
            Entry::Dir(dir, items) => {
                let dkey = format!("{key}/{dir}");
                let open = filtering || st.is_open(&dkey);
                let mut row = Row::new(dir, SIZE);
                row.depth = depth;
                row.caret = Some(open);
                row.icon = if open { icons::FOLDER_OPEN } else { icons::FOLDER };
                row.icon_color = theme::c().accent;
                row.right.push((items.len().to_string(), theme::c().text_dim));
                let r = row.show(ui);
                if r.clicked() && !filtering {
                    st.toggle(&dkey);
                }
                // Local folder: the branches in it (except the checked-out one) are deleted with a single
                // confirmation.
                let local: Vec<&Branch> = items.iter().map(|(_, b)| *b).filter(|b| b.remote.is_none() && !b.is_head && cx.snap.worktree_of(&b.name).is_none()).collect();
                if !local.is_empty() {
                    r.context_menu(|ui| {
                        if ui.button(format!("{} {}", icons::TRASH, tf!("Delete the {n} branches in this folder…", n = local.len()))).clicked() {
                            actions.push(delete_dialog(cx.snap, &local));
                            ui.close();
                        }
                    });
                }
                if open {
                    branch_tree(ui, st, &dkey, items.into_iter(), depth + 1, filtering, cx, actions);
                }
            }
        }
    }
}

fn branch_row(ui: &mut egui::Ui, name: &str, b: &Branch, depth: usize, cx: &Cx, actions: &mut Vec<Action>) {
    let snap = cx.snap;
    let mut row = Row::new(name, SIZE);
    row.depth = depth;
    row.icon = icons::GIT_BRANCH;
    if b.is_head && b.remote.is_none() {
        row.bg = Some(theme::c().checked_out);
        row.checked = true;
        row.text_color = theme::c().text_strong;
        row.icon_color = theme::c().text;
    }
    if snap.focused_refs.contains(&b.full_ref()) {
        row.bg = Some(theme::c().orange.gamma_multiply(0.4));
        row.text_color = theme::c().text_strong;
        row.right.push((icons::EYE.into(), theme::c().orange));
    } else if !snap.focused_refs.is_empty() {
        row.text_color = theme::c().text_disabled;
    }
    if b.remote.is_none() && snap.worktree_of(&b.name).is_some() {
        row.right.push((icons::TREE_STRUCTURE.into(), theme::c().text_dim));
    }
    let pr = cx.pr_for(b);
    if let Some(pr) = pr {
        row.right.push((format!("{} #{}", icons::GIT_PULL_REQUEST, pr.number), theme::c().accent));
    }
    if b.ahead > 0 {
        row.right.push((format!("{}{}", icons::ARROW_UP, b.ahead), theme::c().outgoing));
    }
    if b.behind > 0 {
        row.right.push((format!("{}{}", icons::ARROW_DOWN, b.behind), theme::c().incoming));
    }
    row.sense = egui::Sense::click_and_drag();
    let r = row.show(ui);
    if r.clicked() {
        actions.push(Action::Reveal(b.target));
    }
    branch_dnd(ui, &r, &DragBranch { name: b.name.clone(), remote: b.remote.is_some() }, true, actions);
    if r.double_clicked() && !b.is_head {
        actions.push(Action::Op(match &b.remote {
            Some(_) => Op::CheckoutRemote(b.name.clone()),
            None => Op::Checkout(b.name.clone()),
        }));
    }
    r.context_menu(|ui| branch_menu(ui, snap, b, actions));
}

/// Open PRs: a click shows the branch in the graph, a double-click opens the PR in the browser.
fn pr_list(ui: &mut egui::Ui, cx: &Cx, error: Option<&str>, actions: &mut Vec<Action>) {
    if let Some(e) = error {
        note(ui, &tf!("Couldn't load pull requests: {e}", e = t(e)));
        return;
    }
    if cx.prs.is_empty() {
        note(ui, t("No open pull requests"));
        return;
    }
    for pr in cx.prs {
        // The local branch first, otherwise the remote one.
        let branch = cx
            .snap
            .branches
            .iter()
            .filter(|b| cx.pr_for(b).is_some_and(|p| p.number == pr.number))
            .min_by_key(|b| b.remote.is_some());
        let text = format!("#{} {}", pr.number, pr.title);
        let mut row = Row::new(&text, SIZE);
        row.tip = false;
        row.icon = icons::GIT_PULL_REQUEST;
        row.icon_color = if pr.draft { theme::c().text_dim } else { theme::c().green };
        let r = row.show(ui);
        let draft = if pr.draft { format!(" ({})", t("draft")) } else { String::new() };
        let from = match &pr.head_repo {
            Some(repo) if pr.fork => format!("{repo}: {}", pr.head),
            _ => pr.head.clone(),
        };
        let r = r.on_hover_text(format!("{from} → {}{draft}\n@{}\n{}", pr.base, pr.author, t("Double-click to open in browser")));
        if r.clicked()
            && let Some(b) = branch
        {
            actions.push(Action::Reveal(b.target));
        }
        if r.double_clicked() {
            actions.push(Action::OpenUrl(pr.url.clone()));
        }
        r.context_menu(|ui| {
            if ui.button(t("Open in browser")).clicked() {
                actions.push(Action::OpenUrl(pr.url.clone()));
                ui.close();
            }
            if branch.is_some_and(|b| b.is_head) {
                return;
            }
            let (name, op) = match branch {
                Some(b) if b.remote.is_some() => (pr.head.clone(), Some(Op::CheckoutRemote(b.name.clone()))),
                Some(b) if !pr.fork || b.name == pr.head => (b.name.clone(), Some(Op::Checkout(b.name.clone()))),
                // Not here yet, or a fork's pull request that may have new commits since.
                _ => (pr.local_branch(), crate::hosting::checkout_pr(cx.snap, pr)),
            };
            let button = ui.add_enabled(op.is_some(), egui::Button::new(tf!("Checkout {branch}", branch = name)));
            if button.on_disabled_hover_text(t("The repository this pull request comes from no longer exists.")).clicked() {
                actions.extend(op.map(Action::Op));
                ui.close();
            }
        });
    }
}

/// Right-click menu of a branch (shared by the left panel and the ref labels in the graph).
pub fn branch_menu(ui: &mut egui::Ui, snap: &RepoSnapshot, b: &Branch, actions: &mut Vec<Action>) {
    let cur = snap.head_branch.as_deref().unwrap_or("HEAD");
    let name = &b.name;
    let mut item = |ui: &mut egui::Ui, text: String, a: Action| {
        if ui.button(text).clicked() {
            actions.push(a);
            ui.close();
        }
    };
    // The most used ones at the top; for a remote branch without the remote's name (`origin/x` → `x`).
    let plain = match &b.remote {
        Some(r) => name.strip_prefix(&format!("{r}/")).unwrap_or(name),
        None => name,
    };
    item(ui, t("Copy branch name").into(), Action::Copy(plain.to_owned()));
    if let Some(base) = compare::counterpart(snap, b) {
        item(ui, tf!("Compare with '{name}'", name = base.label()), Action::Compare { base, tip: compare::Side::of(b) });
    }
    ui.separator();
    let is_local = b.remote.is_none();
    let elsewhere = snap.worktree_of(name).filter(|_| is_local);
    if !b.is_head {
        match elsewhere {
            Some(w) => item(ui, tf!("Open worktree '{name}'", name = w.folder_name()), Action::OpenWorktree(w.path.clone())),
            None => {
                let checkout = if is_local { Op::Checkout(name.clone()) } else { Op::CheckoutRemote(name.clone()) };
                item(ui, t("Checkout").into(), Action::Op(checkout));
            }
        }
        if is_local {
            let (pull, push) = sync_actions(snap.remotes.iter().map(|(n, _)| n.as_str()), b);
            // Git doesn't move a branch that another worktree has checked out.
            if pull && elsewhere.is_none() {
                item(ui, tf!("Pull '{name}' (fast-forward)", name), Action::Op(Op::UpdateBranch(name.clone())));
            }
            if push {
                item(ui, tf!("Push '{name}'", name), Action::Op(Op::PushBranch(name.clone())));
            }
        }
        item(ui, tf!("Merge '{name}' into '{cur}'", name, cur), Action::Op(Op::Merge(name.clone())));
        if snap.head_id.is_some() {
            let preview = MergePreview::new(name.clone(), !is_local);
            item(ui, tf!("Preview merge into '{cur}'…", cur), Action::Dialog(Dialog::MergePreview(preview)));
        }
        item(ui, tf!("Fast-forward '{cur}' to '{name}'", cur, name), Action::Op(Op::FastForward(name.clone())));
        if snap.head_branch.is_some() && snap.head_id.is_some() {
            item(ui, tf!("Squash merge '{name}' into '{cur}'…", name, cur), Action::StartSquashMerge { name: name.clone(), remote: !is_local });
        }
        item(ui, tf!("Rebase '{cur}' onto '{name}'", cur, name), Action::Op(Op::Rebase(name.clone())));
        item(ui, tf!("Interactive rebase '{cur}' onto '{name}'…", cur, name), Action::StartInteractive(name.clone()));
    } else {
        item(ui, t("Push").into(), Action::PushCurrent);
        item(ui, t("Pull").into(), Action::Op(Op::Pull { rebase: false }));
    }
    // A branch that is already checked out somewhere (or only exists on a remote) needs a new branch.
    let must_create = !is_local || b.is_head || elsewhere.is_some();
    let worktree = Dialog::AddWorktree {
        from: format!("refs/{}/{name}", if is_local { "heads" } else { "remotes" }),
        branch: name.clone(),
        must_create,
        create: must_create,
        name: if is_local { String::new() } else { plain.to_owned() },
        folder: None,
    };
    item(ui, t("Create worktree…").into(), Action::Dialog(worktree));
    if is_local && crate::hosting::repository(snap).is_some() {
        ui.separator();
        let pr = Dialog::CreatePr {
            head: name.clone(),
            base: snap.default_branch.clone().unwrap_or_else(|| "main".into()),
            title: name.clone(),
            body: String::new(),
            sending: false,
        };
        item(ui, t("Create pull request…").into(), Action::Dialog(pr));
    }
    ui.separator();
    let full = b.full_ref();
    let label = if snap.focused_refs.contains(&full) { t("Remove from focus") } else { t("Focus") };
    item(ui, label.into(), Action::FocusBranch(Some(full)));
    ui.separator();
    if is_local {
        // Asked only if a remote branch of the same name is tracked.
        let upstream = b.upstream.clone().filter(|u| snap.remotes.iter().any(|(r, _)| *u == format!("{r}/{name}")));
        let untrack = upstream.is_some();
        item(ui, t("Rename…").into(), Action::Dialog(Dialog::RenameBranch { from: name.clone(), name: name.clone(), upstream, untrack }));
        if (!snap.remotes.is_empty() || b.upstream.is_some()) && ui.button(t("Set upstream…")).clicked() {
            actions.push(Action::Dialog(Dialog::Upstream(UpstreamDialog::new(snap, name))));
            ui.close();
        }
        reset_upstream::menu_item(ui, snap, b, actions);
    }
    if is_local {
        let delete = ui.add_enabled(!b.is_head && elsewhere.is_none(), egui::Button::new(t("Delete…")));
        let why = if b.is_head { t("You are on this branch; switch to another one to delete it") } else { t("Another worktree is on this branch; remove that worktree first") };
        if delete.on_disabled_hover_text(why).clicked() {
            actions.push(delete_dialog(snap, &[b]));
            ui.close();
        }
    }
    if is_local {
        cleanup_item(ui, snap, actions);
        lost_commits_item(ui, actions);
    }
    if b.is_head {
        patch::open_item(ui, actions);
    }
    if let Some((remote, branch)) = remote_of(snap.remotes.iter().map(|(n, _)| n.as_str()), b)
        && ui.button(tf!("Delete from '{remote}'…", remote)).clicked()
    {
        actions.push(Action::Dialog(Dialog::ConfirmDeleteRemoteBranch {
            name: b.name.clone(),
            remote: remote.to_owned(),
            branch: branch.to_owned(),
            expected: b.target,
            only_here: gc_git::remote_only_count(&snap.workdir, &b.name).ok(),
            tracking: snap.branches.iter().filter(|l| l.upstream.as_ref() == Some(&b.name)).map(|l| l.name.clone()).collect(),
        }));
        ui.close();
    }
}

/// Whether (pull, push) make sense for a local branch that isn't checked out. Pull needs a remote
/// upstream and no commits of its own (only a fast-forward is possible); push needs a remote and, if
/// there is an upstream, one with the same name.
fn sync_actions<'a>(remotes: impl Iterator<Item = &'a str>, b: &Branch) -> (bool, bool) {
    let remotes: Vec<_> = remotes.collect();
    match &b.upstream {
        None => (false, !remotes.is_empty()),
        Some(up) => {
            let names: Vec<_> = remotes.iter().filter_map(|r| up.strip_prefix(r)?.strip_prefix('/')).collect();
            (!names.is_empty() && b.ahead == 0, names.contains(&b.name.as_str()))
        }
    }
}

/// Splits a remote-tracking branch into (remote, branch). A remote's name may contain `/`, so the longest match among
/// the configured remotes is chosen.
pub(crate) fn remote_of<'a>(remotes: impl Iterator<Item = &'a str>, b: &'a Branch) -> Option<(&'a str, &'a str)> {
    b.remote.as_ref()?;
    remotes
        .filter_map(|r| Some((r, b.name.strip_prefix(r)?.strip_prefix('/')?)))
        .max_by_key(|(r, _)| r.len())
}

/// Delete confirmation; the number of commits that would be lost (those on no remote) is computed once, on the click.
fn delete_dialog(snap: &RepoSnapshot, branches: &[&Branch]) -> Action {
    let ids: Vec<_> = branches.iter().map(|b| b.target).collect();
    let unpushed = gc_git::unpushed_count(&snap.workdir, &ids).ok();
    Action::Dialog(Dialog::ConfirmDeleteBranches { names: branches.iter().map(|b| b.name.clone()).collect(), unpushed })
}

#[cfg(test)]
mod tests {
    use super::{entries, remote_leaf, remote_of, share_height, sync_actions, Branch, Entry};

    #[test]
    fn branch_folders_preserve_remote_and_full_name() {
        let branch = |name: &str| Branch {
            name: name.into(), remote: None, target: gc_git::Oid::ZERO_SHA1,
            is_head: false, upstream: None, ahead: 0, behind: 0,
        };
        let names = [branch("fix/cache"), branch("feature/auth/login"), branch("feature/menu"), branch("master")];
        let root = entries(names.iter().map(|b| (b.name.as_str(), b)));
        let [Entry::Dir("feature", feature), Entry::Dir("fix", _), Entry::Branch("master", _)] = &root[..] else { panic!() };
        let children = entries(feature.iter().copied());
        let [Entry::Dir("auth", auth), Entry::Branch("menu", _)] = &children[..] else { panic!() };
        assert_eq!(auth[0].0, "login");
        assert_eq!(auth[0].1.name, "feature/auth/login");
        assert_eq!(remote_leaf("team/origin/feature/auth/login", "team/origin"), "feature/auth/login");
    }

    #[test]
    fn remote_branch_splits_at_the_longest_remote_name() {
        let mut b = Branch {
            name: "team/origin/feature/x".into(), remote: Some("team".into()), target: gc_git::Oid::ZERO_SHA1,
            is_head: false, upstream: None, ahead: 0, behind: 0,
        };
        let remotes = ["team", "team/origin", "tea"];
        assert_eq!(remote_of(remotes.into_iter(), &b), Some(("team/origin", "feature/x")));
        assert_eq!(remote_of(["origin"].into_iter(), &b), None);
        b.remote = None;
        assert_eq!(remote_of(remotes.into_iter(), &b), None);
    }

    #[test]
    fn pull_and_push_are_offered_by_upstream() {
        let mut b = Branch {
            name: "feature/x".into(), remote: None, target: gc_git::Oid::ZERO_SHA1,
            is_head: false, upstream: None, ahead: 0, behind: 0,
        };
        let actions = |b: &Branch| sync_actions(["origin"].into_iter(), b);
        assert_eq!(actions(&b), (false, true));
        assert_eq!(sync_actions(std::iter::empty(), &b), (false, false));
        b.upstream = Some("origin/feature/x".into());
        assert_eq!(actions(&b), (true, true));
        b.ahead = 1;
        assert_eq!(actions(&b), (false, true));
        b.ahead = 0;
        b.upstream = Some("origin/main".into());
        assert_eq!(actions(&b), (true, false));
        // A local upstream has nothing to fetch or push to.
        b.upstream = Some("main".into());
        assert_eq!(actions(&b), (false, false));
    }

    const KEYS: [&str; 4] = ["a", "b", "c", "d"];

    fn order(saved: &[&str]) -> String {
        super::section_order(&saved.iter().map(|s| (*s).to_owned()).collect::<Vec<_>>(), &KEYS).concat()
    }

    #[test]
    fn saved_section_order_is_repaired() {
        assert_eq!(order(&[]), "abcd");
        assert_eq!(order(&["d", "c", "a", "b"]), "dcab");
        assert_eq!(order(&["d", "zz", "d", "b", "a"]), "dbca", "unknown and repeated keys go, a missing one follows its neighbour");
        assert_eq!(order(&["d", "c"]), "abdc");
    }

    #[test]
    fn section_moves_next_to_the_drop_line() {
        use super::{drop_slot, moved_section};
        let moved = |key, before| moved_section(&KEYS, key, before).concat();
        assert_eq!(moved("d", Some("c")), "abdc");
        assert_eq!(moved("a", Some("c")), "bacd");
        assert_eq!(moved("b", None), "acdb");

        // The first section is open and tall, the others are only headers.
        let slot = |from, y| drop_slot(&[100.0, 300.0, 330.0], 360.0, from, y);
        assert_eq!(slot(2, 150.0), Some(0));
        assert_eq!(slot(2, 250.0), Some(1));
        assert_eq!(slot(0, 320.0), Some(2));
        assert_eq!(slot(0, 350.0), Some(3));
        assert_eq!((slot(1, 250.0), slot(1, 320.0)), (None, None), "both edges of the dragged section");
        assert_eq!((slot(2, 90.0), slot(0, 700.0)), (None, Some(3)), "above and below the sections");
    }

    #[test]
    fn small_sections_take_what_they_need() {
        assert_eq!(share_height(&[50.0, f32::INFINITY], 300.0), vec![50.0, 250.0]);
        assert_eq!(share_height(&[f32::INFINITY, f32::INFINITY], 300.0), vec![150.0, 150.0]);
        assert_eq!(share_height(&[500.0, 100.0], 300.0), vec![200.0, 100.0]);
    }

    /// The WORKTREES section exists only with linked worktrees, and drawing it must not disturb the others.
    #[test]
    fn draws_worktree_section_only_when_there_are_worktrees() {
        use eframe::egui;
        use gc_git::{GitEnv, Op};

        let root = std::env::temp_dir().join(format!("gc-worktree-section-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let dir = root.join("repo");
        std::fs::create_dir_all(&dir).unwrap();
        let env = GitEnv { identity: Some(("t".into(), "t@example.com".into())), ..GitEnv::default() };
        gc_git::init_repo(&dir, &env).unwrap();
        let run = |op: Op| gc_git::run_op(&dir, &env, &op).unwrap();
        std::fs::write(dir.join("a"), "a").unwrap();
        run(Op::Commit { message: "a".into(), amend: false, all: true });
        let draw = |snap: &gc_git::RepoSnapshot| {
            let ctx = egui::Context::default();
            let mut st = super::TabUi::default();
            for _ in 0..2 {
                ctx.run_ui(egui::RawInput::default(), |ui| super::show(ui, snap, &[], None, None, None, &mut st, &mut Vec::new()))
                    .drop_without_applying_deltas();
            }
            st.section_h
        };
        assert!(draw(&gc_git::load(&dir, 10).unwrap())[5].is_none());
        run(Op::AddWorktree { path: root.join("other"), branch: "other".into(), new_from: Some("HEAD".into()) });
        let heights = draw(&gc_git::load(&dir, 10).unwrap());
        let _ = std::fs::remove_dir_all(&root);
        assert!(heights[5].is_some_and(|h| h > 0.0) && heights[0].is_some_and(|h| h > 0.0));
    }

    /// Drags the TAGS header, at the bottom of the panel, over the first branch in LOCAL.
    #[test]
    fn dragging_a_header_reorders_the_sections() {
        use eframe::egui::{self, pos2, Event, Modifiers, PointerButton};
        use gc_git::{GitEnv, Op};

        let dir = std::env::temp_dir().join(format!("gc-section-drag-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let env = GitEnv { identity: Some(("t".into(), "t@example.com".into())), ..GitEnv::default() };
        gc_git::init_repo(&dir, &env).unwrap();
        std::fs::write(dir.join("a"), "a").unwrap();
        gc_git::run_op(&dir, &env, &Op::Commit { message: "a".into(), amend: false, all: true }).unwrap();
        let snap = gc_git::load(&dir, 10).unwrap();
        let _ = std::fs::remove_dir_all(&dir);

        let (tags, branch) = (pos2(100.0, 785.0), pos2(100.0, 110.0));
        let button = |button, pos, pressed| Event::PointerButton { pos, button, pressed, modifiers: Modifiers::NONE };
        // Returns the new order and whether TAGS was toggled.
        let run = |with, middle: Vec<Event>| {
            let ctx = egui::Context::default();
            let mut st = super::TabUi::default();
            let mut frames = vec![vec![], vec![Event::PointerMoved(tags)], vec![button(with, tags, true)]];
            frames.extend(middle.into_iter().map(|e| vec![e]));
            frames.push(vec![]);
            for (i, events) in frames.into_iter().enumerate() {
                let input = egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(240.0, 800.0))),
                    time: Some(i as f64 * 0.05),
                    events,
                    ..Default::default()
                };
                ctx.run_ui(input, |ui| super::show(ui, &snap, &[], None, None, None, &mut st, &mut Vec::new())).drop_without_applying_deltas();
            }
            (st.section_order.join(" "), st.is_open(super::TAGS_SECTION))
        };
        let left = PointerButton::Primary;
        let moved = || Event::PointerMoved(branch);
        let escape = Event::Key { key: egui::Key::Escape, physical_key: None, pressed: true, repeat: false, modifiers: Modifiers::NONE };
        let first = "sec:tag sec:local sec:remote sec:worktree sec:stash sec:pr";
        assert_eq!(run(left, vec![moved(), moved(), button(left, branch, false)]), (first.into(), false));
        assert_eq!(run(left, vec![button(left, tags, false)]), (String::new(), true), "a click still opens the section");
        let below = pos2(100.0, 900.0);
        assert_eq!(run(left, vec![moved(), Event::PointerMoved(below), button(left, below, false)]), (String::new(), false));
        assert_eq!(run(left, vec![moved(), moved(), escape, button(left, branch, false)]), (String::new(), false));
        let outside = pos2(500.0, 110.0);
        assert_eq!(run(left, vec![moved(), Event::PointerMoved(outside), button(left, outside, false)]), (String::new(), false));
        let right = PointerButton::Secondary;
        assert_eq!(run(right, vec![moved(), moved(), button(right, branch, false)]), (String::new(), false));
    }

    /// Drawing without a window: the left panel is drawn without problems with TAGS closed and open, and the newest
    /// commit comes first.
    #[test]
    fn draws_tag_section() {
        use eframe::egui;
        use gc_git::{GitEnv, Op};

        let dir = std::env::temp_dir().join(format!("gc-tag-section-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let env = GitEnv { identity: Some(("t".into(), "t@example.com".into())), ..GitEnv::default() };
        gc_git::init_repo(&dir, &env).unwrap();
        let run = |op: Op| gc_git::run_op(&dir, &env, &op).unwrap();
        for (file, tag) in [("a", "v1"), ("b", "v2")] {
            std::fs::write(dir.join(file), file).unwrap();
            run(Op::Commit { message: file.into(), amend: false, all: true });
            let head = gc_git::load(&dir, 10).unwrap().head_id.unwrap();
            run(Op::CreateTag { name: tag.into(), at: head, message: None });
        }
        let snap = gc_git::load(&dir, 10).unwrap();
        let _ = std::fs::remove_dir_all(&dir);
        let names: Vec<_> = super::sorted_tags(&snap).into_iter().map(|(name, _)| name).collect();
        assert_eq!(names, ["v2", "v1"]);

        let mut status = crate::remote_status::RemoteStatus::default();
        status.record(&["origin".into()], Some("offline"), 0);
        let remotes = [("origin".to_owned(), String::new())];
        let ctx = egui::Context::default();
        let mut st = super::TabUi::default();
        assert!(!st.is_open(super::TAGS_SECTION), "varsayılan kapalı");
        for open in [false, true] {
            if open {
                st.toggle(super::TAGS_SECTION);
            }
            assert_eq!(st.is_open(super::TAGS_SECTION), open);
            for _ in 0..2 {
                ctx.run_ui(egui::RawInput::default(), |ui| super::show(ui, &snap, &[], None, status.failing(&remotes), None, &mut st, &mut Vec::new()))
                    .drop_without_applying_deltas();
            }
        }
        assert!(st.section_h[4].is_some_and(|h| h > 0.0), "açık bölüm çizildi");

        // The filter shortcut puts the cursor in the box, so typing filters.
        st.focus_filter = true;
        for events in [vec![], vec![egui::Event::Text("v1".into())]] {
            ctx.run_ui(egui::RawInput { events, ..Default::default() }, |ui| super::show(ui, &snap, &[], None, None, None, &mut st, &mut Vec::new()))
                .drop_without_applying_deltas();
        }
        assert_eq!((st.filter.as_str(), st.focus_filter), ("v1", false));
    }
}

#[test]
fn a_pull_request_belongs_to_the_right_branch() {
    let dir = std::env::temp_dir().join(format!("gc-pr-badge-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let env = gc_git::GitEnv { identity: Some(("t".into(), "t@example.com".into())), ..Default::default() };
    gc_git::init_repo(&dir, &env).unwrap();
    let git = |args: &[&str]| {
        let mut cmd = env.command(&dir, false);
        cmd.args(args);
        let out = gc_git::run(cmd, None).unwrap();
        assert!(out.ok, "{args:?}: {}", out.stderr);
    };
    git(&["commit", "-q", "--allow-empty", "-m", "one"]);
    git(&["branch", "-M", "main"]);
    git(&["remote", "add", "origin", "git@github.com:acme/web.git"]);
    git(&["remote", "add", "me", "git@github.com:Octo/web.git"]);
    for name in ["fix", "topic", "pr/8"] {
        git(&["branch", name]);
    }
    for name in ["origin/main", "origin/topic", "me/fix"] {
        git(&["update-ref", &format!("refs/remotes/{name}"), "HEAD"]);
    }
    git(&["branch", "-q", "--set-upstream-to=me/fix", "fix"]);
    let pr = |number, head: &str, fork: bool| PullRequest {
        number,
        title: String::new(),
        head: head.into(),
        base: "main".into(),
        author: String::new(),
        draft: false,
        url: String::new(),
        fork,
        head_repo: Some(if fork { "octo/web" } else { "acme/web" }.into()),
    };
    // A fork's `main` and `topic` aren't ours; `fix` is, because it is pushed to that fork.
    let prs = [pr(8, "main", true), pr(9, "topic", true), pr(10, "topic", false), pr(11, "fix", true)];
    let snap = gc_git::load(&dir, 10).unwrap();
    let cx = Cx { snap: &snap, prs: &prs, fetch_error: None };
    let found: Vec<_> = snap.branches.iter().filter_map(|b| Some((b.name.as_str(), cx.pr_for(b)?.number))).collect();
    assert_eq!(found, [("fix", 11), ("origin/topic", 10), ("pr/8", 8), ("topic", 10)]);
    let _ = std::fs::remove_dir_all(&dir);
}
