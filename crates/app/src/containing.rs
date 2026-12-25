//! The "Which branches and tags have it?" dialog of a commit: where a fix has already arrived.

use eframe::egui::{self, RichText, TextEdit};
use gc_git::{short, Commit, Holder, Holders, Oid, RepoSnapshot};

use crate::app::Action;
use crate::dialog;
use crate::i18n::t;
use crate::rows::Row;
use crate::theme::{self, icons};
use crate::tf;

const LIST_H: f32 = 300.0;
const ROW_H: f32 = 24.0;
const SUMMARY_MAX: usize = 200;

pub struct Containing {
    pub id: Oid,
    summary: String,
    /// `None` while looking.
    pub found: Option<Result<Holders, String>>,
    filter: String,
}

enum Line<'a> {
    Head(&'static str, usize),
    Ref(&'static str, &'a Holder, bool),
}

impl Containing {
    pub fn new(c: &Commit) -> Self {
        // Some commits have a whole paragraph as their first line; it must not push the buttons off the screen.
        let mut summary: String = c.summary.chars().take(SUMMARY_MAX).collect();
        if summary.len() < c.summary.len() {
            summary.push('…');
        }
        Self { id: c.id, summary, found: None, filter: String::new() }
    }

    /// Returns `false` when the dialog should close.
    pub fn show(&mut self, ui: &mut egui::Ui, snap: Option<&RepoSnapshot>, actions: &mut Vec<Action>) -> bool {
        dialog::head(ui, icons::GIT_BRANCH, t("Branches and tags with this commit"), Some(&format!("{}  {}", short(self.id), self.summary)));
        let mut keep = true;
        match &self.found {
            None => {
                ui.horizontal(|ui| {
                    ui.spinner();
                    ui.label(t("Loading…"));
                });
            }
            Some(Err(e)) => dialog::warning(ui, e),
            Some(Ok(found)) => keep = list(ui, found, &mut self.filter, snap, actions),
        }
        !dialog::close(ui) && keep
    }
}

fn list(ui: &mut egui::Ui, found: &Holders, filter: &mut String, snap: Option<&RepoSnapshot>, actions: &mut Vec<Action>) -> bool {
    let c = theme::c();
    // The usual question is whether the branch at hand has it, so that is answered even when the list is long.
    if let Some(name) = snap.and_then(|s| s.head_branch.as_deref()) {
        let (icon, color, text) = if found.local.iter().any(|b| b.name == name) {
            (icons::CHECK, c.green, tf!("'{name}', the checked-out branch, has this commit.", name))
        } else {
            (icons::X, c.yellow, tf!("'{name}', the checked-out branch, doesn't have this commit.", name))
        };
        ui.label(RichText::new(format!("{icon}  {text}")).color(color));
    }
    if found.shallow {
        dialog::warning(ui, t("This is a shallow clone: part of the history is missing here, so the list may be incomplete."));
    }
    ui.add_space(6.0);
    let mut keep = true;
    if found.local.is_empty() && found.remote.is_empty() && found.tags.is_empty() {
        ui.label(t("No branch or tag has this commit."));
    } else {
        ui.add(TextEdit::singleline(filter).hint_text(t("Filter by name")).desired_width(f32::INFINITY));
        ui.add_space(4.0);
        let lines = lines(found, filter);
        // The same height whatever the filter leaves, so the dialog doesn't jump while typing.
        let full = found.local.len() + found.remote.len() + found.tags.len() + 3;
        let height = (full as f32 * ROW_H).min(LIST_H);
        ui.allocate_ui(egui::vec2(ui.available_width(), height), |ui| {
            ui.set_min_height(height);
            if lines.is_empty() {
                ui.label(RichText::new(t("None of the branches and tags with this commit has such a name.")).color(c.text_dim));
            }
            ui.spacing_mut().item_spacing.y = 0.0;
            egui::ScrollArea::vertical().id_salt("containing").max_height(height).auto_shrink([false, true]).show_rows(ui, ROW_H, lines.len(), |ui, range| {
                for line in &lines[range] {
                    let (icon, holder, tag) = match line {
                        Line::Head(title, n) => {
                            let mut row = Row::new(title, 12.5);
                            (row.height, row.text_color, row.sense) = (ROW_H, c.text_dim, egui::Sense::hover());
                            row.bg = Some(egui::Color32::TRANSPARENT);
                            row.after = vec![(n.to_string(), c.text_dim)];
                            row.show(ui);
                            continue;
                        }
                        Line::Ref(icon, holder, tag) => (icon, holder, tag),
                    };
                    let mut row = Row::new(&holder.name, 13.5);
                    (row.height, row.depth, row.icon) = (ROW_H, 1, icon);
                    if *tag {
                        row.right = vec![(theme::fmt_time(holder.time), c.text_dim)];
                    }
                    if row.show(ui).clicked() {
                        actions.push(Action::Reveal(holder.target));
                        keep = false;
                    }
                }
            });
        });
        ui.add_space(4.0);
        ui.label(RichText::new(t("Click a name to go to it in the graph.")).size(12.5).color(c.text_dim));
    }
    ui.label(RichText::new(t("A copy made by cherry-pick, rebase or squash is a different commit and isn't counted.")).size(12.5).color(c.text_dim));
    keep
}

