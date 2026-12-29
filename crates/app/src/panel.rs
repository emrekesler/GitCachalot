//! Right panel: stage/commit when WIP is selected, details and the file tree when a commit is selected.
//! GitKraken's measurements: message in a 16 px framed box, file rows 14.5 px, folders that open and close.

use std::collections::BTreeMap;
use std::hash::{DefaultHasher, Hash, Hasher};

use eframe::egui::{self, vec2, Align, Button, Color32, Frame, Layout, Margin, Rect, RichText, Stroke, TextEdit};
use gc_git::{ignore_patterns, short, Change, Commit, CommitDetails, DiffSource, FileChange, Op, RepoSnapshot};

use crate::app::{Action, Dialog, RepoTab, TabUi};
use crate::arrow_keys::FileRows;
use crate::avatar::{self, Avatars};
use crate::file_picks::FilePicks;
use crate::profile::Profile;
use crate::rows::{name, Row};
use crate::i18n::t;
use crate::tf;
use crate::untrack;
use crate::theme::{self, icons};

// All source files sit directly in src/; the translation test reads only that folder.
#[path = "co_author.rs"]
pub mod co_author;
#[path = "message_reuse.rs"]
pub mod message_reuse;

const SIZE: f32 = 14.5;
/// Commits from the commit box.
const COMMIT_SHORTCUT: &str = if cfg!(target_os = "macos") { "⌘Enter" } else { "Ctrl+Enter" };

pub fn show(ui: &mut egui::Ui, tab: &mut RepoTab, snap: &RepoSnapshot, profile: &Profile, avatars: &mut Avatars, actions: &mut Vec<Action>) {
    let open = tab.diff.as_ref().map(|d| (d.source, d.path.clone()));
    tab.ui.picks.update(ui, tab.ui.file_rows.rows(), &open);
    tab.ui.file_rows.clear();
    // A filter typed for one list must not quietly hide files of the next one.
    let list = list_key(tab);
    if tab.ui.file_filter_list != list {
        tab.ui.file_filter_list = list;
        tab.ui.file_filter.clear();
        tab.ui.picks.clear();
    }
    if let Some(c) = &tab.compare {
        crate::compare::show(ui, &mut tab.ui, c, avatars, open, actions);
        return;
    }
    if tab.multi.len() > 1 {
        multi(ui, &mut tab.ui, snap, &tab.multi, tab.multi_changes.as_ref().map(|(_, c)| &**c), avatars, open, actions);
        return;
    }
    match tab.selected {
        Some(id) if id.is_zero() => wip(ui, &mut tab.ui, snap, open, profile, avatars, actions),
        Some(id) => match &tab.details {
            Some(d) if d.id == id => {
                // The message can be edited if the history can be rewritten (HEAD or a commit in the linear history).
                let editable = crate::graph_view::reword_op(snap, id, String::new()).is_some();
                commit(ui, &mut tab.ui, d, editable, snap, avatars, open, actions)
            }
            _ => {
                ui.add_space(20.0);
                ui.vertical_centered(|ui| ui.spinner());
            }
        },
        None => {}
    }
}

/// Tells the file lists apart. A comparison and the uncommitted changes stay the same list when their files change.
fn list_key(tab: &RepoTab) -> u64 {
    let mut h = DefaultHasher::new();
    let compared = tab.compare.as_ref().map(|c| (c.base.label(), c.tip.label()));
    let ids = if tab.multi.len() > 1 { &tab.multi[..] } else { tab.selected.as_slice() };
    (compared, ids.iter().map(|id| id.as_bytes()).collect::<Vec<_>>()).hash(&mut h);
    h.finish()
}

/// Whether a file is among those searched for: part of its path, in upper or lower case, with either kind of slash.
fn file_filter(typed: &str) -> impl Fn(&FileChange) -> bool + use<> {
    let part = typed.trim().to_lowercase();
    let slashes = part.replace('\\', "/");
    move |f| {
        if part.is_empty() {
            return true;
        }
        let path = f.path.to_lowercase();
        path.contains(&part) || path.contains(&slashes)
    }
}

/// The box that filters the changed files by name; there is nothing to look for in a single file.
fn filter_box(ui: &mut egui::Ui, st: &mut TabUi, lists: &[&[FileChange]]) {
    let total: usize = lists.iter().map(|l| l.len()).sum();
    if total < 2 && st.file_filter.is_empty() {
        return;
    }
    let hint = format!("{}  {}", icons::MAGNIFYING_GLASS, t("Filter files"));
    let mut clear = false;
    ui.horizontal(|ui| {
        // From the right, so that the box gets exactly what the count and the button leave: anything wider than the
        // panel would push its edge outwards for good.
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            ui.add_space(8.0);
            if !st.file_filter.is_empty() {
                let matches = file_filter(&st.file_filter);
                let n = lists.iter().flat_map(|l| l.iter()).filter(|f| matches(f)).count();
                ui.label(RichText::new(format!("{n}/{total}")).size(13.0).color(theme::c().text_dim));
                let x = ui.add(Button::new(icons::X).frame(false)).on_hover_text(t("Clear filter"));
                name(&x, t("Clear filter"));
                clear = x.clicked();
            }
            // An id of its own: the widgets before it come and go while it is being typed in.
            let edit = TextEdit::singleline(&mut st.file_filter).id_salt("file_filter").hint_text(hint);
            let edit = ui.add(edit.desired_width(ui.available_width() - 8.0));
            // egui itself takes the focus from the box in the frame where Escape is pressed.
            clear |= edit.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Escape));
            if edit.changed() {
                ui.ctx().request_repaint();
            }
        });
    });
    if clear {
        st.file_filter.clear();
    }
    ui.add_space(4.0);
}

pub type Open = Option<(DiffSource, String)>;

