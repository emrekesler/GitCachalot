//! Comparisons in the right panel: what one branch adds since it split from another, or how the files on disk differ
//! from a commit.

use std::path::Path;
use std::sync::Arc;

use eframe::egui::{self, Align, Button, Layout, RichText};
use gc_git::{Branch, Comparison, DiffSource, Oid, RepoSnapshot};

use crate::app::{Action, TabUi};
use crate::avatar::Avatars;
use crate::i18n::t;
use crate::panel::{self, Open};
use crate::tf;
use crate::theme::{self, icons};

/// One side of a comparison. Kept by name, so the comparison follows the branch when it moves.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Side {
    /// Detached HEAD.
    Head,
    Branch { name: String, remote: bool },
    /// `label`: the commit's short SHA and summary, or the tag it was chosen by.
    Commit { id: Oid, label: String },
    /// The files as they are on disk, committed or not. Only as the tip, with a commit as the base.
    Files,
}

impl Side {
    pub fn of(b: &Branch) -> Self {
        Self::Branch { name: b.name.clone(), remote: b.remote.is_some() }
    }

    pub fn label(&self) -> &str {
        match self {
            Self::Head => "HEAD",
            Self::Branch { name, .. } => name,
            Self::Commit { label, .. } => label,
            Self::Files => t("Current files"),
        }
    }

    fn target(&self, snap: &RepoSnapshot) -> Option<Oid> {
        match self {
            Self::Head => snap.head_id,
            Self::Commit { id, .. } => Some(*id),
            Self::Files => Some(Oid::ZERO_SHA1),
            Self::Branch { name, remote } => snap.branches.iter().find(|b| b.name == *name && b.remote.is_some() == *remote).map(|b| b.target),
        }
    }
}

/// The comparison shown in a tab: what `tip` adds to `base`.
pub struct Compare {
    pub base: Side,
    pub tip: Side,
    /// Commits of (base, tip) being compared.
    pub ids: (Oid, Oid),
    /// `None` while loading. After a branch moved, the previous result stays until the new one arrives.
    pub data: Option<Arc<Comparison>>,
    /// The job working on the result. Only one runs at a time, however often the files change.
    pub running: Option<u64>,
    /// Something changed while it was running, so it has to run again.
    pub again: bool,
}

impl Compare {
    /// `None` if one of the sides doesn't exist (any more).
    pub fn new(snap: &RepoSnapshot, base: Side, tip: Side) -> Option<Self> {
        let ids = (base.target(snap)?, tip.target(snap)?);
        Some(Self { base, tip, ids, data: None, running: None, again: false })
    }

    /// Looks the sides up in a new snapshot: `None` if one is gone, `Some(true)` if one moved. The files on disk may
    /// have changed whenever there is a new snapshot.
    pub fn refresh(&mut self, snap: &RepoSnapshot) -> Option<bool> {
        let ids = (self.base.target(snap)?, self.tip.target(snap)?);
        Some(std::mem::replace(&mut self.ids, ids) != ids || self.tip == Side::Files)
    }
}

/// Runs in the background. `ids` as in `Compare`.
pub fn load(path: &Path, (base, tip): (Oid, Oid)) -> Result<Comparison, String> {
    let result = if tip.is_zero() {
        gc_git::changes_since(path, base).map(|changes| Comparison { split: Some(base), tip, ahead: Vec::new(), behind: 0, changes })
    } else {
        gc_git::compare(path, base, tip)
    };
    result.map_err(|e| e.message().to_owned())
}

pub fn source(c: &Comparison) -> DiffSource {
    match c.split {
        Some(id) if c.tip.is_zero() => DiffSource::Since(id),
        from => DiffSource::Range { from, to: c.tip },
    }
}

/// Whether a diff was opened from a comparison (or from several selected commits, which never show together with one).
pub fn is_source(s: DiffSource) -> bool {
    matches!(s, DiffSource::Range { .. } | DiffSource::Since(_))
}

/// Compares commit `id` with the files on disk.
pub fn with_files(id: Oid, label: String) -> Action {
    Action::Compare { base: Side::Commit { id, label }, tip: Side::Files }
}

/// What the menu of branch `b` offers to compare it with: the checked-out branch, or for the
/// checked-out branch itself the remote's default branch.
pub fn counterpart(snap: &RepoSnapshot, b: &Branch) -> Option<Side> {
    if b.is_head {
        let name = format!("origin/{}", snap.default_branch.as_ref()?);
        return snap.branches.iter().find(|r| r.remote.is_some() && r.name == name).map(Side::of);
    }
    snap.head_id?;
    Some(snap.current_branch().map_or(Side::Head, Side::of))
}

