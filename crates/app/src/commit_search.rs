//! Commit search (Ctrl+F): a bar above the graph that finds loaded commits by message,
//! author, SHA, branch or tag and jumps between the matches. It drives the normal selection,
//! so it works the same in both graph styles.

use std::collections::HashMap;
use std::sync::{Arc, Weak};

use eframe::egui::{self, vec2, Margin, RichText, TextEdit};
use gc_git::{Commit, Oid, RefLabel, RepoSnapshot};

use crate::app::{Action, RepoTab};
use crate::i18n::t;
use crate::tf;
use crate::theme::{self, icons};

pub const SHORTCUT: &str = if cfg!(target_os = "macos") { "⌘F" } else { "Ctrl+F" };

/// Shortest hex term that is also tried as a SHA prefix.
const MIN_SHA: usize = 4;

#[derive(Default)]
pub struct CommitSearch {
    query: String,
    /// Focus the text field (and select its text) on the next frame.
    pub focus: bool,
    /// Matching rows, newest first.
    rows: Vec<usize>,
    /// The snapshot and query `rows` was computed from.
    cache: Option<(Weak<RepoSnapshot>, String)>,
}

/// Case-insensitive comparison key of a character. Turkish dotted and dotless i all become `i`,
/// so that "ilk" finds "İlk" and "isik" finds "ışik".
pub fn fold_char(c: char) -> std::char::ToLowercase {
    if matches!(c, 'İ' | 'ı') { 'i'.to_lowercase() } else { c.to_lowercase() }
}

fn fold(s: &str) -> String {
    s.chars().flat_map(fold_char).collect()
}

/// Focuses a text field and selects its content, so that typing replaces it.
pub fn select_all(ctx: &egui::Context, out: &mut egui::text_edit::TextEditOutput, text: &str) {
    out.response.request_focus();
    let all = egui::text::CCursorRange::two(egui::text::CCursor::new(0), egui::text::CCursor::new(text.chars().count()));
    out.state.cursor.set_char_range(Some(all));
    out.state.clone().store(ctx, out.response.id);
}

/// Rows of the commits that contain every whitespace-separated term of `query`.
/// The WIP row never matches.
fn matching_rows(commits: &[Commit], refs: &HashMap<Oid, Vec<RefLabel>>, query: &str) -> Vec<usize> {
    let terms: Vec<String> = query.split_whitespace().map(fold).collect();
    if terms.is_empty() {
        return Vec::new();
    }
    let matches = |c: &Commit| {
        let mut text = format!("{}\n{}\n{}", c.summary, c.author, c.email);
        for label in refs.get(&c.id).into_iter().flatten() {
            text.push('\n');
            text.push_str(&label.name);
        }
        let text = fold(&text);
        let mut sha = None;
        terms.iter().all(|term| {
            text.contains(term.as_str())
                || term.len() >= MIN_SHA
                    && term.bytes().all(|b| b.is_ascii_hexdigit())
                    && sha.get_or_insert_with(|| c.id.to_string()).starts_with(term.as_str())
        })
    };
    commits.iter().enumerate().filter(|(_, c)| !c.is_wip() && matches(c)).map(|(i, _)| i).collect()
}

/// The match after (or before) the selected row, wrapping around. `rows` is ascending.
fn step(rows: &[usize], selected: Option<usize>, forward: bool) -> Option<usize> {
    let found = match selected {
        Some(s) if forward => rows.iter().find(|&&r| r > s),
        Some(s) => rows.iter().rev().find(|&&r| r < s),
        None => None,
    };
    found.or(if forward { rows.first() } else { rows.last() }).copied()
}

impl CommitSearch {
    /// Recomputes the matches if the query or the repository changed; true if the query did.
    fn refresh(&mut self, snap: &Arc<RepoSnapshot>) -> bool {
        let weak = Arc::downgrade(snap);
        let (same_snap, same_query) = self.cache.as_ref().map_or((false, self.query.is_empty()), |(s, q)| (s.ptr_eq(&weak), *q == self.query));
        if !same_snap || !same_query {
            self.rows = matching_rows(&snap.commits, &snap.refs, &self.query);
            self.cache = Some((weak, self.query.clone()));
        }
        !same_query
    }

    /// Whether the graph fades this row: there is a query and the row does not match it.
    pub fn fades(&self, row: usize) -> bool {
        !self.query.trim().is_empty() && self.rows.binary_search(&row).is_err()
    }
}