fn wip(ui: &mut egui::Ui, st: &mut TabUi, snap: &RepoSnapshot, open: Open, profile: &Profile, avatars: &mut Avatars, actions: &mut Vec<Action>) {
    egui::Panel::bottom("commit_box")
        .resizable(false)
        .frame(Frame::NONE.fill(theme::c().panel).inner_margin(Margin::symmetric(10, 8)))
        .show(ui, |ui| commit_box(ui, st, snap, profile, avatars, actions));

    ui.add_space(8.0);
    ui.vertical_centered(|ui| {
        ui.horizontal(|ui| {
            let n = snap.unstaged.len() + snap.staged.len();
            ui.label(RichText::new(tf!("{n} file changes on", n)).size(14.0));
            if let Some(b) = &snap.head_branch {
                let name = RichText::new(format!(" {b} ")).size(13.0).color(theme::c().text_strong).background_color(theme::c().accent.gamma_multiply(0.5));
                ui.add(egui::Label::new(name).truncate());
            } else {
                ui.label(RichText::new(t("(detached)")).size(13.0).color(theme::c().text_dim));
            }
        });
    });
    ui.add_space(6.0);
    filter_box(ui, st, &[&snap.unstaged, &snap.staged]);
    let filtering = st.filters_files();
    let matches = file_filter(&st.file_filter);

    egui::ScrollArea::vertical().id_salt("wip_files").auto_shrink(false).show(ui, |ui| {
        ui.spacing_mut().item_spacing.y = 0.0;
        toolbar_row(ui, st, &[&snap.unstaged, &snap.staged], |ui| {
            // It would also discard the files the filter hides.
            if !filtering && crate::graph_view::can_discard_all(snap) {
                let trash = Button::new(RichText::new(icons::TRASH).color(theme::c().red)).frame(false);
                let trash = ui.add(trash).on_hover_text(t("Discard all changes…"));
                name(&trash, t("Discard all changes…"));
                if trash.clicked() {
                    actions.push(Action::Dialog(Dialog::DiscardAll { backup: true }));
                }
                // Without it the bin looks like the icon of the button next to it.
                ui.separator();
            }
        });
        let (conflicted, rest) = snap.unstaged.split_at(snap.conflicts());
        for (title, files, key) in [(t("Conflicted Files"), conflicted, "x"), (t("Unstaged Files"), rest, "u"), (t("Staged Files"), &snap.staged[..], "s")] {
            let (conflict, unstaged) = (key == "x", key != "s");
            if conflict && files.is_empty() {
                continue;
            }
            let skey = format!("sec:{key}");
            let open_section = filtering || st.is_open(&skey);
            let shown: Vec<String> = files.iter().filter(|f| filtering && matches(f)).map(|f| f.path.clone()).collect();
            let n = shown.len();
            let title = if filtering { format!("{title} ({n}/{})", files.len()) } else { format!("{title} ({})", files.len()) };
            let source = if unstaged { DiffSource::WorkTree } else { DiffSource::Index };
            let picked: Vec<&FileChange> = st.picks.among(source, files).into_iter().filter(|f| matches(f)).collect();
            // With several files picked the button is about those, with a filter on about the files it shows.
            let (label, op) = match key {
                _ if picked.len() > 1 => stage_picked(&picked, unstaged),
                "x" if filtering => (tf!("Mark {n} resolved", n), Op::Stage(shown)),
                "u" if filtering => (tf!("Stage {n} files", n), Op::Stage(shown)),
                _ if filtering => (tf!("Unstage {n} files", n), Op::Unstage(shown)),
                "x" => (t("Mark All Resolved").to_owned(), Op::Stage(files.iter().map(|f| f.path.clone()).collect())),
                "u" => (t("Stage All Changes").to_owned(), Op::StageAll),
                _ => (t("Unstage All").to_owned(), Op::UnstageAll),
            };
            let text = (if filtering { n } else { files.len() } > 0)
                .then(|| ui.painter().layout_no_wrap(label.clone(), egui::FontId::proportional(13.0), theme::c().text));
            let width = text.as_ref().map_or(0.0, |text| (text.size().x + 12.0).max(142.0));
            let mut header = Row::new(&title, SIZE);
            header.caret = Some(open_section);
            header.height = 32.0;
            header.reserved = width;
            if conflict {
                (header.icon, header.icon_color, header.text_color) = (icons::WARNING, theme::c().yellow, theme::c().yellow);
            }
            let r = header.show(ui);
            if r.clicked() && !filtering {
                st.toggle(&skey);
            }
            // It would also stash the files the filter hides.
            if key == "s" && !filtering && crate::graph_view::can_stash_staged(snap) {
                r.context_menu(|ui| crate::graph_view::stash_staged_item(ui, actions));
            }
            if let Some(text) = text {
                let btn_rect = Rect::from_min_size(r.rect.right_top() + vec2(-8.0 - width, 4.0), vec2(width, 24.0));
                // A button drawn in a fixed rectangle, outside the layout: an egui button changed size on hover and
                // jumped.
                let btn = ui.interact(btn_rect, r.id.with("all"), egui::Sense::click());
                name(&btn, &label);
                let (fill, border) = match key {
                    "x" => (theme::c().yellow.gamma_multiply(0.25), theme::c().yellow),
                    "u" => (theme::c().green.gamma_multiply(0.35), theme::c().green),
                    _ => (theme::c().panel_hi, theme::c().border),
                };
                let fill = if btn.hovered() { fill.gamma_multiply(1.4) } else { fill };
                let p = ui.painter();
                p.rect(btn_rect, 4.0, fill, Stroke::new(1.0, border), egui::StrokeKind::Inside);
                p.galley(btn_rect.center() - text.size() / 2.0, text, theme::c().text);
                if btn.on_hover_cursor(egui::CursorIcon::PointingHand).clicked() {
                    actions.push(Action::Op(op));
                }
            }
            if open_section {
                let mut rows = std::mem::take(&mut st.file_rows);
                let mut picks = std::mem::take(&mut st.picks);
                let mut row = |ui: &mut egui::Ui, f: &FileChange, name: &str, depth: usize, actions: &mut Vec<Action>| {
                    let selected = open.as_ref().is_some_and(|(s, p)| *s == source && *p == f.path);
                    file_row(ui, f, name, depth, selected, Some(unstaged), source, &mut picks, &picked, &mut rows, actions);
                };
                files_view(ui, files, st, key, 1, Some(unstaged), actions, &mut row);
                picks.list_drawn(ui.ctx(), source, files, rows.rows());
                (st.file_rows, st.picks) = (rows, picks);
            }
            ui.add_space(10.0);
        }
    });
}

/// Path/Tree choice and Expand/Collapse All.
fn toolbar_row(ui: &mut egui::Ui, st: &mut TabUi, lists: &[&[FileChange]], extra: impl FnOnce(&mut egui::Ui)) {
    ui.horizontal(|ui| {
        ui.add_space(8.0);
        extra(ui);
        // Filtering shows every folder open.
        if !st.path_view && !st.filters_files() {
            let any_closed = st.collapsed.iter().any(|k| ["u/", "s/", "c/", "x/"].iter().any(|p| k.starts_with(p)));
            let label = if any_closed { t("Expand All") } else { t("Collapse All") };
            if ui.add(Button::new(RichText::new(label).size(13.0)).frame(false)).clicked() {
                if any_closed {
                    st.collapsed.retain(|k| !["u/", "s/", "c/", "x/"].iter().any(|p| k.starts_with(p)));
                } else {
                    for files in lists {
                        for f in *files {
                            for (i, _) in f.path.match_indices('/') {
                                for prefix in ["u", "s", "c", "x"] {
                                    st.collapsed.insert(format!("{prefix}/{}", &f.path[..i]));
                                }
                            }
                        }
                    }
                }
            }
        }
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            ui.add_space(6.0);
            ui.selectable_value(&mut st.path_view, false, format!("{} {}", icons::TREE_STRUCTURE, t("Tree")));
            ui.selectable_value(&mut st.path_view, true, format!("{} {}", icons::LIST, t("Path")));
        });
    });
    ui.add_space(4.0);
}

