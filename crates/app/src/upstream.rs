//! The "Set upstream" dialog: choose the remote branch a local branch tracks, or stop tracking.

use eframe::egui::{self, RichText, ScrollArea, TextEdit};
use gc_git::{Op, RepoSnapshot, Upstream};

use crate::app::Action;
use crate::dialog::{self, Foot, Kind};
use crate::i18n::t;
use crate::rows::Row;
use crate::theme::{self, icons};
use crate::{hosting, sidebar, tf};

const ROW_SIZE: f32 = 13.0;
/// Room for the choice and a note of two lines.
const NOTE_HEIGHT: f32 = 66.0;

pub struct UpstreamDialog {
    branch: String,
    /// What is configured now, or why it couldn't be read.
    current: Result<Option<Upstream>, String>,
    /// Full ref of the chosen branch; `None`: no upstream.
    pick: Option<String>,
    filter: String,
}

impl UpstreamDialog {
    pub fn new(snap: &RepoSnapshot, branch: &str) -> Self {
        let current = gc_git::configured_upstream(&snap.workdir, branch).map_err(|e| e.message().to_owned());
        let pick = match &current {
            Ok(Some(up)) => Some(up.name.clone()),
            // Tracks nothing: most often the branch of the same name is wanted.
            Ok(None) => same_name(snap, branch),
            Err(_) => None,
        };
        Self { branch: branch.to_owned(), current, pick, filter: String::new() }
    }

    fn current(&self) -> Option<&str> {
        self.current.as_ref().ok()?.as_ref().map(|u| u.name.as_str())
    }

    /// Rows of the list: no upstream (unless filtering), then the matching remote branches.
    fn choices(&self, snap: &RepoSnapshot) -> Vec<Option<String>> {
        let filter = self.filter.trim().to_lowercase();
        let first = same_name(snap, &self.branch);
        let mut refs: Vec<String> = snap
            .branches
            .iter()
            .filter(|b| b.remote.is_some() && b.name.to_lowercase().contains(&filter))
            .map(|b| b.full_ref())
            .collect();
        refs.sort_by_key(|r| Some(r) != first.as_ref());
        filter.is_empty().then_some(None).into_iter().chain(refs.into_iter().map(Some)).collect()
    }

    /// Typing in the filter chooses the first match, so that Enter never applies an earlier choice.
    fn follow_filter(&mut self, choices: &[Option<String>]) {
        if let Some(first @ Some(_)) = choices.first() {
            self.pick = first.clone();
        }
    }

    /// Is the choice in the list and different from what is configured?
    fn can_apply(&self, choices: &[Option<String>]) -> bool {
        self.current.is_ok() && self.pick.as_deref() != self.current() && choices.contains(&self.pick)
    }

