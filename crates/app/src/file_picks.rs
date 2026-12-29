//! Several uncommitted files picked with Ctrl or Shift, to stage, unstage or discard them together.

use eframe::egui::{self, Modifiers};
use gc_git::{Change, DiffSource, FileChange};

/// The picked files are always in one list (staged or unstaged) and always on screen.
#[derive(Default)]
pub struct FilePicks {
    source: Option<DiffSource>,
    paths: Vec<String>,
    /// Where a Shift range starts.
    anchor: Option<String>,
    /// A Ctrl or Shift click in the list being drawn: (path, whether Shift was held).
    clicked: Option<(String, bool)>,
    /// The file that was open when the panel was drawn last.
    open: Option<(DiffSource, String)>,
}

/// Conflicts are resolved one by one. A repository inside this one is a single entry ending in `/`.
fn pickable(f: &FileChange) -> bool {
    f.change != Change::Conflicted && !f.path.ends_with('/')
}

impl FilePicks {
    pub fn clear(&mut self) {
        (self.source, self.paths, self.anchor, self.clicked) = (None, Vec::new(), None, None);
    }

    pub fn is_empty(&self) -> bool {
        self.paths.is_empty()
    }

    pub fn has(&self, source: DiffSource, path: &str) -> bool {
        self.source == Some(source) && self.paths.iter().any(|p| p == path)
    }

    /// The picked ones among the files of a list, in its order.
    pub fn among<'a>(&self, source: DiffSource, files: &'a [FileChange]) -> Vec<&'a FileChange> {
        if self.source != Some(source) {
            return Vec::new();
        }
        files.iter().filter(|f| pickable(f) && self.has(source, &f.path)).collect()
    }

    /// Call it before the lists are drawn. `shown`: the files that were on screen last; one that was staged, filtered
    /// out or hidden in a closed folder is no longer picked, so that nothing happens to a file out of sight.
    pub fn update(&mut self, ui: &egui::Ui, shown: &[(DiffSource, String)], open: &Option<(DiffSource, String)>) {
        if let Some(source) = self.source {
            self.paths.retain(|p| shown.iter().any(|(s, shown)| *s == source && shown == p));
        }
        // Another file was opened, e.g. with the arrow keys; from here on it is about that one.
        let opened = open.is_some() && *open != self.open;
        self.open.clone_from(open);
        // An open menu or dialog takes the key for itself.
        let free = !egui::Popup::is_any_open(ui.ctx()) && ui.memory(|m| m.focused().is_none() && m.top_modal_layer().is_none());
        if opened || self.paths.is_empty() || (free && ui.input(|i| i.key_pressed(egui::Key::Escape))) {
            self.clear();
        }
    }

    /// Takes a click on a file of the uncommitted changes. Returns whether it picks; otherwise it opens the file.
    pub fn click(&mut self, f: &FileChange, keys: Modifiers) -> bool {
        let picks = pickable(f) && (keys.command || keys.shift);
        if picks {
            self.clicked = Some((f.path.clone(), keys.shift));
        } else {
            self.clear();
        }
        picks
    }

    /// Call it once the list is drawn, with all its files on screen: a range can go on below the clicked file.
    pub fn list_drawn(&mut self, ctx: &egui::Context, source: DiffSource, files: &[FileChange], shown: &[(DiffSource, String)]) {
        let Some((path, range)) = self.clicked.take() else { return };
        let list: Vec<&str> = files.iter().filter(|f| pickable(f)).map(|f| f.path.as_str()).collect();
        let shown: Vec<&str> = shown.iter().filter(|(s, p)| *s == source && list.contains(&p.as_str())).map(|(_, p)| p.as_str()).collect();
        self.pick(source, &path, range, &shown);
        ctx.request_repaint();
    }

    fn pick(&mut self, source: DiffSource, path: &str, range: bool, shown: &[&str]) {
        if self.source != Some(source) || self.paths.is_empty() {
            // The open file looks picked, so it counts as the first one.
            let open = self.open.as_ref().filter(|(s, p)| *s == source && shown.contains(&p.as_str())).map(|(_, p)| p.clone());
            (self.source, self.paths, self.anchor) = (Some(source), open.iter().cloned().collect(), open);
        }
        let row = |path: &str| shown.iter().position(|p| *p == path);
        match (range, self.anchor.as_deref().and_then(row), row(path)) {
            (true, Some(a), Some(b)) => {
                self.paths = shown[a.min(b)..=a.max(b)].iter().map(|p| (*p).to_owned()).collect();
                return;
            }
            _ if self.paths.iter().any(|p| p == path) => self.paths.retain(|p| p != path),
            _ => self.paths.push(path.to_owned()),
        }
        self.anchor = Some(path.to_owned());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const LIST: [&str; 5] = ["a", "b", "c", "d", "e"];

    fn picks(open: Option<&str>) -> FilePicks {
        FilePicks { open: open.map(|p| (DiffSource::WorkTree, p.to_owned())), ..Default::default() }
    }

    #[test]
    fn ranges_start_at_the_file_picked_last() {
        let mut p = picks(None);
        p.pick(DiffSource::WorkTree, "d", true, &LIST);
        assert_eq!(p.paths, ["d"], "nothing to start from");
        p.pick(DiffSource::WorkTree, "b", true, &LIST);
        assert_eq!(p.paths, ["b", "c", "d"]);
        p.pick(DiffSource::WorkTree, "e", true, &LIST);
        assert_eq!(p.paths, ["d", "e"], "the start stays");
        p.pick(DiffSource::WorkTree, "a", false, &LIST);
        p.pick(DiffSource::WorkTree, "d", false, &LIST);
        assert_eq!(p.paths, ["e", "a"]);
        p.pick(DiffSource::WorkTree, "e", true, &["a", "e"]);
        assert_eq!(p.paths, ["a"], "the start was hidden: a single file is switched");
    }

    #[test]
    fn the_open_file_counts_only_in_its_own_list() {
        let mut p = picks(Some("a"));
        p.pick(DiffSource::WorkTree, "c", false, &LIST);
        assert_eq!(p.paths, ["a", "c"]);
        p.pick(DiffSource::Index, "c", false, &LIST);
        assert_eq!(p.paths, ["c"]);
        assert!(p.has(DiffSource::Index, "c") && !p.has(DiffSource::WorkTree, "c"));
        let mut p = picks(Some("a"));
        p.pick(DiffSource::WorkTree, "c", true, &LIST);
        assert_eq!(p.paths, ["a", "b", "c"]);
        let mut p = picks(Some("a"));
        p.pick(DiffSource::WorkTree, "c", true, &LIST[1..]);
        assert_eq!(p.paths, ["c"], "the open file is hidden in a closed folder");
    }
}
