//! Remotes the last fetch couldn't update, and the note the sidebar shows under each of them: why, how old
//! its branches are and a way to try again.

use std::collections::BTreeMap;

use eframe::egui::{self, Margin, RichText, Stroke};
use gc_git::{FetchProblem, Op};

use crate::app::Action;
use crate::i18n::t;
use crate::tf;
use crate::theme;

#[derive(Default)]
pub struct RemoteStatus {
    /// Git's message for each remote whose last fetch failed.
    failed: BTreeMap<String, String>,
    /// When each remote was last fetched since the repo was opened (Unix seconds).
    fetched: BTreeMap<String, i64>,
}

impl RemoteStatus {
    /// Notes how a fetch of `remotes` went; `error` is git's output if it failed.
    pub fn record(&mut self, remotes: &[String], error: Option<&str>, now: i64) {
        let mut failures = error.map(|e| gc_git::fetch_failures(e, remotes)).unwrap_or_default();
        for name in remotes {
            match failures.remove(name) {
                Some(message) => {
                    self.failed.insert(name.clone(), message);
                }
                None => {
                    self.failed.remove(name);
                    self.fetched.insert(name.clone(), now);
                }
            }
        }
    }

    /// Forgets the failures; for when nothing would clear them any more.
    pub fn clear(&mut self) {
        self.failed.clear();
    }

    /// The failures among `remotes`, the repo's current ones: a failure can outlive its remote (removed or renamed).
    pub fn failing<'a>(&'a self, remotes: &'a [(String, String)]) -> Option<Failing<'a>> {
        remotes.iter().any(|(name, _)| self.failed.contains_key(name)).then_some(Failing { status: self, remotes })
    }
}

/// What the sidebar shows while at least one remote is failing.
#[derive(Clone, Copy)]
pub struct Failing<'a> {
    status: &'a RemoteStatus,
    remotes: &'a [(String, String)],
}

impl Failing<'_> {
    pub fn has(&self, remote: &str) -> bool {
        self.status.failed.contains_key(remote)
    }

    /// What is wrong and how old the branches are, in the user's words; git's own message is in the tooltip.
    fn explain(&self, remote: &str) -> Option<(String, String)> {
        let message = self.status.failed.get(remote)?;
        let why = match FetchProblem::of(message) {
            FetchProblem::Unreachable => t("The server can't be reached. Check your internet connection or VPN.").into(),
            FetchProblem::SignIn => t("Signing in didn't work. Check this profile's account or SSH key.").into(),
            FetchProblem::HostKey => t("The server's SSH key isn't trusted yet or has changed.").into(),
            FetchProblem::NotFound => t("There is no repository at this address, or your account has no access to it.").into(),
            FetchProblem::Other => tf!("Fetch failed: {reason}", reason = first_reason(message)),
        };
        let age = match self.status.fetched.get(remote) {
            Some(at) => tf!("Its branches are as of {time}.", time = theme::fmt_time(*at)),
            None => t("Its branches may be out of date.").into(),
        };
        Some((why, age))
    }

    /// Everything about the failing remotes, for the tooltip of the section header.
    pub fn summary(&self) -> String {
        let parts = self.remotes.iter().filter_map(|(name, _)| {
            let (why, age) = self.explain(name)?;
            Some(format!("{name}: {why} {age}\n{}", self.status.failed[name]))
        });
        parts.collect::<Vec<_>>().join("\n\n")
    }

    /// The note under a remote's row; draws nothing if its last fetch worked.
    pub fn note(&self, ui: &mut egui::Ui, remote: &str, actions: &mut Vec<Action>) {
        let Some((why, age)) = self.explain(remote) else { return };
        let message = &self.status.failed[remote];
        let frame = egui::Frame::NONE.fill(theme::c().panel_hi).inner_margin(Margin { left: 11, right: 8, top: 6, bottom: 6 });
        let frame = frame.outer_margin(Margin { left: 24, right: 8, top: 2, bottom: 4 });
        let shown = frame.show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.spacing_mut().item_spacing = egui::vec2(12.0, 3.0);
            let line = |ui: &mut egui::Ui, text: String, color| {
                let label = egui::Label::new(RichText::new(text).size(12.0).color(color)).wrap().selectable(false);
                ui.add(label).on_hover_text(message);
            };
            line(ui, why, theme::c().text);
            line(ui, age, theme::c().text_dim);
            ui.horizontal_wrapped(|ui| {
                // A link that doesn't fit moves to the next line whole.
                ui.style_mut().wrap_mode = Some(egui::TextWrapMode::Extend);
                let link = |ui: &mut egui::Ui, text: &str| ui.link(RichText::new(text).size(12.0).color(theme::c().accent)).clicked();
                if link(ui, t("Fetch again")) {
                    actions.push(Action::Op(Op::FetchRemote(remote.to_owned())));
                }
                if link(ui, t("Copy error")) {
                    actions.push(Action::Copy(message.clone()));
                }
            });
        });
        let rect = shown.response.rect - frame.outer_margin;
        ui.painter().vline(rect.left() + 1.5, rect.y_range(), Stroke::new(3.0, theme::c().orange));
    }
}