    /// Returns `false` when the dialog should close.
    pub fn show(&mut self, ui: &mut egui::Ui, snap: Option<&RepoSnapshot>, actions: &mut Vec<Action>) -> bool {
        dialog::head(ui, icons::GIT_BRANCH, t("Set upstream"), Some(&self.branch));
        let (Some(snap), Ok(current)) = (snap, &self.current) else {
            if let Err(e) = &self.current {
                dialog::warning(ui, e);
            }
            return !matches!(dialog::foot(ui, &[], false), Foot::Cancel);
        };
        let now = match current {
            None => t("It has no upstream now.").to_owned(),
            Some(up) if up.exists => tf!("It tracks {upstream} now.", upstream = plain(&up.name)),
            Some(up) => tf!("It tracks {upstream} now, but that branch is missing here: it was deleted on the remote or was never fetched.", upstream = plain(&up.name)),
        };
        ui.add(egui::Label::new(now).wrap());
        ui.label(RichText::new(t("Pull takes commits from the upstream, and the ↑↓ counts compare the branch with it. No commits change.")).color(theme::c().text_dim));
        ui.add_space(6.0);
        let filter = ui.add(TextEdit::singleline(&mut self.filter).hint_text(t("Filter remote branches")).desired_width(f32::INFINITY));
        filter.request_focus();
        let choices = self.choices(snap);
        let mut scroll = ScrollArea::vertical().max_height(240.0);
        if filter.changed() {
            self.follow_filter(&choices);
            scroll = scroll.vertical_scroll_offset(0.0);
        }
        ui.add_space(4.0);
        if !choices.iter().any(Option::is_some) {
            let empty = if self.filter.trim().is_empty() { t("There are no remote branches yet. Fetch, or push the branch to create one.") } else { t("No matches") };
            ui.label(RichText::new(empty).color(theme::c().text_dim));
        }
        scroll.show_rows(ui, ROW_SIZE + 10.0, choices.len(), |ui, range| {
            for choice in &choices[range] {
                self.row(ui, choice);
            }
        });
        let ok = self.can_apply(&choices);
        ui.add_space(6.0);
        // Always the same height: the centered dialog would move and a second click would hit another row.
        ui.scope(|ui| {
            ui.set_min_height(NOTE_HEIGHT);
            if ok {
                // The choice may be scrolled out of sight.
                let (next, note) = match &self.pick {
                    None => (t("It will have no upstream.").to_owned(), (!snap.remotes.is_empty()).then_some(t("The next push goes to the branch of the same name and starts tracking it."))),
                    Some(up) => (
                        tf!("It will track {upstream}.", upstream = plain(up)),
                        (!has_same_name(snap, up, &self.branch)).then_some(t("This remote branch has another name: Pull takes its commits, but by default git refuses to push to it.")),
                    ),
                };
                ui.add(egui::Label::new(next).wrap());
                if let Some(note) = note {
                    ui.label(RichText::new(note).color(theme::c().text_dim));
                }
            }
        });
        let label = if self.pick.is_some() { t("Set upstream") } else { t("Stop tracking") };
        match dialog::foot(ui, &[(label, Kind::Primary, ok)], true) {
            Foot::Pick(_) => {
                actions.push(Action::Op(Op::SetUpstream { branch: self.branch.clone(), upstream: self.pick.clone() }));
                false
            }
            Foot::Cancel => false,
            Foot::None => true,
        }
    }

    fn row(&mut self, ui: &mut egui::Ui, choice: &Option<String>) {
        let name = choice.as_deref().map_or(t("No upstream"), plain);
        let mut row = Row::new(name, ROW_SIZE);
        row.icon = if choice.is_some() { icons::GIT_BRANCH } else { icons::X };
        if *choice == self.pick {
            row.bg = Some(theme::c().row_selected);
            row.text_color = theme::c().selected_text;
        }
        if choice.as_deref() == self.current() {
            row.right.push((t("current").into(), theme::c().text_dim));
        }
        // A long name is cut off in the row.
        if row.show(ui).on_hover_text(name).clicked() {
            self.pick = choice.clone();
        }
    }
}

/// How a ref is shown: `refs/remotes/origin/x` → `origin/x`.
pub fn plain(full: &str) -> &str {
    full.strip_prefix("refs/remotes/").or_else(|| full.strip_prefix("refs/heads/")).unwrap_or(full)
}

/// The remote branch `branch` would be pushed to by default, if it exists.
fn same_name(snap: &RepoSnapshot, branch: &str) -> Option<String> {
    let name = format!("{}/{branch}", hosting::primary(snap)?.0);
    snap.branches.iter().find(|b| b.remote.is_some() && b.name == name).map(|b| b.full_ref())
}

fn has_same_name(snap: &RepoSnapshot, upstream: &str, branch: &str) -> bool {
    let remotes = snap.remotes.iter().map(|(n, _)| n.as_str());
    snap.branches.iter().find(|b| b.full_ref() == upstream).and_then(|b| sidebar::remote_of(remotes, b)).is_some_and(|(_, name)| name == branch)
}

#[cfg(test)]
mod tests {
    use super::*;
    use gc_git::GitEnv;

