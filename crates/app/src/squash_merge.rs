//! The "Squash merge" dialog: what the branch brings in, and the message of the one commit it becomes.

use eframe::egui::{self, RichText, ScrollArea, TextStyle};
use gc_git::{short, Op, RepoSnapshot, SquashInfo};

use crate::app::Action;
use crate::dialog::{self, Foot, Kind};
use crate::i18n::t;
use crate::panel::{self, co_author};
use crate::tf;
use crate::theme::{self, icons};

/// More commits than this aren't listed in the suggested message.
const LISTED: usize = 100;

pub struct SquashMerge {
    /// The branch as shown, e.g. `feature/x` or `origin/x`.
    name: String,
    info: SquashInfo,
    summary: String,
    body: String,
}

impl SquashMerge {
    /// `me`: the email new commits are made with.
    pub fn new(name: String, info: SquashInfo, me: &str) -> Self {
        let (summary, body) = suggested_message(&name, &info, me);
        Self { name, info, summary, body }
    }

    /// Returns false when the dialog is done.
    pub fn show(&mut self, ui: &mut egui::Ui, snap: Option<&RepoSnapshot>, busy: bool, actions: &mut Vec<Action>) -> bool {
        let into = &self.info.into;
        let sub = t("Everything the branch adds becomes one new commit. The branch itself stays as it is.");
        dialog::head(ui, icons::GIT_MERGE, &tf!("Squash merge '{name}' into '{into}'", name = self.name, into), Some(sub));
        ui.label(RichText::new(tf!("Commits: {commits}, changed files: {files}", commits = self.info.commits.len(), files = self.info.files)).color(theme::c().text_strong));
        let height = ui.text_style_height(&TextStyle::Body);
        ScrollArea::vertical().id_salt("squashed_commits").max_height(90.0).auto_shrink([false, true]).show_rows(ui, height, self.info.commits.len(), |ui, rows| {
            for c in &self.info.commits[rows] {
                let line = format!("{}  {}", short(c.commit.id), c.commit.summary);
                ui.add(egui::Label::new(RichText::new(line).color(theme::c().text_dim)).truncate());
            }
        });
        ui.add_space(8.0);
        ui.label(RichText::new(t("Message of the new commit")).color(theme::c().text_strong));
        ui.add_space(2.0);
        panel::edit_message(ui, &mut self.summary, &mut self.body);
        // While git works, the files and the index are on the way to their new state.
        let blocked = if busy { None } else { snap.and_then(|s| self.blocked(s)) };
        // One or the other, so that the buttons still fit in the smallest window.
        if let Some(why) = blocked {
            dialog::warning(ui, why);
        } else {
            let hint = t("Git won't know that the branch is merged: don't go on working on it, start a new one for the next changes.");
            ui.label(RichText::new(hint).color(theme::c().text_dim));
        }
        let ready = !busy && blocked.is_none() && !self.summary.trim().is_empty();
        match dialog::foot(ui, &[(t("Squash and commit"), Kind::Primary, ready)], false) {
            Foot::Pick(_) => {
                let message = panel::join_message(&self.summary, &co_author::place(&self.body, None));
                actions.push(Action::Op(Op::SquashMerge { source: self.info.source, name: self.name.clone(), into: self.info.into.clone(), onto: self.info.onto, message }));
                // Stays open until git is done: if it fails, the message isn't lost.
                true
            }
            Foot::Cancel => false,
            Foot::None => true,
        }
    }

    fn blocked(&self, snap: &RepoSnapshot) -> Option<&'static str> {
        if snap.head_id != Some(self.info.onto) || snap.head_branch.as_ref() != Some(&self.info.into) {
            Some(t("The checked-out branch has changed since this window was opened. Close it and start again."))
        } else if !snap.staged.is_empty() {
            Some(t("Your staged changes would end up in the new commit. Commit, stash or unstage them first."))
        } else {
            None
        }
    }
}

/// Summary and description. A single commit keeps its message; several are listed, oldest first.
/// Whoever else wrote them would disappear with the commits, so they become co-authors.
fn suggested_message(name: &str, info: &SquashInfo, me: &str) -> (String, String) {
    let (summary, mut body) = match info.commits.as_slice() {
        [one] => {
            let (s, b) = panel::split_message(&one.message);
            (s.to_owned(), b.to_owned())
        }
        // Commit messages aren't translated, like git's own "Merge branch".
        many => {
            let mut lines: Vec<String> = many.iter().rev().take(LISTED).map(|c| format!("- {}", c.commit.summary)).collect();
            if many.len() > LISTED {
                lines.push("- …".into());
            }
            (format!("Squash merge branch '{name}'"), lines.join("\n"))
        }
    };
    for c in info.commits.iter().rev() {
        let author = (c.commit.author.clone(), c.commit.email.clone());
        for (name, email) in std::iter::once(author).chain(panel::co_authors(&c.message).1) {
            if !email.eq_ignore_ascii_case(me) && gc_git::valid_author(&name, &email) {
                body = co_author::add(&body, &name, &email);
            }
        }
    }
    (summary, body)
}

#[cfg(test)]
mod tests {
    use gc_git::{Commit, Oid, SquashCommit};

    use super::*;

    fn info(commits: &[(&str, &str)]) -> SquashInfo {
        let commit = |&(who, message): &(&str, &str)| SquashCommit {
            commit: Commit {
                id: Oid::ZERO_SHA1,
                parents: Vec::new(),
                summary: message.lines().next().unwrap_or_default().into(),
                author: who.into(),
                email: format!("{who}@x.com"),
                time: 0,
            },
            message: message.into(),
        };
        SquashInfo { source: Oid::ZERO_SHA1, into: "main".into(), onto: Oid::ZERO_SHA1, commits: commits.iter().map(commit).collect(), files: 1 }
    }

    #[test]
    fn a_single_commit_keeps_its_message() {
        let one = info(&[("me", "Fix it\n\nBecause\n")]);
        assert_eq!(suggested_message("x", &one, "ME@x.com"), ("Fix it".into(), "Because".into()));
        let theirs = info(&[("bo", "Fix it\n")]);
        assert_eq!(suggested_message("x", &theirs, "me@x.com").1, "Co-authored-by: bo <bo@x.com>");
    }

    #[test]
    fn several_commits_are_listed_and_everyone_is_credited_once() {
        let many = info(&[("me", "Third\n\nCo-authored-by: Ada <ada@x.com>"), ("bo", "Second"), ("bo", "First\n\nCo-authored-by: me <me@x.com>")]);
        let (summary, body) = suggested_message("feature/x", &many, "me@x.com");
        assert_eq!(summary, "Squash merge branch 'feature/x'");
        assert_eq!(body, "- First\n- Second\n- Third\n\nCo-authored-by: bo <bo@x.com>\nCo-authored-by: Ada <ada@x.com>");
    }

    #[test]
    fn a_very_long_branch_is_not_listed_completely() {
        let body = suggested_message("x", &info(&[("me", "c"); 150]), "me@x.com").1;
        assert_eq!((body.lines().count(), body.ends_with("\n- …")), (LISTED + 1, true));
    }
}
