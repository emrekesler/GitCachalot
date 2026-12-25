//! The menu item and the dialog that stop tracking a file or a folder but leave it on disk.

use eframe::egui::{self, RichText};
use gc_git::{Change, FileChange, Op, UntrackInfo};

use crate::app::Action;
use crate::dialog::{self, Foot, Kind};
use crate::i18n::t;
use crate::tf;
use crate::theme::{self, icons};

/// `stage` as in the file list: `None` for a commit's file. Whether git still tracks a commit's file is only looked
/// up after the click.
pub fn offered(f: &FileChange, stage: Option<bool>) -> bool {
    match stage {
        // "Added" is a new file: untracked, or untracked again once it is unstaged.
        Some(_) => f.change == Change::Modified,
        None => f.change != Change::Deleted,
    }
}

pub struct Untrack {
    info: UntrackInfo,
    ignore: bool,
}

impl Untrack {
    pub fn new(info: UntrackInfo) -> Self {
        Self { ignore: !info.ignored && info.pattern.is_some(), info }
    }

    /// Returns false when the dialog is done.
    pub fn show(&mut self, ui: &mut egui::Ui, actions: &mut Vec<Action>) -> bool {
        let sub = match self.info.folder {
            None => t("The file stays on your disk; git stops recording its changes. This takes effect with your next commit.").to_owned(),
            Some(n) => tf!("Everything in the folder stays on your disk; git stops recording changes in it (tracked files: {n}). This takes effect with your next commit.", n),
        };
        dialog::head(ui, icons::EYE_SLASH, &tf!("Stop tracking {path}?", path = self.info.path), Some(&sub));
        if self.info.ignored {
            ui.label(t("An ignore rule already covers it, so it won't be added again by mistake."));
        } else if let Some(pattern) = &self.info.pattern {
            ui.checkbox(&mut self.ignore, tf!("Also add {pattern} to .gitignore, so it isn't added again by mistake", pattern));
        }
        ui.add_space(8.0);
        dialog::warning(ui, t("Git will delete it from other people's folders when they pull this commit."));
        if self.ignore || self.info.ignored {
            ui.add_space(4.0);
            dialog::warning(ui, t("Checking out a branch or commit that still has it overwrites your copy without asking."));
        }
        ui.add_space(8.0);
        ui.label(RichText::new(t("Earlier commits still contain it. If it holds a password or key, change that too.")).color(theme::c().text_dim));
        match dialog::foot(ui, &[(t("Stop tracking"), Kind::Primary, true)], false) {
            Foot::Pick(_) => {
                let ignore = self.info.pattern.clone().filter(|_| self.ignore);
                actions.push(Action::Op(Op::Untrack { path: self.info.path.clone(), ignore }));
                false
            }
            Foot::Cancel => false,
            Foot::None => true,
        }
    }
}