    #[test]
    fn suggests_filters_and_applies_only_what_is_listed() {
        let dir = std::env::temp_dir().join(format!("gc-upstream-dialog-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let env = GitEnv { identity: Some(("t".into(), "t@example.com".into())), ..GitEnv::default() };
        gc_git::init_repo(&dir, &env).unwrap();
        let git = |args: &[&str]| {
            let mut cmd = env.command(&dir, false);
            cmd.args(args);
            let out = gc_git::run(cmd, None).unwrap();
            assert!(out.ok, "{args:?}: {}", out.stderr);
        };
        std::fs::write(dir.join("a"), "a").unwrap();
        gc_git::run_op(&dir, &env, &Op::Commit { message: "a".into(), amend: false, all: true }).unwrap();
        for branch in ["topic/x", "lonely"] {
            git(&["branch", branch]);
        }
        git(&["remote", "add", "fork", "nowhere"]);
        git(&["remote", "add", "origin", "nowhere"]);
        for name in ["fork/topic/x", "origin/dev", "origin/main", "origin/topic/x"] {
            git(&["update-ref", &format!("refs/remotes/{name}"), "HEAD"]);
        }
        let snap = gc_git::load(&dir, 10).unwrap();
        let some = |name: &str| Some(format!("refs/remotes/{name}"));

        // Nothing tracked: the branch of the same name on the main remote comes first and is chosen.
        let mut d = UpstreamDialog::new(&snap, "topic/x");
        let all = d.choices(&snap);
        assert_eq!(all, [None, some("origin/topic/x"), some("fork/topic/x"), some("origin/dev"), some("origin/main")]);
        assert_eq!(d.pick, some("origin/topic/x"));
        assert!(d.can_apply(&all));

        // Typing chooses the first match; without one nothing can be applied.
        d.filter = " DEV".into();
        let found = d.choices(&snap);
        d.follow_filter(&found);
        assert_eq!((found.as_slice(), &d.pick), ([some("origin/dev")].as_slice(), &some("origin/dev")));
        d.filter = "nothing".into();
        let found = d.choices(&snap);
        d.follow_filter(&found);
        assert!(found.is_empty() && !d.can_apply(&found));

        assert!(has_same_name(&snap, "refs/remotes/fork/topic/x", "topic/x"));
        assert!(!has_same_name(&snap, "refs/remotes/origin/main", "topic/x"));

        // No branch of the same name: nothing is chosen, and "no upstream" is what it already has.
        let d = UpstreamDialog::new(&snap, "lonely");
        assert!(d.pick.is_none() && !d.can_apply(&d.choices(&snap)));

        // A deleted upstream is shown as current; it can't be chosen again, but it can be removed.
        git(&["branch", "--set-upstream-to=origin/dev", "lonely"]);
        git(&["update-ref", "-d", "refs/remotes/origin/dev"]);
        let snap = gc_git::load(&dir, 10).unwrap();
        let mut d = UpstreamDialog::new(&snap, "lonely");
        assert_eq!(d.current(), Some("refs/remotes/origin/dev"));
        assert!(!d.can_apply(&d.choices(&snap)));
        d.pick = None;
        assert!(d.can_apply(&d.choices(&snap)));

        // Drawing it works, and Enter sends the choice.
        let ctx = egui::Context::default();
        let mut actions = Vec::new();
        let enter = egui::Event::Key { key: egui::Key::Enter, physical_key: None, pressed: true, repeat: false, modifiers: egui::Modifiers::NONE };
        let mut open = true;
        for events in [Vec::new(), vec![enter]] {
            ctx.run_ui(egui::RawInput { events, ..Default::default() }, |ui| open = d.show(ui, Some(&snap), &mut actions)).drop_without_applying_deltas();
        }
        // Choosing a row must not change the height, whatever note it brings.
        let mut heights = Vec::new();
        for pick in [some("origin/dev"), None, some("origin/main")] {
            d.pick = pick;
            crate::theme::apply(&ctx);
            ctx.run_ui(egui::RawInput::default(), |ui| {
                ui.set_max_width(520.0);
                heights.push(ui.scope(|ui| d.show(ui, Some(&snap), &mut Vec::new())).response.rect.height());
            })
            .drop_without_applying_deltas();
        }
        let _ = std::fs::remove_dir_all(&dir);
        assert!(heights.windows(2).all(|h| h[0] == h[1]), "{heights:?}");
        assert!(!open);
        assert!(matches!(actions.as_slice(), [Action::Op(Op::SetUpstream { branch, upstream: None })] if branch == "lonely"));
    }
}