/// Whether the commit shortcut was pressed while writing in one of these boxes. Holding the keys down counts once, so
/// that a refused commit isn't tried over and over.
fn commit_shortcut(ui: &egui::Ui, boxes: [&egui::Response; 2]) -> bool {
    // Behind an open dialog a box may still have the focus.
    boxes.iter().any(|r| r.has_focus())
        && ui.memory(|m| m.top_modal_layer().is_none())
        && ui.input(|i| {
            i.events.iter().any(|e| {
                matches!(e, egui::Event::Key { key: egui::Key::Enter, pressed: true, repeat: false, modifiers: m, .. } if m.command && !m.shift && !m.alt)
            })
        })
}

fn commit_box(ui: &mut egui::Ui, st: &mut TabUi, snap: &RepoSnapshot, profile: &Profile, avatars: &mut Avatars, actions: &mut Vec<Action>) {
    let was_amend = st.amend;
    ui.add_enabled_ui(snap.head_id.is_some(), |ui| ui.checkbox(&mut st.amend, RichText::new(t("Amend previous commit")).size(14.0)));
    if st.amend != was_amend {
        if st.amend {
            // The last commit's message comes in; the draft written so far is kept.
            let (s, b) = split_message(&snap.head_message);
            let draft = (std::mem::replace(&mut st.summary, s.to_owned()), std::mem::replace(&mut st.body, b.to_owned()));
            st.pre_amend = Some(draft);
            st.reuse.amend_on(&st.summary, &st.body);
        } else {
            (st.summary, st.body) = st.pre_amend.take().unwrap_or_default();
            st.reuse.amend_off();
        }
    }
    ui.add_space(6.0);
    let (summary, description) = Frame::NONE.fill(theme::c().input).stroke(Stroke::new(1.0, theme::c().border)).corner_radius(4).inner_margin(Margin::same(8)).show(ui, |ui| {
        let summary = ui.horizontal(|ui| {
            let left = 72 - st.summary.chars().count() as i32;
            let summary = ui.add(
                TextEdit::singleline(&mut st.summary)
                    .hint_text(t("Commit summary"))
                    .font(egui::FontId::proportional(16.0))
                    .frame(Frame::NONE)
                    .desired_width(ui.available_width() - 34.0),
            );
            ui.label(RichText::new(left.to_string()).size(15.0).color(if left < 0 { theme::c().red } else { theme::c().text_disabled }));
            summary
        }).inner;
        // Like GitKraken: the description takes a few lines, anything more scrolls inside the box.
        let description = egui::ScrollArea::vertical().id_salt("commit_body").max_height(76.0).show(ui, |ui| {
            ui.add(
                TextEdit::multiline(&mut st.body)
                    .hint_text(t("Description"))
                    .font(egui::FontId::proportional(14.0))
                    .frame(Frame::NONE)
                    .desired_rows(4)
                    .desired_width(f32::INFINITY),
            )
        }).inner;
        (summary, description)
    }).inner;
    ui.add_space(4.0);
    // An amended commit keeps its author.
    let head = snap.head_id.filter(|_| st.amend);
    let author = || match head {
        Some(id) => snap.index_of.get(&id).map(|&i| snap.commits[i].email.clone()).unwrap_or_default(),
        None => co_author::my_email(profile, snap),
    };
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing.x = 16.0;
        co_author::button(ui, &mut st.co_author, &mut st.body, snap, author, avatars);
        message_reuse::button(ui, &mut st.reuse, &mut st.summary, &mut st.body, || co_author::my_email(profile, snap), actions);
    });
    message_reuse::bring_back_button(ui, &mut st.reuse, &mut st.summary, &mut st.body);
    ui.add_space(8.0);

    let staged = snap.staged.len();
    // Like GitKraken: if nothing is staged, the button stages everything and commits; a summary is always required.
    let all = staged == 0 && !st.amend;
    let label = match (st.amend, all) {
        (true, _) => t("Amend previous commit").to_owned(),
        // The files hidden by the filter or not picked are committed too.
        (false, true) if st.filters_files() || !st.picks.is_empty() => tf!("Stage all {n} files and commit", n = snap.unstaged.len()),
        (false, true) => t("Stage Changes to Commit").to_owned(),
        (false, false) => tf!("Commit changes to {staged} files", staged),
    };
    let original = st.amend.then(|| split_message(&snap.head_message).1);
    let message = join_message(&st.summary, &co_author::place(&st.body, original));
    let blocked = if snap.conflicts() > 0 {
        Some(t("Resolve the conflicts first."))
    } else if all && snap.unstaged.is_empty() {
        Some(t("There is nothing to commit."))
    } else if st.summary.trim().is_empty() {
        Some(t("Write a commit summary first."))
    } else {
        None
    };
    let enabled = blocked.is_none();
    let op = Op::Commit { message, amend: st.amend, all };
    let btn = Button::new(RichText::new(format!("{}  {label}", icons::GIT_COMMIT)).size(14.5))
        .fill(theme::c().green.gamma_multiply(if enabled { 0.55 } else { 0.18 }))
        .min_size(vec2(ui.available_width(), 38.0));
    let clicked = ui.add_enabled(enabled, btn).on_hover_text(format!("{label} ({COMMIT_SHORTCUT})")).clicked();
    if clicked || commit_shortcut(ui, [&summary, &description]) {
        match blocked {
            Some(why) => {
                if st.summary.trim().is_empty() {
                    summary.request_focus();
                }
                actions.push(Action::Failed(why.to_owned()));
            }
            None => actions.push(Action::Op(op)),
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn commit(ui: &mut egui::Ui, st: &mut TabUi, d: &CommitDetails, editable: bool, snap: &RepoSnapshot, avatars: &mut Avatars, open: Open, actions: &mut Vec<Action>) {
    ui.add_space(8.0);
    ui.horizontal(|ui| {
        ui.label(RichText::new(format!("{}  {}", icons::GIT_COMMIT, t("Commit"))).font(theme::semibold(13.0)));
        ui.separator();
        ui.label(RichText::new(short(d.id)).monospace().color(theme::c().accent));
        if ui.add(Button::new(icons::COPY).frame(false)).on_hover_text(t("Copy SHA")).clicked() {
            actions.push(Action::Copy(d.id.to_string()));
        }
    });
    ui.separator();
    ui.add_space(6.0);

    let stash = snap.stashes.iter().find(|s| s.id == d.id);
    let (summary, body) = match stash {
        Some(s) => stash_message(&s.message, &d.message),
        None => split_message(&d.message),
    };
    if st.edit_msg.as_ref().is_some_and(|(id, ..)| *id != d.id) {
        st.edit_msg = None;
    }
    if let Some((_, new_summary, new_body)) = &mut st.edit_msg {
        let escape = edit_message(ui, new_summary, new_body);
        co_author::button(ui, &mut st.co_author, new_body, snap, || d.email.clone(), avatars);
        ui.add_space(4.0);
        if crate::graph_view::is_pushed(snap, d.id) {
            ui.label(RichText::new(format!("{}  {}", icons::WARNING, t("This commit is already pushed: after changing it you'll need to force push."))).size(12.5).color(theme::c().yellow));
        }
        let (mut save, mut cancel) = (false, false);
        ui.horizontal(|ui| {
            let w = (ui.available_width() - ui.spacing().item_spacing.x) / 2.0;
            let ok = !new_summary.trim().is_empty();
            let update = Button::new(t("Update message")).fill(theme::c().green.gamma_multiply(0.55)).min_size(vec2(w, 32.0));
            save = ui.add_enabled(ok, update).clicked();
            cancel = ui.add(Button::new(t("Cancel")).min_size(vec2(w, 32.0))).clicked() || escape;
        });
        if save {
            let message = join_message(new_summary, &co_author::place(new_body, Some(split_message(&d.message).1)));
            if let Some(op) = crate::graph_view::reword_op(snap, d.id, message) {
                actions.push(Action::Op(op));
            }
            st.edit_msg = None;
        } else if cancel {
            st.edit_msg = None;
        }
        ui.add_space(10.0);
    }
    let (body, co_authors) = co_authors(body);
    if st.edit_msg.is_none() {
        let message_rect = egui::ScrollArea::vertical().id_salt("commit_msg").max_height(180.0).auto_shrink([false, true]).show(ui, |ui| {
            ui.label(RichText::new(summary).font(theme::semibold(16.0)).color(theme::c().text_strong));
            if !body.is_empty() {
                ui.add_space(6.0);
                ui.label(RichText::new(&body).size(13.0).color(theme::c().text_dim));
            }
        }).inner_rect;
        // Clicking the message opens it for editing in place.
        if editable {
            let r = ui.interact(message_rect, ui.scope_id().with("edit_msg"), egui::Sense::click()).on_hover_cursor(egui::CursorIcon::Text).on_hover_text(t("Click to edit the commit message"));
            name(&r, t("Click to edit the commit message"));
            if r.clicked() {
                // The full message is edited, including Co-authored-by lines; none of them gets lost.
                st.edit_msg = Some((d.id, summary.to_owned(), split_message(&d.message).1.to_owned()));
            }
        }
        ui.add_space(10.0);
    }

    ui.horizontal(|ui| {
        let (rect, _) = ui.allocate_exact_size(vec2(40.0, 40.0), egui::Sense::hover());
        let url = avatars.url(ui.ctx(), &d.email, d.id);
        avatar::paint(ui, rect, url.as_deref(), &d.author, theme::c().accent);
        ui.with_layout(Layout::right_to_left(Align::Min), |ui| {
            // The other parents of a stash are git's internal records (index, untracked); only the real parent is
            // shown.
            let shown = if stash.is_some() { 1 } else { d.parents.len() };
            let parents: Vec<String> = d.parents.iter().take(shown).map(|p| short(*p)).collect();
            ui.label(RichText::new(parents.join(", ")).size(13.0).color(theme::c().text));
            ui.label(RichText::new(format!("{}:", t("parent"))).size(13.0).color(theme::c().text_dim));
            // Takes what is left, so that a long name doesn't run into the parents.
            ui.with_layout(Layout::top_down(Align::Min), |ui| {
                ui.add(egui::Label::new(RichText::new(&d.author).size(15.0).color(theme::c().text)).truncate());
                ui.label(RichText::new(format!("{}  {}", t("authored"), theme::fmt_time(d.time))).size(13.0).color(theme::c().text_dim))
                    .on_hover_text(&d.email);
            });
        });
    });
    if !co_authors.is_empty() {
        ui.add_space(6.0);
        ui.horizontal(|ui| {
            ui.label(RichText::new(format!("{}:", t("Co-authors"))).size(13.0).color(theme::c().text_dim));
            for (name, email) in &co_authors {
                let (rect, resp) = ui.allocate_exact_size(vec2(22.0, 22.0), egui::Sense::hover());
                // Zero SHA: looked up by email, not through the commit (the commit only knows the main author).
                let url = avatars.url(ui.ctx(), email, gc_git::Oid::ZERO_SHA1);
                avatar::paint(ui, rect, url.as_deref(), name, theme::c().accent);
                resp.on_hover_text(format!("{name} <{email}>"));
            }
        });
    }
    ui.add_space(10.0);

    changes(ui, st, &d.files, (d.additions, d.deletions), DiffSource::Commit(d.id), open, actions);
}

/// With several commits selected: the list of them and their combined change.
#[allow(clippy::too_many_arguments)]
fn multi(
    ui: &mut egui::Ui,
    st: &mut TabUi,
    snap: &RepoSnapshot,
    ids: &[gc_git::Oid],
    changed: Option<&gc_git::Changes>,
    avatars: &mut Avatars,
    open: Open,
    actions: &mut Vec<Action>,
) {
    ui.add_space(8.0);
    ui.label(RichText::new(tf!("{n} commits selected", n = ids.len())).font(theme::semibold(16.0)).color(theme::c().text_strong));
    ui.label(RichText::new(t("Combined changes of the selected commits")).size(12.5).color(theme::c().text_dim));
    ui.add_space(8.0);
    egui::ScrollArea::vertical().id_salt("multi_commits").max_height(220.0).auto_shrink([false, true]).show(ui, |ui| {
        ui.spacing_mut().item_spacing.y = 2.0;
        for c in ids.iter().filter_map(|id| snap.index_of.get(id).map(|&r| &snap.commits[r])) {
            if commit_card(ui, c, avatars) {
                actions.push(Action::Select(c.id));
            }
        }
    });
    ui.add_space(10.0);
    let Some(changed) = changed else {
        ui.vertical_centered(|ui| ui.spinner());
        return;
    };
    let oldest = ids.last().and_then(|id| snap.index_of.get(id)).map(|&r| &snap.commits[r]);
    let source = DiffSource::Range { from: oldest.and_then(|c| c.parents.first().copied()), to: ids[0] };
    changes(ui, st, &changed.files, (changed.additions, changed.deletions), source, open, actions);
}

pub const COMMIT_CARD_H: f32 = 40.0;

/// A commit in a list: avatar, summary, date and author. Returns whether it was clicked.
pub fn commit_card(ui: &mut egui::Ui, c: &Commit, avatars: &mut Avatars) -> bool {
    let (rect, resp) = ui.allocate_exact_size(vec2(ui.available_width(), COMMIT_CARD_H), egui::Sense::click());
    name(&resp, &c.summary);
    let p = ui.painter_at(rect);
    p.rect_filled(rect, 4.0, if resp.hovered() { theme::c().panel_hi } else { theme::c().header });
    let url = avatars.url(ui.ctx(), &c.email, c.id);
    avatar::paint(ui, Rect::from_center_size(rect.left_center() + vec2(18.0, 0.0), vec2(24.0, 24.0)), url.as_deref(), &c.author, theme::c().accent);
    let x = rect.left() + 38.0;
    let sha = p.text(rect.right_top() + vec2(-8.0, 12.0), egui::Align2::RIGHT_CENTER, short(c.id), egui::FontId::monospace(12.0), theme::c().text_dim);
    let clip = p.with_clip_rect(Rect::from_x_y_ranges(x..=sha.left() - 8.0, rect.y_range()));
    clip.text(egui::pos2(x, rect.top() + 12.0), egui::Align2::LEFT_CENTER, &c.summary, egui::FontId::proportional(13.5), theme::c().text);
    let sub = format!("{} · {}", theme::fmt_time(c.time), c.author);
    clip.text(egui::pos2(x, rect.top() + 29.0), egui::Align2::LEFT_CENTER, sub, egui::FontId::proportional(11.5), theme::c().text_dim);
    resp.on_hover_cursor(egui::CursorIcon::PointingHand).clicked()
}

/// Change counts and the file list, where a click opens the diff.
pub fn changes(ui: &mut egui::Ui, st: &mut TabUi, files: &[FileChange], (additions, deletions): (usize, usize), source: DiffSource, open: Open, actions: &mut Vec<Action>) {
    let count = |c: Change| files.iter().filter(|f| f.change == c).count();
    ui.horizontal(|ui| {
        for (c, icon, word, color) in [
            (Change::Modified, icons::PENCIL_SIMPLE, t("modified"), theme::c().orange),
            (Change::Added, icons::PLUS, t("added"), theme::c().green),
            (Change::Deleted, icons::MINUS, t("deleted"), theme::c().red),
            (Change::Renamed, icons::ARROW_RIGHT, t("renamed"), theme::c().accent),
        ] {
            let n = count(c);
            if n > 0 {
                ui.label(RichText::new(format!("{icon} ")).size(14.0).color(color));
                ui.label(RichText::new(format!("{n} {word}   ")).size(14.0));
            }
        }
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            ui.label(RichText::new(format!("+{additions}  −{deletions}")).size(12.5).color(theme::c().text_dim));
        });
    });
    ui.add_space(6.0);
    filter_box(ui, st, &[files]);

    egui::ScrollArea::vertical().id_salt("commit_files").auto_shrink(false).show(ui, |ui| {
        ui.spacing_mut().item_spacing.y = 0.0;
        toolbar_row(ui, st, &[files], |_| {});
        let mut rows = std::mem::take(&mut st.file_rows);
        let mut row = |ui: &mut egui::Ui, f: &FileChange, name: &str, depth: usize, actions: &mut Vec<Action>| {
            let selected = open.as_ref().is_some_and(|(s, p)| *s == source && *p == f.path);
            file_row(ui, f, name, depth, selected, None, source, &mut FilePicks::default(), &[], &mut rows, actions);
        };
        files_view(ui, files, st, "c", 0, None, actions, &mut row);
        st.file_rows = rows;
    });
}

