//! Commit search (Ctrl+F): a bar above the graph that finds loaded commits by message,
//! author, SHA, branch or tag and jumps between the matches. It drives the normal selection,
//! so it works the same in both graph styles.
//!
//! It can also find the commits that add or remove a text in the files. Git has to read every
//! changed file for that, so this search waits for a pause in the typing and runs in the background.

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Weak};

use eframe::egui::{self, vec2, Margin, RichText, TextEdit};
use gc_git::{Commit, DiffSource, Oid, RefLabel, RepoSnapshot, TextMatch};

use crate::app::{tr_error, Action, RepoTab};
use crate::i18n::t;
use crate::tf;
use crate::theme::{self, icons};

pub const SHORTCUT: &str = if cfg!(target_os = "macos") { "⌘F" } else { "Ctrl+F" };

/// Shortest hex term that is also tried as a SHA prefix.
const MIN_SHA: usize = 4;

/// Commits looked at in one go when searching the changes: matches show up after this many.
const BATCH: usize = 200;

/// Seconds without typing after which the changes are searched.
const PAUSE: f64 = 0.5;

/// Shortest text that the changes are searched for without pressing Enter; a single letter is in nearly every commit.
const MIN_TEXT: usize = 2;

#[derive(Default)]
pub struct CommitSearch {
    query: String,
    /// Focus the text field (and select its text) on the next frame.
    pub focus: bool,
    /// Matching rows, newest first.
    rows: Vec<usize>,
    /// The snapshot and query `rows` was computed from.
    cache: Option<(Weak<RepoSnapshot>, String)>,
    /// Set while the changes are searched instead of the commits' own details.
    changes: Option<ChangeSearch>,
}

/// The search for a text in what the commits change. Commits never change, so what was found stays valid when the
/// history is reloaded, and only commits that weren't there before are searched then.
#[derive(Default)]
struct ChangeSearch {
    /// The text in the field, without the spaces around it.
    text: String,
    /// When it was typed.
    typed: f64,
    /// Whether the search for it has begun.
    started: bool,
    found: HashMap<Oid, Vec<String>>,
    searched: HashSet<Oid>,
    /// Held while a search runs; dropping it stops the search.
    run: Option<Arc<()>>,
    error: Option<String>,
    /// Jump to the first match, unless something other than this has been selected since the text was typed or Enter
    /// was pressed.
    jump: Option<Option<Oid>>,
}

/// A search for the background: `text` in the changes of `ids`.
pub struct Job {
    text: String,
    ids: Vec<Oid>,
    run: Weak<()>,
}

/// The outcome for some commits of a job.
pub struct Batch {
    run: Weak<()>,
    ids: Vec<Oid>,
    result: Result<Vec<TextMatch>, String>,
    last: bool,
}

impl Job {
    /// Hands over the matches as they are found, until every commit is searched, git fails or nobody waits any more.
    pub fn work(self, path: &std::path::Path, send: impl Fn(Batch)) {
        let batches = self.ids.chunks(BATCH);
        let count = batches.len();
        for (i, ids) in batches.enumerate() {
            if self.run.strong_count() == 0 {
                return;
            }
            let wanted = || self.run.strong_count() > 0;
            let Some(result) = gc_git::commits_changing_text(path, ids, &self.text, wanted).transpose() else { return };
            let last = i + 1 == count || result.is_err();
            send(Batch { run: self.run.clone(), ids: ids.to_vec(), result, last });
            if last {
                return;
            }
        }
    }
}

impl ChangeSearch {
    /// Seconds until the search begins by itself; `None` if it has begun or only Enter starts it.
    fn starts_in(&self, now: f64) -> Option<f64> {
        (!self.started && self.text.chars().count() >= MIN_TEXT).then(|| (self.typed + PAUSE - now).max(0.0))
    }

    /// Searches the loaded commits that haven't been searched yet.
    fn start(&mut self, commits: &[Commit]) -> Option<Job> {
        self.started = true;
        let ids: Vec<Oid> = commits.iter().filter(|c| !c.is_wip() && !self.searched.contains(&c.id)).map(|c| c.id).collect();
        if ids.is_empty() {
            return None;
        }
        self.error = None;
        let run = Arc::new(());
        let job = Job { text: self.text.clone(), ids, run: Arc::downgrade(&run) };
        self.run = Some(run);
        Some(job)
    }

