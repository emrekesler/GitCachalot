//! ↑ and ↓ move to the next commit in the graph, or to the next changed file while a diff covers the graph.

use eframe::egui::{self, vec2, Event, Key, Rect};
use gc_git::{Change, DiffSource, FileChange, Oid, RepoSnapshot};

use crate::app::{Action, RepoTab};
use crate::diff_view::Mode;

/// The files the right panel lists, in the order they are on screen (closed folders and filtered files are left out).
#[derive(Default)]
pub struct FileRows {
    rows: Vec<(DiffSource, String)>,
    /// Scroll the panel to the open file when it is drawn next.
    show_open: bool,
}

impl FileRows {
    pub fn rows(&self) -> &[(DiffSource, String)] {
        &self.rows
    }

    pub fn clear(&mut self) {
        self.rows.clear();
    }

    pub fn drawn(&mut self, f: &FileChange, source: DiffSource, open: bool, row: &egui::Response) {
        // A conflicted file has no diff; it opens in the resolution screen.
        if f.change != Change::Conflicted {
            self.rows.push((source, f.path.clone()));
        }
        if open && std::mem::take(&mut self.show_open) {
            row.scroll_to_me(None);
        }
    }
}

#[derive(Debug, Default, PartialEq)]
struct Steps {
    /// Rows to go down, or up if negative.
    by: isize,
    /// Shift is held: extend the selection.
    extend: bool,
}

/// `wait`: ignore the repeats of a key held down.
fn steps(events: &[Event], wait: bool) -> Steps {
    let mut steps = Steps::default();
    for e in events {
        let Event::Key { key, pressed: true, repeat, modifiers, .. } = e else { continue };
        let by = match key {
            Key::ArrowUp => -1,
            Key::ArrowDown => 1,
            _ => continue,
        };
        if modifiers.command || modifiers.ctrl || modifiers.alt || (*repeat && wait) {
            continue;
        }
        steps.by += by;
        steps.extend = modifiers.shift;
    }
    steps
}

/// What the arrow keys pressed in this frame ask for. Call it only when no dialog is open.
pub fn action(ctx: &egui::Context, tab: &mut RepoTab) -> Option<Action> {
    // A text box, or a button reached with Tab, has its own use for the keys; so does an open menu.
    if ctx.memory(|m| m.focused().is_some()) || egui::Popup::is_any_open(ctx) || tab.overlay.is_some() || tab.conflict.is_some() {
        return None;
    }
    // A held key goes on only when the last step is on screen, so that loads don't pile up behind it.
    let steps = ctx.input(|i| steps(&i.events, loading(tab)));
    if steps.by == 0 {
        return None;
    }
    let snap = tab.snap.clone()?;
    let action = match &tab.diff {
        // History and blame are about this one file; leaving them takes a click.
        Some(dv) if dv.mode != Mode::Diff || steps.extend => None,
        Some(dv) => {
            let (source, path) = next_file(&tab.ui.file_rows.rows, &snap, &dv.origin(), steps.by)?;
            tab.ui.file_rows.show_open = true;
            Some(Action::OpenDiff { source, path })
        }
        // Going to another commit would close the comparison, or drop the message being written for this commit.
        None if tab.compare.is_some() || tab.ui.edit_msg.is_some() => None,
        None => {
            let row = next_commit(&snap, tab.selected, &tab.multi, &steps)?;
            tab.keep_in_view = Some(row);
            let id = snap.commits[row].id;
            Some(if steps.extend { Action::SelectMore { id, range: true } } else { Action::Select(id) })
        }
    };
    ctx.request_repaint();
    action
}

/// Whether what the last step opened is still being read.
fn loading(tab: &RepoTab) -> bool {
    match (&tab.diff, tab.selected) {
        (Some(dv), _) => dv.loading,
        _ if tab.multi.len() > 1 => tab.multi_changes.as_ref().is_none_or(|(ids, _)| *ids != tab.multi),
        (None, Some(id)) => !id.is_zero() && tab.details.as_ref().is_none_or(|d| d.id != id),
        (None, None) => false,
    }
}

fn step(from: usize, by: isize, len: usize) -> usize {
    from.saturating_add_signed(by).min(len.saturating_sub(1))
}

