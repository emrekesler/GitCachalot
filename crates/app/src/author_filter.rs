//! Finding one person's commits: a click on the AUTHOR heading of the graph lists everyone, and the commits of whoever
//! is picked stay bright while the others fade. Nothing is hidden, so the graph keeps its shape.

use std::collections::{HashMap, HashSet};

use eframe::egui::{self, pos2, vec2, Align2, Color32, FontId, Key, Popup, PopupCloseBehavior, Rect, RichText, Sense, TextEdit};
use gc_git::{Commit, Oid, RepoSnapshot};

use crate::avatar::{self, Avatars};
use crate::commit_search::fold;
use crate::i18n::t;
use crate::rows::{self, one_line};
use crate::tf;
use crate::theme::{self, icons};

const ROW_H: f32 = 32.0;
const WIDTH: f32 = 300.0;

/// Somebody with commits in the loaded history. Many use several addresses or spellings of their name; commits that
/// share one or the other are taken for the same person's.
#[derive(Debug, Clone, PartialEq)]
pub struct Person {
    /// As in their newest commit.
    pub name: String,
    names: HashSet<String>,
    emails: HashSet<String>,
    commits: usize,
    /// Their newest commit and its address, for the avatar.
    last: (Oid, String),
}

fn key(s: &str) -> String {
    fold(s.trim())
}

impl Person {
    fn wrote(&self, c: &Commit) -> bool {
        self.emails.contains(&key(&c.email)) || self.names.contains(&key(&c.author))
    }
}

/// The author heading of one tab.
#[derive(Default)]
pub struct AuthorFilter {
    pub person: Option<Person>,
    /// The open list; built when it opens, so rows don't move under the pointer.
    picker: Option<Picker>,
}

struct Picker {
    filter: String,
    people: Vec<Person>,
    focus: bool,
}

impl AuthorFilter {
    /// Whether the graph fades this commit. The uncommitted changes are nobody's yet.
    pub fn fades(&self, c: &Commit) -> bool {
        !c.is_wip() && self.person.as_ref().is_some_and(|p| !p.wrote(c))
    }

    /// Picks whoever wrote commit `id`.
    pub fn pick(&mut self, snap: &RepoSnapshot, id: Oid) {
        let commit = snap.index_of.get(&id).map(|&i| &snap.commits[i]);
        self.person = commit.and_then(|c| people(&snap.commits).into_iter().find(|p| p.wrote(c)));
    }

    /// The heading in `rect`. Returns the row of the newest commit when somebody was picked.
    pub fn heading(&mut self, ui: &mut egui::Ui, rect: Rect, font: FontId, snap: &RepoSnapshot, avatars: &mut Avatars) -> Option<usize> {
        // The edges belong to the handles that resize the column.
        let area = rect.shrink2(vec2(5.0, 2.0));
        let r = ui.interact(area, ui.scope_id().with("author_heading"), Sense::click()).on_hover_cursor(egui::CursorIcon::PointingHand);
        let c = theme::c();
        let title = self.person.as_ref().map_or(t("AUTHOR"), |p| p.name.as_str());
        let color = if self.person.is_some() { c.accent } else if r.hovered() { c.text } else { c.text_dim };
        rows::name(&r, &tf!("Author: {name}", name = self.person.as_ref().map_or(t("everyone"), |p| p.name.as_str())));
        let p = ui.painter_at(area);
        if self.person.is_some() || r.hovered() {
            p.rect_filled(area, 4.0, c.accent.gamma_multiply(if self.person.is_some() { 0.16 } else { 0.08 }));
        }
        let text = one_line(&p, title, font.clone(), color, area.width() - 22.0);
        // A narrow column has room for the icon only.
        if area.width() < 60.0 {
            p.text(area.center(), Align2::CENTER_CENTER, icons::USER, font, color);
        } else {
            p.galley(pos2(area.left() + 3.0, area.center().y - text.size().y / 2.0), text, color);
            p.text(area.right_center() - vec2(4.0, 0.0), Align2::RIGHT_CENTER, icons::CARET_DOWN, FontId::proportional(11.0), color);
        }
        let r = r.on_hover_text(match &self.person {
            Some(p) => tf!("Only the commits of {name} are bright: {n}. Click to change.", name = p.name, n = p.commits),
            None => t("Click to pick out the commits of one author").to_owned(),
        });
        if r.clicked() {
            self.picker = None;
        }
        let mut picked = None;
        Popup::menu(&r).close_behavior(PopupCloseBehavior::CloseOnClickOutside).width(WIDTH).show(|ui| {
            ui.set_width(WIDTH);
            let picker = self.picker.get_or_insert_with(|| Picker { filter: String::new(), people: people(&snap.commits), focus: true });
            // Fixed while open: a popup that shrinks with the filter jumps to the other side of the heading.
            ui.set_height(40.0 + ROW_H * ((picker.people.len() + 1) as f32).clamp(3.0, 9.5));
            picked = picker.list(ui, self.person.as_ref(), avatars);
            if picked.is_some() {
                ui.close();
            }
        });
        self.person = picked?;
        let person = self.person.as_ref()?;
        snap.commits.iter().position(|c| !c.is_wip() && person.wrote(c))
    }
}