    /// Whether to go to the first match now. `away`: the user has moved on to something else, for example is writing
    /// a commit message; selecting a commit would take that off the screen.
    fn take_jump(&mut self, selected: Option<Oid>, any: bool, away: bool) -> bool {
        let wanted = self.jump == Some(selected) && !away;
        if !wanted || any || self.started && self.run.is_none() {
            self.jump = None;
        }
        wanted && any
    }
}

/// Case-insensitive comparison key of a character. Turkish dotted and dotless i all become `i`,
/// so that "ilk" finds "İlk" and "isik" finds "ışik".
pub fn fold_char(c: char) -> std::char::ToLowercase {
    if matches!(c, 'İ' | 'ı') { 'i'.to_lowercase() } else { c.to_lowercase() }
}

pub fn fold(s: &str) -> String {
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
    /// Recomputes the matches if the query or the repository changed; true if the view should move to a match.
    /// `away`: see `take_jump`. `now`: seconds, to notice a pause in the typing.
    fn refresh(&mut self, snap: &Arc<RepoSnapshot>, selected: Option<Oid>, away: bool, now: f64, actions: &mut Vec<Action>) -> bool {
        let weak = Arc::downgrade(snap);
        if let Some(changes) = &mut self.changes {
            let text = self.query.trim();
            if changes.text != text {
                // Another text: forget the old matches and stop looking for them.
                *changes = ChangeSearch { text: text.to_owned(), typed: now, jump: Some(selected), ..Default::default() };
                self.cache = None;
            }
            if changes.starts_in(now) == Some(0.0) {
                actions.extend(changes.start(&snap.commits).map(Action::SearchChanges));
            }
            if self.cache.as_ref().is_none_or(|(s, _)| !s.ptr_eq(&weak)) {
                self.rows = snap.commits.iter().enumerate().filter(|(_, c)| changes.found.contains_key(&c.id)).map(|(i, _)| i).collect();
                self.cache = Some((weak, self.query.clone()));
                // Commits that were loaded since.
                if changes.started && changes.run.is_none() && changes.error.is_none() {
                    actions.extend(changes.start(&snap.commits).map(Action::SearchChanges));
                }
            }
            return changes.take_jump(selected, !self.rows.is_empty(), away);
        }
        let (same_snap, same_query) = self.cache.as_ref().map_or((false, self.query.is_empty()), |(s, q)| (s.ptr_eq(&weak), *q == self.query));
        if !same_snap || !same_query {
            self.rows = matching_rows(&snap.commits, &snap.refs, &self.query);
            self.cache = Some((weak, self.query.clone()));
        }
        !same_query
    }

    /// Whether the graph fades this row: there is a query and the row does not match it.
    pub fn fades(&self, row: usize) -> bool {
        // Nothing is known about the changes before the first match or the end of the search.
        let known = self.changes.as_ref().is_none_or(|c| !self.rows.is_empty() || c.started && c.run.is_none() && c.error.is_none());
        known && !self.query.trim().is_empty() && self.rows.binary_search(&row).is_err()
    }

    /// Starts searching the changes for what is typed without waiting for a pause, or goes on after an error; `None` if
    /// there is nothing to start.
    fn search_changes(&mut self, snap: &RepoSnapshot, selected: Option<Oid>) -> Option<Job> {
        let text = self.query.trim();
        let changes = self.changes.as_mut().filter(|c| !text.is_empty() && (c.text != text || !c.started || c.error.is_some()))?;
        if changes.text != text {
            *changes = ChangeSearch { text: text.to_owned(), ..Default::default() };
            self.cache = None;
        }
        changes.jump = Some(selected);
        changes.start(&snap.commits)
    }

    /// Takes in what a job found; ignored if that search was given up.
    pub fn add(&mut self, batch: Batch) {
        let Some(changes) = self.changes.as_mut().filter(|c| c.run.as_ref().is_some_and(|r| Arc::downgrade(r).ptr_eq(&batch.run))) else { return };
        match batch.result {
            Ok(found) => {
                changes.searched.extend(batch.ids);
                changes.found.extend(found);
            }
            Err(e) => changes.error = Some(e),
        }
        if batch.last {
            changes.run = None;
        }
        self.cache = None;
    }

    #[cfg(test)]
    pub fn running(&self) -> bool {
        self.changes.as_ref().is_some_and(|c| c.run.is_some())
    }
}