pub(crate) fn change_icon(c: Change) -> (&'static str, Color32) {
    match c {
        Change::Modified => (icons::PENCIL_SIMPLE, theme::c().orange),
        Change::Added => (icons::PLUS, theme::c().green),
        Change::Deleted => (icons::MINUS, theme::c().red),
        Change::Renamed => (icons::ARROW_RIGHT, theme::c().accent),
        Change::Conflicted => (icons::WARNING, theme::c().yellow),
    }
}

/// `stage`: `Some(true)` for an unstaged file, `Some(false)` for a staged one, `None` for a commit's file.
/// `picked`: the files of this list that are picked.
#[allow(clippy::too_many_arguments)]
fn file_row(
    ui: &mut egui::Ui,
    f: &FileChange,
    name: &str,
    depth: usize,
    selected: bool,
    stage: Option<bool>,
    source: DiffSource,
    picks: &mut FilePicks,
    picked: &[&FileChange],
    rows: &mut FileRows,
    actions: &mut Vec<Action>,
) {
    let (icon, color) = change_icon(f.change);
    let mut row = Row::new(name, SIZE);
    row.depth = depth;
    row.tip = false;
    row.icon = icon;
    row.icon_color = color;
    let is_picked = picks.has(source, &f.path);
    if is_picked || (selected && picks.is_empty()) {
        row.bg = Some(theme::c().row_selected);
        row.text_color = theme::c().selected_text;
    } else if selected {
        // Open, but not one of the picked files.
        row.bg = Some(theme::c().row_hover);
    }
    let r = row.show(ui).on_hover_text(&f.path);
    rows.drawn(f, source, selected, &r);
    if r.clicked() && !(stage.is_some() && picks.click(f, crate::graph_view::click_keys(ui))) {
        // A conflicted file opens in the resolution screen, the others in the diff.
        actions.push(if f.change == Change::Conflicted {
            Action::OpenConflict(f.path.clone())
        } else {
            Action::OpenDiff { source, path: f.path.clone() }
        });
    }
    let path = vec![f.path.clone()];
    r.context_menu(|ui| {
        if let Some(unstaged) = stage.filter(|_| is_picked && picked.len() > 1) {
            return picked_menu(ui, picked, unstaged, actions);
        }
        let mut item = |ui: &mut egui::Ui, text: &str, a: Action| {
            if ui.button(text).clicked() {
                actions.push(a);
                ui.close();
            }
        };
        if f.change == Change::Conflicted {
            item(ui, t("Take ours"), Action::Op(Op::TakeSide { path: f.path.clone(), ours: true }));
            item(ui, t("Take theirs"), Action::Op(Op::TakeSide { path: f.path.clone(), ours: false }));
            item(ui, t("Mark as resolved (stage)"), Action::Op(Op::Stage(path.clone())));
        }
        if (stage.is_some() || matches!(source, DiffSource::Since(_))) && f.change != Change::Deleted {
            item(ui, t("Open file"), Action::OpenFile(f.path.clone()));
        }
        if stage.is_some() && f.change != Change::Conflicted {
            let dialog = Dialog::Stash { path: Some(f.path.clone()), message: String::new() };
            item(ui, t("Stash file…"), Action::Dialog(dialog));
        }
        if stage == Some(true) && f.change != Change::Conflicted {
            // "Added" in the unstaged list = a new file git doesn't track: a discard deletes it.
            let untracked = f.change == Change::Added;
            let what = if untracked { tf!("{path} (untracked file, it will be deleted)", path = f.path) } else { tf!("The changes in {path}", path = f.path) };
            let op = Op::Discard { path: f.path.clone(), untracked };
            item(ui, t("Discard changes…"), Action::Dialog(Dialog::ConfirmDiscard { what, op }));
        }
        if let DiffSource::Commit(from) = source {
            let op = |before| Action::Op(Op::RestoreFile { path: f.path.clone(), from, before });
            if f.change != Change::Deleted {
                item(ui, t("Restore this version"), op(false));
            }
            // A renamed file had another name before; an added one didn't exist.
            if matches!(f.change, Change::Modified | Change::Deleted) {
                item(ui, t("Restore the version before this commit"), op(true));
            }
        }
        // As above: only a file that existed in that commit under this name.
        if let DiffSource::Since(from) = source
            && matches!(f.change, Change::Modified | Change::Deleted)
        {
            let op = Op::RestoreFile { path: f.path.clone(), from, before: false };
            item(ui, &tf!("Restore the version in {sha}", sha = short(from)), Action::Op(op));
        }
        item(ui, t("Copy path"), Action::Copy(f.path.clone()));
        if untrack::offered(f, stage) {
            item(ui, t("Stop tracking file…"), Action::StartUntrack(f.path.clone()));
        }
        // Untracked files only: `.gitignore` doesn't affect tracked ones.
        if stage == Some(true) && f.change == Change::Added {
            let patterns = ignore_patterns(&f.path);
            if !patterns.is_empty() {
                ui.menu_button(t("Add to .gitignore"), |ui| {
                    for pattern in patterns {
                        if ui.button(&pattern).clicked() {
                            actions.push(Action::Op(Op::Ignore { pattern, path: f.path.clone() }));
                            ui.close();
                        }
                    }
                });
            }
        }
    });
    // The Stage button appears only while hovering over the row (like GitKraken), and not in the way of picking files.
    if let Some(unstaged) = stage
        && !ui.input(|i| i.modifiers.command || i.modifiers.shift)
        && ui.rect_contains_pointer(r.rect)
    {
        let (label, op) = if unstaged { (t("Stage File"), Op::Stage(path)) } else { (t("Unstage File"), Op::Unstage(path)) };
        // A button drawn inside the row, outside the layout: the content area doesn't change on hover (no jumping).
        let btn_rect = Rect::from_min_size(r.rect.right_top() + vec2(-104.0, 3.0), vec2(96.0, r.rect.height() - 6.0));
        let btn = ui.interact(btn_rect, r.id.with("stage"), egui::Sense::click());
        crate::rows::name(&btn, label);
        let p = ui.painter();
        p.rect_filled(btn_rect, 4.0, if btn.hovered() { theme::c().border } else { theme::c().panel_hi });
        p.text(btn_rect.center(), egui::Align2::CENTER_CENTER, label, egui::FontId::proportional(12.5), theme::c().text);
        // Staging is how git records that a conflict is resolved, whatever the file still holds.
        let btn = if f.change == Change::Conflicted { btn.on_hover_text(t("Mark as resolved (stage)")) } else { btn };
        if btn.clicked() {
            actions.push(Action::Op(op));
        }
    }
}