/// The first line git printed, without its `fatal: ` prefix.
fn first_reason(message: &str) -> &str {
    let line = message.lines().map(str::trim).find(|l| !l.is_empty()).unwrap_or(message);
    ["fatal: ", "error: ", "remote: "].iter().find_map(|p| line.strip_prefix(p)).unwrap_or(line)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn names(list: &[&str]) -> Vec<String> {
        list.iter().map(|s| (*s).to_owned()).collect()
    }

    #[test]
    fn a_remote_stays_failed_until_it_is_fetched() {
        let both = [("origin".to_owned(), String::new()), ("backup".to_owned(), String::new())];
        let mut st = RemoteStatus::default();
        st.record(&names(&["origin", "backup"]), Some("fatal: x\nerror: could not fetch backup"), 100);
        let failing = st.failing(&both).unwrap();
        assert!(!failing.has("origin") && failing.has("backup"));
        assert!(st.failing(&both[..1]).is_none(), "backup was removed");

        // Fetching another remote says nothing about this one.
        st.record(&names(&["origin"]), None, 200);
        assert!(st.failing(&both).is_some());
        st.record(&names(&["backup"]), None, 300);
        assert!(st.failing(&both).is_none());

        // The time of the last success is kept while it fails.
        st.record(&names(&["backup"]), Some("fatal: something new"), 400);
        let failing = st.failing(&both).unwrap();
        let (why, age) = failing.explain("backup").unwrap();
        assert!(why.contains("something new") && !why.contains("fatal"), "{why}");
        assert!(age.contains(&theme::fmt_time(300)), "{age}");
        let summary = failing.summary();
        assert!(summary.starts_with("backup: ") && summary.contains("fatal: something new"), "{summary}");
    }

    #[test]
    fn the_note_offers_to_fetch_that_remote_again() {
        use egui::{pos2, vec2, Event, Modifiers, PointerButton};

        let mut st = RemoteStatus::default();
        st.record(&names(&["origin"]), Some("ssh: Could not resolve hostname x"), 0);
        let remotes = [("origin".to_owned(), String::new())];
        let failing = st.failing(&remotes).unwrap();
        let ctx = egui::Context::default();
        let mut actions = Vec::new();
        let mut height = 0.0;
        // The links are on the last line of the note.
        for step in 0..4 {
            let at = pos2(45.0, height - 18.0);
            let button = |pressed| Event::PointerButton { pos: at, button: PointerButton::Primary, pressed, modifiers: Modifiers::NONE };
            let events = match step {
                0 => vec![],
                1 => vec![Event::PointerMoved(at)],
                2 => vec![button(true)],
                _ => vec![button(false)],
            };
            let input = egui::RawInput { screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, vec2(200.0, 600.0))), events, ..Default::default() };
            ctx.run_ui(input, |ui| {
                failing.note(ui, "other", &mut actions);
                assert_eq!(ui.min_rect().height(), 0.0, "nothing to say about a healthy remote");
                failing.note(ui, "origin", &mut actions);
                assert!(ui.min_rect().width() <= 200.0, "the text wraps");
                height = ui.min_rect().bottom();
            })
            .drop_without_applying_deltas();
        }
        assert!(matches!(&actions[..], [Action::Op(Op::FetchRemote(name))] if name == "origin"));
    }
}