/// Opens the files of the selected match, in which the text came or went.
fn file_button(ui: &mut egui::Ui, id: Oid, files: &[String], text: &str, actions: &mut Vec<Action>) {
    const MAX_NAME: usize = 40;
    let mut open = |path: &str| {
        actions.push(Action::OpenDiff { source: DiffSource::Commit(id), path: path.to_owned() });
        actions.push(Action::FindInDiff(text.to_owned()));
    };
    if let [path] = files {
        let name = path.rsplit('/').next().unwrap_or(path);
        let mut label: String = name.chars().take(MAX_NAME).collect();
        if label.len() < name.len() {
            label.push('…');
        }
        if ui.button(format!("{} {label}", icons::FILE_CODE)).on_hover_text(path).clicked() {
            open(path);
        }
        return;
    }
    ui.menu_button(format!("{} {}", icons::FILE_CODE, tf!("{n} files", n = files.len())), |ui| {
        egui::ScrollArea::both().max_width(700.0).max_height(320.0).show(ui, |ui| {
            for path in files {
                if ui.button(path).clicked() {
                    open(path);
                    ui.close();
                }
            }
        });
    });
}

pub fn show(ui: &mut egui::Ui, snap: &Arc<RepoSnapshot>, tab: &mut RepoTab, actions: &mut Vec<Action>) {
    let Some(search) = &mut tab.search else { return };
    let selected_id = tab.selected;
    let selected = selected_id.and_then(|id| snap.index_of.get(&id).copied());
    let mut close = false;
    // Some(true): next match, Some(false): previous match.
    let mut go = None;
    egui::Frame::NONE.fill(theme::c().header).inner_margin(Margin::symmetric(8, 5)).show(ui, |ui| {
        ui.set_min_width(ui.available_width());
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing = vec2(6.0, 4.0);
            ui.label(RichText::new(icons::MAGNIFYING_GLASS).color(theme::c().text_dim));
            let mut in_changes = search.changes.is_some();
            ui.selectable_value(&mut in_changes, false, t("Commit info")).on_hover_text(t("Message, author, SHA, branch or tag"));
            ui.selectable_value(&mut in_changes, true, t("Changed text"))
                .on_hover_text(t("Finds the commits that added or removed a text in the files, for example the name of a function. A line that was only edited around the text isn't found."));
            if in_changes != search.changes.is_some() {
                search.changes = in_changes.then(ChangeSearch::default);
                search.rows.clear();
                search.cache = None;
                search.focus = true;
            }
            // Room for the count, the buttons and, for a changed text, the file. In a wrapped row the available width
            // is that of the whole row, so what is left of it is worked out here.
            let rest = if in_changes { 300.0 } else { 200.0 };
            let width = (ui.max_rect().right() - ui.cursor().left() - rest).clamp(160.0, 340.0);
            let hint = if in_changes { t("Text that was added or removed") } else { t("Message, author, SHA, branch or tag") };
            let edit = TextEdit::singleline(&mut search.query).hint_text(hint).desired_width(width);
            let mut out = edit.show(ui);
            if std::mem::take(&mut search.focus) {
                select_all(ui.ctx(), &mut out, &search.query);
            }
            let field = &out.response;
            // A single-line field gives up focus on Enter and Escape.
            if field.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                go = Some(ui.input(|i| !i.modifiers.shift));
                field.request_focus();
                if let Some(job) = search.search_changes(snap, selected_id) {
                    actions.push(Action::SearchChanges(job));
                    go = None;
                }
            }
            close = (field.lost_focus() || ui.memory(|m| m.focused().is_none() && m.top_modal_layer().is_none()))
                && !egui::Popup::is_any_open(ui.ctx())
                && ui.input(|i| i.key_pressed(egui::Key::Escape));

            let away = ui.memory(|m| m.top_modal_layer().is_some() || m.focused().is_some_and(|id| id != field.id));
            let now = ui.input(|i| i.time);
            let typed = search.refresh(snap, selected_id, away, now, actions);
            let starts_in = search.changes.as_ref().and_then(|c| c.starts_in(now));
            if let Some(secs) = starts_in {
                ui.ctx().request_repaint_after(std::time::Duration::from_secs_f64(secs));
            }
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
            let running = search.changes.as_ref().is_some_and(|c| c.run.is_some());
            let failed = search.changes.as_ref().and_then(|c| c.error.as_deref());
            if search.changes.as_ref().is_some_and(|c| !c.started) {
                if starts_in.is_none() && !search.query.trim().is_empty() {
                    ui.label(RichText::new(t("Press Enter to search")).color(theme::c().text_dim));
                }
            } else if !search.query.trim().is_empty() && !(rows.is_empty() && (running || failed.is_some())) {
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
            if let Some(changes) = &search.changes
                && let Some(id) = selected_id
                && let Some(files) = changes.found.get(&id)
            {
                file_button(ui, id, files, &changes.text, actions);
            }
            close |= ui.button(icons::X).on_hover_text(t("Close (Esc)")).clicked();
            if running {
                ui.spinner();
                let done = search.changes.as_ref().map_or(0, |c| c.searched.len());
                ui.label(RichText::new(tf!("{n} commits searched", n = done)).small().color(theme::c().text_dim));
            }
            if let Some(e) = failed {
                ui.label(RichText::new(tf!("The search stopped: {e}", e = tr_error(e))).color(theme::c().red));
            }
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
    fn a_search_that_is_given_up_stops_and_its_late_results_are_ignored() {
        let (commits, _) = history();
        let mut search = CommitSearch { query: "x".into(), changes: Some(ChangeSearch { text: "x".into(), started: true, ..Default::default() }), ..Default::default() };
        let job = search.changes.as_mut().unwrap().start(&commits).unwrap();
        assert_eq!(job.ids, commits[1..].iter().map(|c| c.id).collect::<Vec<_>>(), "without the WIP row");
        let batch = |run: &Weak<()>| Batch { run: run.clone(), ids: vec![commits[1].id], result: Ok(vec![(commits[1].id, vec!["a".into()])]), last: false };
        search.add(batch(&job.run));
        assert_eq!(search.changes.as_ref().unwrap().found.len(), 1);
        assert!(search.running());

        let old = job.run.clone();
        search.changes = Some(ChangeSearch { text: "y".into(), started: true, ..Default::default() });
        job.work(std::path::Path::new("nowhere"), |_| panic!("nobody waits for it"));
        let next = search.changes.as_mut().unwrap().start(&commits).unwrap();
        search.add(batch(&old));
        assert!(search.changes.as_ref().unwrap().found.is_empty());
        assert_eq!(next.ids.len(), 3);
    }

    #[test]
    fn a_search_begins_after_a_pause_in_the_typing() {
        let (commits, _) = history();
        let typed = |text: &str| ChangeSearch { text: text.into(), typed: 10.0, ..Default::default() };
        assert_eq!(typed("ab").starts_in(10.0), Some(PAUSE));
        assert_eq!(typed("ab").starts_in(10.0 + PAUSE), Some(0.0));
        assert_eq!(typed("ab").starts_in(99.0), Some(0.0));
        for short in ["", "a", "ğ"] {
            assert_eq!(typed(short).starts_in(99.0), None, "{short:?} waits for Enter");
        }
        let mut s = typed("ab");
        s.jump = Some(None);
        assert!(!s.take_jump(None, false, false));
        assert!(s.jump.is_some(), "still wanted after the pause");
        s.start(&commits).unwrap();
        assert_eq!(s.starts_in(99.0), None, "only once");
    }

    #[test]
    fn a_search_goes_to_its_first_match_only_while_the_user_waits_for_it() {
        let (commits, _) = history();
        let (here, other) = (Some(commits[1].id), Some(commits[2].id));
        let waiting = || ChangeSearch { jump: Some(here), started: true, run: Some(Arc::new(())), ..Default::default() };
        let mut s = waiting();
        assert!(!s.take_jump(here, false, false), "nothing found yet");
        assert!(s.take_jump(here, true, false));
        assert!(!s.take_jump(here, true, false), "only once");
        for (selected, away) in [(other, false), (here, true)] {
            let mut s = waiting();
            assert!(!s.take_jump(selected, false, away));
            assert!(!s.take_jump(here, true, false), "given up for good");
        }
        let mut s = ChangeSearch { run: None, ..waiting() };
        assert!(!s.take_jump(here, false, false));
        assert!(!s.take_jump(here, true, false), "the search ended without a match");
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
