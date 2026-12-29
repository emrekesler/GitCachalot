//! The menu item and the dialog for giving commits another author.

use eframe::egui::{self, vec2, Grid, Label, RichText, ScrollArea, TextEdit};
use gc_git::{short, AuthorChange, Oid, Op, RepoOp, RepoSnapshot};

use crate::app::Action;
use crate::dialog::{self, Foot, Kind};
use crate::i18n::t;
use crate::tf;
use crate::theme::{self, icons};

pub fn menu_item(ui: &mut egui::Ui, snap: &RepoSnapshot, ids: &[Oid], actions: &mut Vec<Action>) {
    let blocked = blocked(ui, snap, ids);
    let r = ui.add_enabled(blocked.is_none(), egui::Button::new(t("Change author…")));
    if r.on_disabled_hover_text(blocked.unwrap_or_default()).clicked() {
        actions.push(Action::StartChangeAuthor(ids.to_vec()));
        ui.close();
    }
}

/// Why the author of these commits can't be changed; `None` if it can.
fn blocked(ui: &egui::Ui, snap: &RepoSnapshot, ids: &[Oid]) -> Option<&'static str> {
    if snap.op != RepoOp::None || snap.conflicts() > 0 {
        return Some(t("Resolve the conflicts or finish the operation in progress first."));
    }
    (!in_history(ui, snap, ids)).then(|| t("Only commits in the checked-out branch's history can be changed."))
}

/// Whether all of these commits are in the checked-out branch's history.
pub fn in_history(ui: &egui::Ui, snap: &RepoSnapshot, ids: &[Oid]) -> bool {
    // Reads the history, so it is worked out once per menu and not on every frame.
    let key = egui::Id::unique(("in history", &snap.workdir, snap.head_id, ids));
    // If it can't be read, the operation itself says why.
    ui.data_mut(|d| *d.get_temp_mut_or_insert_with(key, || gc_git::in_head_history(&snap.workdir, ids).unwrap_or(true)))
}

pub struct ChangeAuthor {
    info: AuthorChange,
    name: String,
    email: String,
}

impl ChangeAuthor {
    pub fn new(info: AuthorChange) -> Self {
        let (name, email) = info.identity.clone();
        Self { info, name, email }
    }

    /// Valid, and different from what at least one of the commits has.
    fn ready(&self) -> bool {
        let new = (self.name.trim(), self.email.trim());
        gc_git::valid_author(new.0, new.1) && self.info.authors.iter().any(|((name, email), _)| (name.as_str(), email.as_str()) != new)
    }

    /// Returns false when the dialog is done.
    pub fn show(&mut self, ui: &mut egui::Ui, actions: &mut Vec<Action>) -> bool {
        let title = match self.info.ids.as_slice() {
            [one] => tf!("Change the author of {sha}", sha = short(*one)),
            ids => tf!("Change the author of {n} commits", n = ids.len()),
        };
        dialog::head(ui, icons::USER, &title, Some(t("Messages, author dates and files stay the same. These commits and the ones after them get a new SHA; other branches and tags that contain them keep the old ones.")));
        ui.label(RichText::new(t("Current author")).color(theme::c().text_strong));
        ScrollArea::vertical().id_salt("current_authors").max_height(110.0).show(ui, |ui| {
            for ((name, email), n) in &self.info.authors {
                let who = format!("{name} <{email}>");
                let line = if self.info.authors.len() > 1 { tf!("{who}: {n} commits", n, who) } else { who };
                ui.add(Label::new(RichText::new(line).color(theme::c().text_dim)).wrap());
            }
        });
        ui.add_space(8.0);
        ui.label(RichText::new(t("New author")).color(theme::c().text_strong));
        ui.add_space(2.0);
        Grid::new("new_author").num_columns(2).spacing(vec2(12.0, 8.0)).show(ui, |ui| {
            for (label, value, hint) in [(t("Name"), &mut self.name, t("Full name")), (t("Email"), &mut self.email, "name@example.com")] {
                ui.label(label);
                ui.add(TextEdit::singleline(value).hint_text(hint).margin(vec2(9.0, 7.0)).desired_width(400.0));
                ui.end_row();
            }
        });
        if self.info.pushed {
            ui.add_space(8.0);
            dialog::warning(ui, t("Some of these commits are already pushed: after changing them you'll need to force push."));
        }
        match dialog::foot(ui, &[(t("Change author"), Kind::Primary, self.ready())], true) {
            Foot::Pick(_) => {
                let (name, email) = (self.name.trim().to_owned(), self.email.trim().to_owned());
                actions.push(Action::Op(Op::ChangeAuthor { ids: self.info.ids.clone(), name, email }));
                false
            }
            Foot::Cancel => false,
            Foot::None => true,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn offers_the_change_only_when_it_changes_something() {
        let who = |n: &str| (n.to_owned(), format!("{n}@example.com"));
        let dialog = |authors: &[&str], new: &str| {
            let authors = authors.iter().map(|a| (who(a), 1)).collect();
            ChangeAuthor::new(AuthorChange { ids: vec![Oid::ZERO_SHA1], authors, identity: who(new), pushed: false })
        };
        assert!(dialog(&["home"], "work").ready());
        assert!(dialog(&["work", "home"], "work").ready());
        assert!(!dialog(&["work"], "work").ready());
        // Spaces around the name don't count.
        let mut d = dialog(&["work"], "work");
        d.name = " work ".into();
        assert!(!d.ready());
        let mut d = dialog(&["home"], "work");
        d.email.clear();
        assert!(!d.ready());
        // No identity anywhere: the fields start empty.
        d.name.clear();
        assert!(!d.ready());
    }
}