#[derive(Default)]
struct Dir<'a> {
    dirs: BTreeMap<&'a str, Dir<'a>>,
    files: Vec<(&'a str, &'a FileChange)>,
    /// All files below it: (modified, added, deleted).
    counts: [usize; 3],
}

/// Draws one file: (file, shown name, depth).
type FileRow<'a> = dyn FnMut(&mut egui::Ui, &FileChange, &str, usize, &mut Vec<Action>) + 'a;

impl<'a> Dir<'a> {
    fn all_files(&self) -> Vec<&'a FileChange> {
        let below = self.dirs.values().flat_map(Dir::all_files);
        below.chain(self.files.iter().map(|&(_, f)| f)).collect()
    }
}

/// Stages the picked files, or unstages them: (label, operation).
fn stage_picked(picked: &[&FileChange], unstaged: bool) -> (String, Op) {
    let (n, paths) = (picked.len(), picked.iter().map(|f| f.path.clone()).collect());
    if unstaged { (tf!("Stage {n} files", n), Op::Stage(paths)) } else { (tf!("Unstage {n} files", n), Op::Unstage(paths)) }
}

/// Right-click menu of a file when several are picked.
fn picked_menu(ui: &mut egui::Ui, picked: &[&FileChange], unstaged: bool, actions: &mut Vec<Action>) {
    let mut item = |ui: &mut egui::Ui, text: &str, a: Action| {
        if ui.button(text).clicked() {
            actions.push(a);
            ui.close();
        }
    };
    let (label, op) = stage_picked(picked, unstaged);
    item(ui, &label, Action::Op(op));
    if unstaged {
        let what = |n: usize, new: usize| tf!("Unstaged changes in the selected files (changed files: {n}, untracked files that will be deleted: {new})", n, new);
        item(ui, &tf!("Discard changes in {n} files…", n = picked.len()), Action::Dialog(discard_files(picked, what)));
    }
    let paths: Vec<&str> = picked.iter().map(|f| f.path.as_str()).collect();
    item(ui, t("Copy paths"), Action::Copy(paths.join("\n")));
}