pub fn show(ui: &mut egui::Ui, snap: &Arc<RepoSnapshot>, tab: &mut RepoTab, actions: &mut Vec<Action>) {
    let Some(search) = &mut tab.search else { return };
    let selected = tab.selected.and_then(|id| snap.index_of.get(&id).copied());
    let mut close = false;
    // Some(true): next match, Some(false): previous match.
    let mut go = None;
    egui::Frame::NONE.fill(theme::c().header).inner_margin(Margin::symmetric(8, 5)).show(ui, |ui| {
        ui.set_min_width(ui.available_width());
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing = vec2(6.0, 4.0);
            ui.label(RichText::new(icons::MAGNIFYING_GLASS).color(theme::c().text_dim));
            let width = (ui.available_width() - 200.0).clamp(160.0, 340.0);
            let edit = TextEdit::singleline(&mut search.query).hint_text(t("Message, author, SHA, branch or tag")).desired_width(width);
            let mut out = edit.show(ui);
            if std::mem::take(&mut search.focus) {
                select_all(ui.ctx(), &mut out, &search.query);
            }
            let field = &out.response;
            // A single-line field gives up focus on Enter and Escape.
            if field.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                go = Some(ui.input(|i| !i.modifiers.shift));
                field.request_focus();
            }
            close = (field.lost_focus() || ui.memory(|m| m.focused().is_none() && m.top_modal_layer().is_none()))
                && !egui::Popup::is_any_open(ui.ctx())
                && ui.input(|i| i.key_pressed(egui::Key::Escape));

            let typed = search.refresh(snap);
            let rows = &search.rows;
            if typed && !rows.is_empty() {
                // Stay on the selected commit if it still matches, otherwise jump downwards from it.
                match selected.filter(|s| rows.binary_search(s).is_ok()) {
                    Some(row) => tab.scroll_to = Some(row),
                    None => {
                        let row = step(rows, selected, true).expect("rows is not empty");
                        actions.push(Action::Reveal(snap.commits[row].id));
                    }
                }
            }
            if !search.query.trim().is_empty() {
                let count = match selected.and_then(|s| rows.binary_search(&s).ok()) {
                    _ if rows.is_empty() => t("No matches").to_owned(),
                    Some(at) => format!("{} / {}", at + 1, rows.len()),
                    None => tf!("{n} matches", n = rows.len()),
                };
                ui.label(RichText::new(count).color(theme::c().text_dim));
            }
            let any = !rows.is_empty();
            if ui.add_enabled(any, egui::Button::new(icons::CARET_UP)).on_hover_text(t("Previous match (Shift+Enter)")).clicked() {
                go = Some(false);
            }
            if ui.add_enabled(any, egui::Button::new(icons::CARET_DOWN)).on_hover_text(t("Next match (Enter)")).clicked() {
                go = Some(true);
            }
            close |= ui.button(icons::X).on_hover_text(t("Close (Esc)")).clicked();
            if snap.has_more {
                let loaded = snap.commits.iter().filter(|c| !c.is_wip()).count();
                ui.label(RichText::new(tf!("Only the newest {n} commits are searched", n = loaded)).small().color(theme::c().text_dim));
                if ui.add_enabled(!tab.loading, egui::Button::new(t("Load older commits"))).clicked() {
                    actions.push(Action::LoadOlder);
                }
            }
        });
    });
    if let Some(forward) = go
        && let Some(row) = step(&search.rows, selected, forward)
    {
        // With a single match the selection does not change; only scroll back to it.
        if selected == Some(row) {
            tab.scroll_to = Some(row);
        } else {
            actions.push(Action::Reveal(snap.commits[row].id));
        }
    }
    if close {
        tab.search = None;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gc_git::RefKind;

    fn commit(sha: &str, summary: &str, author: &str, email: &str) -> Commit {
        let id = if sha.is_empty() { Oid::ZERO_SHA1 } else { Oid::from_str(&format!("{sha:0<40}")).unwrap() };
        Commit { id, parents: Vec::new(), summary: summary.into(), author: author.into(), email: email.into(), time: 0 }
    }

    fn history() -> (Vec<Commit>, HashMap<Oid, Vec<RefLabel>>) {
        let commits = vec![
            commit("", "// WIP", "", ""),
            commit("abc123", "Fix login crash", "Ayşe Yılmaz", "ayse@example.com"),
            commit("def456", "İlk sürüm: login ekranı", "Bob", "bob@work.test"),
            commit("777abc", "Add dead code check", "Carol", "carol@example.com"),
        ];
        let label = RefLabel { name: "v1.2.0".into(), kind: RefKind::Tag, is_head: false };
        let refs = HashMap::from([(commits[3].id, vec![label])]);
        (commits, refs)
    }

    #[test]
    fn finds_by_message_author_sha_and_ref() {
        let (commits, refs) = history();
        let find = |q| matching_rows(&commits, &refs, q);
        assert_eq!(find("LOGIN"), [1, 2]);
        assert_eq!(find("ayşe"), [1]);
        assert_eq!(find("work.test"), [2]);
        assert_eq!(find("v1.2"), [3]);
        assert_eq!(find("DEF4"), [2]);
        assert_eq!(find("dead"), [3], "a hex word still matches text");
        assert_eq!(find("abc1"), [1], "SHA prefix only, not the middle");
        assert_eq!(find("abc"), Vec::<usize>::new(), "too short for a SHA");
    }

    #[test]
    fn every_term_must_match_and_wip_never_does() {
        let (commits, refs) = history();
        let find = |q| matching_rows(&commits, &refs, q);
        assert_eq!(find("login bob"), [2]);
        assert_eq!(find("login carol"), Vec::<usize>::new());
        assert_eq!(find("wip"), Vec::<usize>::new());
        assert_eq!(find("   "), Vec::<usize>::new());
    }

    #[test]
    fn only_rows_that_do_not_match_fade() {
        let faded = |query: &str| {
            let search = CommitSearch { query: query.into(), rows: vec![1, 3], ..Default::default() };
            (0..4).filter(|&row| search.fades(row)).collect::<Vec<_>>()
        };
        assert_eq!(faded("login"), [0, 2]);
        assert_eq!(faded("  "), Vec::<usize>::new(), "nothing fades without a query");
    }

    #[test]
    fn turkish_i_is_ignored() {
        let (commits, refs) = history();
        assert_eq!(matching_rows(&commits, &refs, "ilk"), [2]);
        assert_eq!(matching_rows(&commits, &refs, "yilmaz"), [1]);
    }

    #[test]
    fn stepping_wraps_around() {
        let rows = [2, 5, 9];
        assert_eq!(step(&rows, None, true), Some(2));
        assert_eq!(step(&rows, None, false), Some(9));
        assert_eq!(step(&rows, Some(2), true), Some(5));
        assert_eq!(step(&rows, Some(6), false), Some(5));
        assert_eq!(step(&rows, Some(9), true), Some(2));
        assert_eq!(step(&rows, Some(0), false), Some(9));
        assert_eq!(step(&[], Some(1), true), None);
    }
}