impl Picker {
    /// `Some(None)`: everyone again.
    fn list(&mut self, ui: &mut egui::Ui, current: Option<&Person>, avatars: &mut Avatars) -> Option<Option<Person>> {
        let search = ui.add(TextEdit::singleline(&mut self.filter).hint_text(t("Search")).margin(vec2(8.0, 6.0)).desired_width(f32::INFINITY));
        if std::mem::take(&mut self.focus) {
            search.request_focus();
        }
        ui.add_space(4.0);
        let filter = key(&self.filter);
        let shown: Vec<&Person> = self.people.iter().filter(|p| p.names.iter().chain(&p.emails).any(|s| s.contains(&filter))).collect();
        let mut picked = None;
        if search.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter)) {
            // Without a search the first one would be picked by accident.
            picked = shown.first().filter(|_| !filter.is_empty()).map(|p| Some((*p).clone()));
            if picked.is_none() {
                search.request_focus();
            }
        }
        if shown.is_empty() {
            ui.label(RichText::new(t("No matches")).size(13.0).color(theme::c().text_dim));
        }
        ui.spacing_mut().item_spacing.y = 0.0;
        // The way back to everyone comes first, and only while nothing is searched for.
        let all = usize::from(filter.is_empty());
        let mut scroll = egui::ScrollArea::vertical().auto_shrink([false, true]);
        if search.changed() {
            scroll = scroll.vertical_scroll_offset(0.0);
        }
        scroll.show_rows(ui, ROW_H, shown.len() + all, |ui, range| {
            for i in range {
                let person = i.checked_sub(all).map(|i| shown[i]);
                if row(ui, person, current == person, avatars) {
                    picked = Some(person.cloned());
                }
            }
        });
        picked
    }
}

fn row(ui: &mut egui::Ui, person: Option<&Person>, on: bool, avatars: &mut Avatars) -> bool {
    let (rect, resp) = ui.allocate_exact_size(vec2(ui.available_width(), ROW_H), Sense::click());
    let c = theme::c();
    let name = person.map_or(t("Everyone"), |p| p.name.as_str());
    rows::name(&resp, name);
    let p = ui.painter_at(rect);
    if on || resp.hovered() {
        p.rect_filled(rect, 4.0, if on { c.row_selected } else { c.row_hover });
    }
    let picture = Rect::from_center_size(rect.left_center() + vec2(18.0, 0.0), vec2(22.0, 22.0));
    let mut right = rect.right() - 8.0;
    if let Some(who) = person {
        let url = avatars.url(ui.ctx(), &who.last.1, who.last.0);
        avatar::paint(ui, picture, url.as_deref(), &who.name, c.accent);
        right = p.text(pos2(right, rect.center().y), Align2::RIGHT_CENTER, who.commits.to_string(), FontId::proportional(12.0), c.text_dim).left() - 8.0;
    } else {
        p.text(picture.center(), Align2::CENTER_CENTER, icons::USERS, FontId::proportional(17.0), c.text_dim);
    }
    let color: Color32 = if on { c.selected_text } else { c.text };
    let x = rect.left() + 38.0;
    let text = one_line(&p, name, FontId::proportional(13.5), color, right - x);
    p.galley(pos2(x, rect.center().y - text.size().y / 2.0), text, color);
    let mut emails: Vec<&str> = person.iter().flat_map(|p| &p.emails).map(String::as_str).collect();
    emails.sort_unstable();
    let resp = if emails.is_empty() { resp } else { resp.on_hover_text(format!("{name}\n{}", emails.join("\n"))) };
    resp.on_hover_cursor(egui::CursorIcon::PointingHand).clicked()
}