/// The groups that have something left after the filter, each under its title.
fn lines<'a>(found: &'a Holders, filter: &str) -> Vec<Line<'a>> {
    let filter = filter.trim().to_lowercase();
    let groups = [
        (t("Local branches"), icons::GIT_BRANCH, &found.local, false),
        (t("Remote branches"), icons::CLOUD, &found.remote, false),
        (t("Tags, oldest first"), icons::TAG, &found.tags, true),
    ];
    let mut out = Vec::new();
    for (title, icon, all, tag) in groups {
        let left: Vec<_> = all.iter().filter(|h| h.name.to_lowercase().contains(&filter)).collect();
        if !left.is_empty() {
            out.push(Line::Head(title, left.len()));
            out.extend(left.into_iter().map(|h| Line::Ref(icon, h, tag)));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui_kittest::{kittest::Queryable, Harness};

    fn holders(n: usize) -> Vec<Holder> {
        (0..n).map(|i| Holder { name: format!("{i}/{}", "long".repeat(60)), target: Oid::ZERO_SHA1, time: 0 }).collect()
    }

    fn drawn(found: Result<Holders, String>) -> Harness<'static> {
        let commit = Commit { id: Oid::ZERO_SHA1, parents: vec![], summary: "uzun özet ".repeat(500), author: "a".into(), email: "e".into(), time: 0 };
        let mut d = Containing::new(&commit);
        d.found = Some(found);
        Harness::builder().with_size(egui::vec2(520.0, 700.0)).allow_missing_glyphs().build_ui(move |ui| {
            assert!(d.show(ui, None, &mut Vec::new()));
        })
    }

    #[test]
    fn a_failure_is_not_shown_as_an_empty_list() {
        let h = drawn(Err("no such commit".into()));
        assert!(h.query_by_label_contains("no such commit").is_some());
        assert!(h.query_by_label_contains("No branch or tag").is_none());
        assert!(drawn(Ok(Holders { shallow: true, ..Holders::default() })).query_by_label_contains("shallow clone").is_some());
    }

    #[test]
    fn long_lists_and_names_stay_inside_the_dialog() {
        let h = drawn(Ok(Holders { local: holders(300), tags: holders(300), ..Holders::default() }));
        let close = h.get_by_label("Close").rect();
        assert!(close.bottom() < 700.0 && close.right() <= 520.0, "{close:?}");
        let rows: Vec<_> = h.query_all_by_label_contains("/long").map(|n| n.rect()).collect();
        assert!((5..30).contains(&rows.len()) && rows.iter().all(|r| r.right() <= 520.0), "{}", rows.len());
    }
}