pub fn show(ui: &mut egui::Ui, st: &mut TabUi, c: &Compare, avatars: &mut Avatars, open: Open, actions: &mut Vec<Action>) {
    let (base, tip) = (c.base.label(), c.tip.label());
    let dim = |text: String| RichText::new(text).size(13.0).color(theme::c().text_dim);
    ui.add_space(8.0);
    ui.horizontal(|ui| {
        ui.label(RichText::new(format!("{}  {}", icons::GIT_DIFF, t("Compare"))).font(theme::semibold(13.0)));
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            let x = ui.add(Button::new(icons::X).frame(false)).on_hover_text(t("Close"));
            crate::rows::name(&x, t("Close"));
            if x.clicked() {
                actions.push(Action::CloseCompare);
            }
            if c.tip == Side::Files {
                return;
            }
            let swap = Button::new(RichText::new(format!("{}  {}", icons::SWAP, t("Swap"))).size(13.0));
            if ui.add(swap).on_hover_text(tf!("Show what '{base}' adds instead", base)).clicked() {
                actions.push(Action::Compare { base: c.tip.clone(), tip: c.base.clone() });
            }
        });
    });
    ui.separator();
    ui.add_space(6.0);
    ui.add(egui::Label::new(RichText::new(tip).font(theme::semibold(16.0)).color(theme::c().text_strong)).wrap());
    let Some(data) = &c.data else {
        ui.add_space(20.0);
        ui.vertical_centered(|ui| ui.spinner());
        return;
    };
    let changed = &data.changes;
    if c.tip == Side::Files {
        ui.add(egui::Label::new(dim(tf!("Compared with '{base}'", base))).wrap());
        ui.label(dim(t("Later commits and your uncommitted changes together").into()));
        ui.add_space(8.0);
        if changed.files.is_empty() {
            ui.add(egui::Label::new(RichText::new(t("Your files are the same as in this commit.")).size(14.0)).wrap());
        } else {
            panel::changes(ui, st, &changed.files, (changed.additions, changed.deletions), source(data), open, actions);
        }
        return;
    }
    let about = if data.split.is_some() {
        tf!("Changes since it split from '{base}'", base)
    } else {
        tf!("It has no common history with '{base}', so every file is listed as added", base)
    };
    ui.add(egui::Label::new(dim(about)).wrap());
    ui.add_space(6.0);
    for (n, name, icon, color) in [(data.ahead.len(), tip, icons::ARROW_UP, theme::c().outgoing), (data.behind, base, icons::ARROW_DOWN, theme::c().incoming)] {
        ui.horizontal_wrapped(|ui| {
            ui.label(RichText::new(icon).size(13.0).color(color));
            ui.label(dim(tf!("{n} commits only in '{name}'", n, name)));
        });
    }
    ui.add_space(8.0);
    if data.ahead.is_empty() {
        let text = if data.behind == 0 { t("Both are at the same commit.").to_owned() } else { tf!("'{base}' already contains all of it. Use Swap to see the other side.", base) };
        ui.add(egui::Label::new(RichText::new(text).size(14.0)).wrap());
        return;
    }
    egui::ScrollArea::vertical().id_salt(("compare_commits", c.ids.1)).max_height(220.0).auto_shrink([false, true]).show_rows(ui, panel::COMMIT_CARD_H, data.ahead.len(), |ui, rows| {
        for commit in &data.ahead[rows] {
            if panel::commit_card(ui, commit, avatars) {
                actions.push(Action::Reveal(commit.id));
            }
        }
    });
    ui.add_space(10.0);
    panel::changes(ui, st, &changed.files, (changed.additions, changed.deletions), source(data), open, actions);
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use gc_git::{GitEnv, Op};

    use super::*;

    fn repo(name: &str) -> (PathBuf, GitEnv) {
        let dir = std::env::temp_dir().join(format!("gc-compare-ui-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let env = GitEnv { identity: Some(("t".into(), "t@example.com".into())), ..GitEnv::default() };
        gc_git::init_repo(&dir, &env).unwrap();
        (dir, env)
    }

    fn commit(dir: &Path, env: &GitEnv, file: &str) {
        std::fs::write(dir.join(file), file).unwrap();
        gc_git::run_op(dir, env, &Op::Commit { message: file.into(), amend: false, all: true }).unwrap();
    }

    fn branch(name: &str) -> Side {
        Side::Branch { name: name.into(), remote: false }
    }

    #[test]
    fn follows_its_branches_and_ends_when_one_is_gone() {
        let (dir, env) = repo("follow");
        let run = |op: Op| gc_git::run_op(&dir, &env, &op).unwrap();
        let load = || gc_git::load(&dir, 100).unwrap();
        commit(&dir, &env, "a");
        run(Op::CreateBranch { name: "base".into(), at: "HEAD".into(), checkout: true });
        run(Op::CreateBranch { name: "x".into(), at: "HEAD".into(), checkout: true });
        let mut c = Compare::new(&load(), branch("base"), branch("x")).unwrap();
        assert_eq!(c.refresh(&load()), Some(false));
        commit(&dir, &env, "b");
        let snap = load();
        assert_eq!(c.refresh(&snap), Some(true));
        assert_eq!(c.ids.1, snap.head_id.unwrap());
        assert!(Compare::new(&snap, branch("base"), Side::Branch { name: "x".into(), remote: true }).is_none());
        run(Op::Checkout("base".into()));
        run(Op::DeleteBranches(vec!["x".into()]));
        assert_eq!(c.refresh(&load()), None);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn menu_offers_the_checked_out_or_the_default_branch() {
        let (dir, env) = repo("menu");
        let run = |op: Op| gc_git::run_op(&dir, &env, &op).unwrap();
        let load = || gc_git::load(&dir, 100).unwrap();
        let offered = |name: &str| {
            let snap = load();
            counterpart(&snap, snap.branches.iter().find(|b| b.name == name).unwrap())
        };
        commit(&dir, &env, "a");
        run(Op::CreateBranch { name: "base".into(), at: "HEAD".into(), checkout: true });
        run(Op::CreateBranch { name: "x".into(), at: "HEAD".into(), checkout: false });
        assert_eq!(offered("x"), Some(branch("base")));
        assert_eq!(offered("base"), None, "no remote to compare with");

        let refs = dir.join(".git/refs/remotes/origin");
        std::fs::create_dir_all(&refs).unwrap();
        std::fs::write(refs.join("main"), format!("{}\n", load().head_id.unwrap())).unwrap();
        std::fs::write(refs.join("HEAD"), "ref: refs/remotes/origin/main\n").unwrap();
        assert_eq!(offered("base"), Some(Side::Branch { name: "origin/main".into(), remote: true }));
        assert_eq!(offered("origin/main"), Some(branch("base")));

        run(Op::CheckoutDetached(load().head_id.unwrap()));
        assert_eq!(offered("x"), Some(Side::Head));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