/// Right-click menu of a folder; `stage` as in `file_row`.
fn folder_menu(ui: &mut egui::Ui, path: &str, files: &[&FileChange], stage: Option<bool>, actions: &mut Vec<Action>) {
    let mut item = |ui: &mut egui::Ui, text: &str, a: Action| {
        if ui.button(text).clicked() {
            actions.push(a);
            ui.close();
        }
    };
    // Conflicts are resolved one by one. A repository inside this one is a single entry ending in `/`.
    let files: Vec<&FileChange> = files.iter().copied().filter(|f| f.change != Change::Conflicted && !f.path.ends_with('/')).collect();
    let paths = || files.iter().map(|f| f.path.clone()).collect();
    match stage {
        Some(true) if !files.is_empty() => {
            item(ui, t("Stage folder"), Action::Op(Op::Stage(paths())));
            let what = |n: usize, new: usize| tf!("Unstaged changes in {path} (changed files: {n}, untracked files that will be deleted: {new})", path, n, new);
            item(ui, t("Discard changes in folder…"), Action::Dialog(discard_files(&files, what)));
        }
        Some(false) if !files.is_empty() => item(ui, t("Unstage folder"), Action::Op(Op::Unstage(paths()))),
        _ => {}
    }
    item(ui, t("Copy path"), Action::Copy(path.to_owned()));
    if files.iter().any(|f| untrack::offered(f, stage)) {
        item(ui, t("Stop tracking folder…"), Action::StartUntrack(path.to_owned()));
    }
}

/// Asks before discarding the unstaged changes of exactly these files. `what`: names them, given the number of changed
/// and of untracked files.
fn discard_files(files: &[&FileChange], what: impl Fn(usize, usize) -> String) -> Dialog {
    // Unstaged "Added" = untracked, as in `file_row`.
    let (untracked, tracked): (Vec<_>, Vec<_>) = files.iter().map(|f| (f.change == Change::Added, f.path.clone())).partition(|(new, _)| *new);
    let list = |v: Vec<(bool, String)>| v.into_iter().map(|(_, p)| p).collect::<Vec<_>>();
    let what = what(tracked.len(), untracked.len());
    Dialog::ConfirmDiscard { what, op: Op::DiscardFiles { tracked: list(tracked), untracked: list(untracked) } }
}