/// The row to go to; `None` if there is nowhere to go.
fn next_commit(snap: &RepoSnapshot, selected: Option<Oid>, multi: &[Oid], steps: &Steps) -> Option<usize> {
    let row = |id: &Oid| snap.index_of.get(id).copied();
    // A stash isn't in the graph: start from the top.
    let Some(anchor) = selected.as_ref().and_then(row) else { return (!snap.commits.is_empty()).then_some(0) };
    // A range grows and shrinks at the end that was moved last, across from where it started.
    let from = match (multi.first().and_then(row), multi.last().and_then(row)) {
        (Some(a), Some(b)) if b + 1 - a == multi.len() && anchor == a => b,
        (Some(a), Some(b)) if b + 1 - a == multi.len() && anchor == b => a,
        _ => anchor,
    };
    let to = step(from, steps.by, snap.commits.len());
    // The uncommitted changes can't be part of a range.
    (to != from && !(steps.extend && snap.commits[to].is_wip())).then_some(to)
}

/// The file to open; from the top if the open one is no longer listed (just staged, or its folder was closed).
fn next_file(rows: &[(DiffSource, String)], snap: &RepoSnapshot, open: &(DiffSource, String), by: isize) -> Option<(DiffSource, String)> {
    // The list is as it was last drawn; while the panel is hidden, files may have been staged or committed.
    let exists = |(source, path): &&(DiffSource, String)| match source {
        DiffSource::WorkTree => snap.unstaged.iter().any(|f| f.path == *path),
        DiffSource::Index => snap.staged.iter().any(|f| f.path == *path),
        _ => true,
    };
    let to = match rows.iter().position(|r| r == open) {
        Some(from) if by < 0 => rows[..from].iter().rev().filter(exists).take(by.unsigned_abs()).last(),
        Some(from) => rows[from + 1..].iter().filter(exists).take(by.unsigned_abs()).last(),
        None => rows.iter().find(exists),
    };
    to.cloned()
}

/// Scrolls a list of `row_h` high rows just enough to show `row` and its neighbours. Call it before the first of the
/// drawn rows, which is `first`.
pub fn keep_in_view(ui: &egui::Ui, row: usize, first: usize, row_h: f32) {
    let top = ui.cursor().top() + (row as f32 - first as f32) * row_h;
    let rect = Rect::from_min_size(egui::pos2(ui.max_rect().left(), top), vec2(1.0, row_h));
    ui.scroll_to_rect(rect.expand2(vec2(0.0, row_h)), None);
}

#[cfg(test)]
mod tests {
    use eframe::egui::Modifiers;

    use super::*;

    fn key(key: Key, repeat: bool, modifiers: Modifiers) -> Event {
        Event::Key { key, physical_key: None, pressed: true, repeat, modifiers }
    }

    #[test]
    fn a_held_key_waits_for_what_it_opened() {
        let none = Modifiers::NONE;
        let held = [key(Key::ArrowDown, true, none)];
        assert_eq!(steps(&held, false).by, 1);
        assert_eq!(steps(&held, true).by, 0);
        let quick = [key(Key::ArrowDown, false, none), key(Key::ArrowDown, false, none)];
        assert_eq!(steps(&quick, true).by, 2, "separate presses all count");
    }

    #[test]
    fn other_shortcuts_with_arrows_are_left_alone() {
        for m in [Modifiers::COMMAND, Modifiers::CTRL, Modifiers::ALT, Modifiers::CTRL | Modifiers::SHIFT] {
            assert_eq!(steps(&[key(Key::ArrowUp, false, m)], false), Steps::default());
        }
        assert_eq!(steps(&[key(Key::ArrowUp, false, Modifiers::SHIFT)], false), Steps { by: -1, extend: true });
        assert_eq!(steps(&[key(Key::ArrowLeft, false, Modifiers::NONE)], false), Steps::default());
    }

    #[test]
    fn steps_stay_inside_the_list() {
        assert_eq!((step(0, -1, 3), step(1, 1, 3), step(2, 1, 3), step(0, 9, 3)), (0, 2, 2, 2));
    }
}