/// Everyone in these commits (newest first), those with the most commits first.
fn people(commits: &[Commit]) -> Vec<Person> {
    // Position in `out`; people found to be the same are emptied into the earlier one.
    let (mut by_name, mut by_email) = (HashMap::<String, usize>::new(), HashMap::<String, usize>::new());
    let mut out: Vec<Person> = Vec::new();
    for c in commits.iter().filter(|c| !c.is_wip()) {
        let (name, email) = (key(&c.author), key(&c.email));
        let known = [by_name.get(&name).filter(|_| !name.is_empty()), by_email.get(&email).filter(|_| !email.is_empty())].map(|i| i.copied());
        let i = match known {
            [Some(a), Some(b)] if a != b => {
                // This commit connects two that looked like different people.
                let (keep, gone) = (a.min(b), a.max(b));
                let other = std::mem::replace(&mut out[gone], Person { name: String::new(), names: HashSet::new(), emails: HashSet::new(), commits: 0, last: (Oid::ZERO_SHA1, String::new()) });
                by_name.extend(other.names.iter().map(|n| (n.clone(), keep)));
                by_email.extend(other.emails.iter().map(|e| (e.clone(), keep)));
                out[keep].commits += other.commits;
                out[keep].names.extend(other.names);
                out[keep].emails.extend(other.emails);
                keep
            }
            [Some(i), _] | [_, Some(i)] => i,
            _ => {
                let shown = if c.author.trim().is_empty() { &c.email } else { &c.author };
                out.push(Person { name: shown.trim().to_owned(), names: HashSet::new(), emails: HashSet::new(), commits: 0, last: (c.id, c.email.clone()) });
                out.len() - 1
            }
        };
        let p = &mut out[i];
        p.commits += 1;
        if !name.is_empty() {
            by_name.insert(name.clone(), i);
            p.names.insert(name);
        }
        if !email.is_empty() {
            by_email.insert(email.clone(), i);
            p.emails.insert(email);
        }
    }
    out.retain(|p| p.commits > 0);
    out.sort_by(|a, b| b.commits.cmp(&a.commits).then_with(|| key(&a.name).cmp(&key(&b.name))));
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn commits(list: &[(&str, &str)]) -> Vec<Commit> {
        let one = |(i, (author, email)): (usize, &(&str, &str))| Commit {
            id: Oid::from_bytes(&[i as u8 + 1; 20]).unwrap(),
            parents: vec![],
            summary: String::new(),
            author: (*author).into(),
            email: (*email).into(),
            time: 0,
        };
        list.iter().enumerate().map(one).collect()
    }

    fn found(list: &[(&str, &str)]) -> Vec<(String, usize)> {
        people(&commits(list)).into_iter().map(|p| (p.name, p.commits)).collect()
    }

    #[test]
    fn one_person_with_several_addresses_is_listed_once() {
        let list = [("Işıl", "isil@work.com"), ("Bob", "bob@x.com"), ("ışıl", "isil@home.com"), ("I. Demir", "ISIL@home.com"), ("Bobby", "bobby@x.com")];
        assert_eq!(found(&list), [("Işıl".to_owned(), 3), ("Bob".to_owned(), 1), ("Bobby".to_owned(), 1)]);
        // Only the last commit shows that the first two are the same.
        assert_eq!(found(&[("A", "a@x"), ("B", "b@x"), ("a", "b@x"), ("B", "c@x")]), [("A".to_owned(), 4)]);
    }

    #[test]
    fn missing_names_and_addresses_dont_make_strangers_one_person() {
        assert_eq!(found(&[("A", ""), ("B", ""), ("", "c@x"), ("", "d@x")]).len(), 4);
    }

    #[test]
    fn the_others_fade_but_never_the_uncommitted_changes() {
        let mut list = commits(&[("Me", "me@x"), ("Bob", "bob@x"), ("Bob B.", "bob@x")]);
        list[0].id = Oid::ZERO_SHA1;
        let mut f = AuthorFilter::default();
        assert!(list.iter().all(|c| !f.fades(c)));
        f.person = people(&commits(&[("Someone", "s@x")])).pop();
        assert_eq!(list.iter().map(|c| f.fades(c)).collect::<Vec<_>>(), [false, true, true]);
        f.person = people(&list).pop();
        assert!(list.iter().all(|c| !f.fades(c)));
    }
}