/// Draws the files the filter lets through as a flat list or as a tree that opens and closes.
#[allow(clippy::too_many_arguments)]
fn files_view(
    ui: &mut egui::Ui,
    files: &[FileChange],
    st: &mut TabUi,
    key: &str,
    depth: usize,
    stage: Option<bool>,
    actions: &mut Vec<Action>,
    row: &mut FileRow,
) {
    let matches = file_filter(&st.file_filter);
    let files = || files.iter().filter(|f| matches(f));
    if st.filters_files() && files().next().is_none() {
        ui.horizontal(|ui| {
            ui.add_space(24.0);
            ui.label(RichText::new(t("No matches")).size(13.0).color(theme::c().text_dim));
        });
        return;
    }
    if st.path_view {
        for f in files() {
            row(ui, f, &f.path, depth, actions);
        }
        return;
    }
    let mut root = Dir::default();
    for f in files() {
        let (dir, name) = f.path.rsplit_once('/').unwrap_or(("", &f.path));
        let slot = match f.change {
            Change::Added => 1,
            Change::Deleted => 2,
            _ => 0,
        };
        let mut d = &mut root;
        for part in dir.split('/').filter(|p| !p.is_empty()) {
            d = d.dirs.entry(part).or_default();
            d.counts[slot] += 1;
        }
        d.files.push((name, f));
    }
    render_dir(ui, &root, key, depth, st, stage, actions, row);
}

#[allow(clippy::too_many_arguments)]
fn render_dir(
    ui: &mut egui::Ui,
    d: &Dir,
    path: &str,
    depth: usize,
    st: &mut TabUi,
    stage: Option<bool>,
    actions: &mut Vec<Action>,
    row: &mut FileRow,
) {
    for (name, sub) in &d.dirs {
        let key = format!("{path}/{name}");
        let filtering = st.filters_files();
        let open = filtering || st.is_open(&key);
        let mut r = Row::new(name, SIZE);
        r.depth = depth;
        r.caret = Some(open);
        r.text_color = theme::c().text_dim;
        if !open {
            for (n, icon, color) in [
                (sub.counts[0], icons::PENCIL_SIMPLE, theme::c().orange),
                (sub.counts[1], icons::PLUS, theme::c().green),
                (sub.counts[2], icons::MINUS, theme::c().red),
            ] {
                if n > 0 {
                    r.after.push((format!("{icon} {n}"), color));
                }
            }
        }
        let r = r.show(ui);
        if r.clicked() && !filtering {
            st.toggle(&key);
        }
        // The key is the list's letter, then the folder's path.
        let folder = key.split_once('/').map_or("", |(_, p)| p);
        r.context_menu(|ui| folder_menu(ui, folder, &sub.all_files(), stage, actions));
        if open {
            render_dir(ui, sub, &key, depth + 1, st, stage, actions, row);
        }
    }
    for (name, f) in &d.files {
        row(ui, f, name, depth, actions);
    }
}

/// Separates the `Co-authored-by: Name <email>` lines (a git trailer, case-insensitive) from the body: (remaining
/// body, [(name, email)]).
pub fn co_authors(body: &str) -> (String, Vec<(String, String)>) {
    const KEY: &str = "co-authored-by:";
    let (mut rest, mut found) = (Vec::new(), Vec::new());
    for line in body.lines() {
        let l = line.trim();
        let parsed = l.get(..KEY.len()).filter(|p| p.eq_ignore_ascii_case(KEY)).and_then(|_| {
            let (name, email) = l[KEY.len()..].rsplit_once('<')?;
            Some((name.trim().to_owned(), email.trim_end_matches('>').trim().to_owned()))
        });
        match parsed {
            Some(c) => found.push(c),
            None => rest.push(line),
        }
    }
    (rest.join("\n").trim_end().to_owned(), found)
}

/// The first line is the summary, what follows the blank line is the body.
/// Commit message from summary and description, with a blank line between them; only the summary if the description
/// is empty.
pub fn join_message(summary: &str, body: &str) -> String {
    if body.trim().is_empty() { summary.trim().to_owned() } else { format!("{}\n\n{}", summary.trim(), body.trim_end()) }
}

/// Boxes for editing the message of an existing commit: summary and a scrollable description.
/// Returns whether Escape was pressed in one of them; pressed elsewhere (a search bar), it must not discard the text.
pub fn edit_message(ui: &mut egui::Ui, summary: &mut String, body: &mut String) -> bool {
    let mut left = false;
    Frame::NONE.fill(theme::c().input).stroke(Stroke::new(1.0, theme::c().accent)).corner_radius(4).inner_margin(Margin::same(8)).show(ui, |ui| {
        ui.set_width(ui.available_width());
        let r = ui.add(TextEdit::singleline(summary).font(egui::FontId::proportional(16.0)).hint_text(t("Commit summary")).frame(Frame::NONE).desired_width(f32::INFINITY));
        left |= r.lost_focus();
        // On opening, the cursor is in the summary; if the user moved to another box it is left alone.
        if ui.memory(|m| m.focused().is_none()) {
            r.request_focus();
        }
        ui.separator();
        egui::ScrollArea::vertical().id_salt("edit_msg_body").max_height(140.0).show(ui, |ui| {
            left |= ui.add(TextEdit::multiline(body).hint_text(t("Description")).frame(Frame::NONE).desired_rows(4).desired_width(f32::INFINITY)).lost_focus();
        });
    });
    ui.add_space(6.0);
    // With the co-author list open, Escape closes only the list.
    left && !egui::Popup::is_any_open(ui.ctx()) && ui.input(|i| i.key_pressed(egui::Key::Escape))
}

pub fn split_message(msg: &str) -> (&str, &str) {
    let msg = msg.trim();
    match msg.split_once('\n') {
        Some((s, b)) => (s.trim(), b.trim()),
        None => (msg, ""),
    }
}

