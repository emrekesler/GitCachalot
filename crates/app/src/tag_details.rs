//! The "Tag details" dialog: the message, author and date of an annotated tag, and the commit it is on.

use eframe::egui::{self, vec2, RichText};
use gc_git::{Annotation, Oid, RepoSnapshot};

use crate::app::Action;
use crate::avatar::{self, Avatars};
use crate::dialog;
use crate::i18n::t;
use crate::panel;
use crate::theme::{self, icons};

pub struct TagDetails {
    name: String,
    found: Result<gc_git::TagDetails, String>,
}

impl TagDetails {
    pub fn new(snap: &RepoSnapshot, name: &str) -> Self {
        Self { name: name.to_owned(), found: gc_git::tag_details(&snap.workdir, name).map_err(|e| e.message().to_owned()) }
    }

    /// Returns `false` when the dialog should close.
    pub fn show(&self, ui: &mut egui::Ui, avatars: &mut Avatars, actions: &mut Vec<Action>) -> bool {
        dialog::head(ui, icons::TAG, &self.name, None);
        let mut keep = true;
        match &self.found {
            Err(e) => dialog::warning(ui, &crate::app::tr_error(e)),
            Ok(tag) => {
                match &tag.annotation {
                    Some(a) => annotation(ui, a, avatars, actions),
                    None => {
                        ui.label(RichText::new(t("A lightweight tag: only a name for a commit, without a message, author or date of its own.")).color(theme::c().text_dim));
                    }
                }
                ui.add_space(12.0);
                ui.label(RichText::new(t("Tagged commit")).size(12.5).color(theme::c().text_dim));
                if panel::commit_card(ui, &tag.commit, avatars) {
                    actions.push(Action::Reveal(tag.commit.id));
                    keep = false;
                }
            }
        }
        !dialog::close(ui) && keep
    }
}

fn annotation(ui: &mut egui::Ui, a: &Annotation, avatars: &mut Avatars, actions: &mut Vec<Action>) {
    let c = theme::c();
    if let Some((name, email, time)) = &a.tagger {
        ui.horizontal(|ui| {
            let (rect, _) = ui.allocate_exact_size(vec2(32.0, 32.0), egui::Sense::hover());
            // Zero SHA: looked up by email; the commit's author may be someone else.
            let url = avatars.url(ui.ctx(), email, Oid::ZERO_SHA1);
            avatar::paint(ui, rect, url.as_deref(), name, c.accent);
            ui.vertical(|ui| {
                ui.add(egui::Label::new(RichText::new(name).size(14.0).color(c.text)).truncate()).on_hover_text(email);
                ui.label(RichText::new(format!("{}  {}", t("tagged"), theme::fmt_time(*time))).size(12.5).color(c.text_dim));
            });
        });
        ui.add_space(8.0);
    }
    if a.message.is_empty() {
        ui.label(RichText::new(t("This tag has no message.")).color(c.text_dim));
    } else {
        // Release notes can be long; they scroll, so that the buttons stay on the screen in a small window too.
        let height = (ui.ctx().content_rect().height() - 380.0).clamp(120.0, 300.0);
        egui::ScrollArea::vertical().id_salt("tag_message").max_height(height).auto_shrink([false, true]).show(ui, |ui| {
            ui.add(egui::Label::new(RichText::new(&a.message).size(13.5).color(c.text)).wrap());
        });
        ui.add_space(6.0);
        if ui.button(format!("{}  {}", icons::COPY, t("Copy message"))).clicked() {
            actions.push(Action::Copy(a.message.clone()));
        }
    }
    if a.signed {
        ui.add_space(6.0);
        ui.label(RichText::new(t("This tag is signed. GitCachalot doesn't check the signature.")).size(12.5).color(c.text_dim));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui_kittest::{kittest::Queryable, Harness};
    use gc_git::Commit;

    /// The smallest height the window can have.
    const WINDOW_H: f32 = 600.0;

    #[test]
    fn long_names_and_messages_stay_inside_the_smallest_window() {
        let long = "uzun-ad-".repeat(20);
        let commit = Commit { id: Oid::ZERO_SHA1, parents: vec![], summary: long.repeat(5), author: long.clone(), email: "e".into(), time: 0 };
        let annotation = Annotation { id: Oid::ZERO_SHA1, tagger: Some((long.clone(), "e".into(), 0)), message: format!("{}\n", long.repeat(5)).repeat(100), signed: true };
        let d = TagDetails { name: long, found: Ok(gc_git::TagDetails { commit, annotation: Some(annotation) }) };
        let mut avatars = Avatars::new();
        let h = Harness::builder().with_size(vec2(520.0, WINDOW_H)).allow_missing_glyphs().build_ui(move |ui| {
            assert!(d.show(ui, &mut avatars, &mut Vec::new()));
        });
        for button in ["Close", "Copy message"] {
            let rect = h.query_all_by_label_contains(button).next().unwrap().rect();
            assert!(rect.bottom() < WINDOW_H && rect.right() <= 520.0, "{button}: {rect:?}");
        }
    }
}