/// Title and body of a stash. Renaming one changes only its name in the list, not its commit: then the new
/// name is the title and what the commit says stays readable below it.
fn stash_message<'a>(listed: &'a str, commit: &'a str) -> (&'a str, &'a str) {
    // The list holds the message on a single line.
    if listed.split_whitespace().eq(commit.split_whitespace()) {
        split_message(commit)
    } else {
        (listed, commit.trim())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn escape_cancels_the_message_only_from_its_own_fields() {
        let ctx = egui::Context::default();
        let search = egui::Id::unique("search");
        let frame = |focus_search: bool, escape: bool| {
            let key = |pressed| egui::Event::Key { key: egui::Key::Escape, physical_key: None, pressed, repeat: false, modifiers: Default::default() };
            let events = if escape { vec![key(true), key(false)] } else { vec![] };
            let mut cancelled = false;
            ctx.run_ui(egui::RawInput { events, ..Default::default() }, |ui| {
                cancelled |= super::edit_message(ui, &mut "summary".into(), &mut "body".into());
                let r = ui.add(egui::TextEdit::singleline(&mut String::new()).id(search));
                if focus_search {
                    r.request_focus();
                }
            })
            .drop_without_applying_deltas();
            cancelled
        };
        let settle = |focus_search| (0..4).for_each(|_| assert!(!frame(focus_search, false)));
        settle(true);
        assert!(!frame(false, true), "Escape closes the search and keeps the typed message");
        settle(false);
        egui::Popup::open_id(&ctx, egui::Id::unique("list"));
        assert!(!frame(false, true), "Escape closes an open list and keeps the typed message");
        egui::Popup::close_all(&ctx);
        settle(false);
        assert!(frame(false, true), "the message has the focus again");
    }

    #[test]
    fn the_commit_shortcut_counts_once_and_never_behind_a_dialog() {
        let ctx = egui::Context::default();
        let frame = |pressed: Option<bool>, dialog: bool| {
            let modifiers = egui::Modifiers::COMMAND;
            let events = pressed.map(|pressed| egui::Event::Key { key: egui::Key::Enter, physical_key: None, pressed, repeat: false, modifiers });
            let mut commits = false;
            ctx.run_ui(egui::RawInput { events: events.into_iter().collect(), ..Default::default() }, |ui| {
                let summary = ui.add(TextEdit::singleline(&mut String::new()).id_salt("summary"));
                let body = ui.add(TextEdit::multiline(&mut String::new()).id_salt("body"));
                body.request_focus();
                commits |= super::commit_shortcut(ui, [&summary, &body]);
                if dialog {
                    egui::Modal::new(egui::Id::unique("dialog")).show(ui.ctx(), |ui| ui.label("Sure?"));
                }
            })
            .drop_without_applying_deltas();
            commits
        };
        (0..3).for_each(|_| assert!(!frame(None, false)));
        assert!(frame(Some(true), false));
        assert!(!frame(Some(true), false), "the keys are held down");
        frame(Some(false), false);
        assert!(frame(Some(true), false), "pressed again");
        frame(Some(false), false);
        (0..3).for_each(|_| assert!(!frame(None, true)));
        assert!(!frame(Some(true), true), "a dialog is open");
    }

    #[test]
    fn the_file_filter_ignores_case_and_the_kind_of_slash() {
        let finds = |typed: &str, path: &str| file_filter(typed)(&FileChange { path: path.into(), change: Change::Modified });
        assert!(finds(" panel ", "src/Panel.rs"));
        assert!(finds("SRC/pan", "src/Panel.rs"));
        assert!(finds(r"src\pan", "src/Panel.rs"), "a path copied on Windows");
        assert!(finds("çizim", "docs/Çizim [1].md"));
        assert!(finds("[1]", "docs/Çizim [1].md"));
        assert!(!finds("*.md", "docs/Çizim [1].md"), "plain text, no patterns");
        assert!(!finds("app", "src/Panel.rs"));
        assert!(finds("", "a"));
    }

    /// Right-clicks the first folder of the tree, clicks the menu's `n`-th entry and returns what it asked for.
    fn folder_menu_entry(files: &[FileChange], stage: Option<bool>, n: usize) -> Vec<Action> {
        let ctx = egui::Context::default();
        let mut st = TabUi::default();
        let mut frame = |events: Vec<egui::Event>| {
            let mut actions = Vec::new();
            let input = egui::RawInput { screen_rect: Some(Rect::from_min_size(egui::Pos2::ZERO, vec2(600.0, 600.0))), events, ..Default::default() };
            ctx.run_ui(input, |ui| files_view(ui, files, &mut st, "u", 0, stage, &mut actions, &mut |_, _, _, _, _| {})).drop_without_applying_deltas();
            actions
        };
        let click = |pos, button, pressed| egui::Event::PointerButton { pos, button, pressed, modifiers: Default::default() };
        let folder = egui::pos2(60.0, 12.0);
        frame(vec![]);
        frame(vec![egui::Event::PointerMoved(folder)]);
        frame(vec![click(folder, egui::PointerButton::Secondary, true)]);
        frame(vec![click(folder, egui::PointerButton::Secondary, false)]);
        frame(vec![]);
        let height = ctx.global_style().spacing.interact_size.y + ctx.global_style().spacing.item_spacing.y;
        let entry = folder + vec2(20.0, 14.0 + n as f32 * height);
        let mut out = frame(vec![egui::Event::PointerMoved(entry)]);
        for pressed in [true, false] {
            out.extend(frame(vec![click(entry, egui::PointerButton::Primary, pressed)]));
        }
        out
    }

    #[test]
    fn folder_menu_acts_on_the_files_below_it() {
        let file = |path: &str, change| FileChange { path: path.into(), change };
        let files = [
            file("other.txt", Change::Modified),
            file("src/a.txt", Change::Modified),
            file("src/deep/gone.txt", Change::Deleted),
            file("src/deep/new.txt", Change::Added),
            file("src/fight.txt", Change::Conflicted),
            file("src/nested/", Change::Added),
            file("srcs/b.txt", Change::Modified),
        ];
        let sorted = |mut v: Vec<String>| {
            v.sort();
            v
        };
        let mine = ["src/a.txt", "src/deep/gone.txt", "src/deep/new.txt"];
        match folder_menu_entry(&files, Some(true), 0).pop() {
            Some(Action::Op(Op::Stage(paths))) => assert_eq!(sorted(paths), mine),
            _ => panic!("no stage"),
        }
        match folder_menu_entry(&files, Some(true), 1).pop() {
            Some(Action::Dialog(Dialog::ConfirmDiscard { what, op: Op::DiscardFiles { tracked, untracked } })) => {
                assert_eq!(sorted(tracked), mine[..2]);
                assert_eq!(untracked, mine[2..]);
                assert!(what.contains("src"), "{what}");
            }
            _ => panic!("no discard dialog"),
        }
        match folder_menu_entry(&files, Some(false), 0).pop() {
            Some(Action::Op(Op::Unstage(paths))) => assert_eq!(sorted(paths), mine),
            _ => panic!("no unstage"),
        }
        // A commit's files, and a folder with nothing but conflicts: only the path can be copied.
        for (files, stage) in [(&files[..], None), (&files[4..5], Some(true))] {
            assert!(matches!(folder_menu_entry(files, stage, 0).pop(), Some(Action::Copy(p)) if p == "src"));
        }
    }

    #[test]
    fn a_renamed_stash_shows_its_new_name_above_the_old_message() {
        assert_eq!(super::stash_message("On main: a b", "On main: a\n\nb\n"), ("On main: a", "b"));
        assert_eq!(super::stash_message("On main: login", "WIP on main: 1a2b3c4 x\n"), ("On main: login", "WIP on main: 1a2b3c4 x"));
    }

    #[test]
    fn co_author_trailers_are_split_off() {
        let (body, found) = super::co_authors("Detay\n\nCo-Authored-By: Claude <noreply@anthropic.com>\nco-authored-by: Ali Veli <ali@x.com>");
        assert_eq!(body, "Detay");
        assert_eq!(found, vec![("Claude".into(), "noreply@anthropic.com".into()), ("Ali Veli".into(), "ali@x.com".into())]);
        assert_eq!(super::co_authors("Sadece metin").1, Vec::<(String, String)>::new());
    }
}
