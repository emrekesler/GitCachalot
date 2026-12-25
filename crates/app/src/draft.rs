//! Keeps the commit message being written when its tab closes, the profile changes or the app quits. It comes back
//! when the repository is opened again.

use gc_git::Oid;
use serde::{Deserialize, Serialize};

use crate::app::TabUi;
use crate::panel::{message_reuse::Reuse, split_message};

/// The commit box of a repository.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Draft {
    summary: String,
    body: String,
    amend: bool,
    /// What was typed before amend was turned on.
    before_amend: Option<(String, String)>,
    /// The commit the message was written on.
    head: Option<String>,
    reuse: Reuse,
}

impl Draft {
    /// What is in the box, if any of it would be missed.
    pub fn of(ui: &TabUi, head: Option<Oid>) -> Option<Self> {
        let typed = |s: &str, b: &str| !(s.trim().is_empty() && b.trim().is_empty());
        // Amend fills the box with the last commit's message; only a change to it is the user's.
        let box_counts = typed(&ui.summary, &ui.body) && !(ui.amend && ui.reuse.is_picked(&ui.summary, &ui.body));
        let set_aside = ui.pre_amend.as_ref().is_some_and(|(s, b)| typed(s, b));
        (box_counts || set_aside || ui.reuse.keeps_texts()).then(|| Self {
            summary: ui.summary.clone(),
            body: ui.body.clone(),
            amend: ui.amend,
            before_amend: ui.pre_amend.clone(),
            head: head.map(|id| id.to_string()),
            reuse: ui.reuse.without_list(),
        })
    }

    /// Puts it back into an empty box. `head`: the last commit now, and its message.
    pub fn restore(self, ui: &mut TabUi, head: Option<Oid>, head_message: &str) {
        let moved = self.head != head.map(|id| id.to_string());
        // The tab was closed while git was still committing this message.
        let committed = moved && split_message(head_message) == (self.summary.trim(), self.body.trim());
        (ui.summary, ui.body, ui.amend, ui.pre_amend, ui.reuse) = (self.summary, self.body, self.amend, self.before_amend, self.reuse);
        if committed {
            (ui.summary, ui.body) = Default::default();
        }
        if ui.amend && moved {
            // Amending now would put this message on another commit: go back to the text from before.
            let (summary, body) = ui.pre_amend.take().unwrap_or_default();
            let old = (std::mem::replace(&mut ui.summary, summary), std::mem::replace(&mut ui.body, body));
            ui.amend = false;
            ui.reuse.amend_dropped(old);
            if ui.summary.trim().is_empty() && ui.body.trim().is_empty() {
                ui.reuse.bring_back(&mut ui.summary, &mut ui.body);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn id(n: u8) -> Option<Oid> {
        Some(Oid::from_bytes(&[n; 20]).unwrap())
    }

    fn typed(summary: &str, body: &str) -> TabUi {
        TabUi { summary: summary.into(), body: body.into(), ..TabUi::default() }
    }

    /// Through the settings file and back.
    fn reopened(ui: &TabUi, saved_at: Option<Oid>, head: Option<Oid>, message: &str) -> TabUi {
        let draft = Draft::of(ui, saved_at).expect("a draft");
        let draft: Draft = toml::from_str(&toml::to_string_pretty(&draft).unwrap()).unwrap();
        let mut ui = TabUi::default();
        draft.restore(&mut ui, head, message);
        ui
    }

    fn amending(before: &str, last: &str) -> TabUi {
        let mut ui = typed(last, "");
        ui.reuse.amend_on(last, "");
        (ui.amend, ui.pre_amend) = (true, Some((before.into(), String::new())));
        ui
    }

    #[test]
    fn a_message_comes_back_as_it_was() {
        let text = "çok satırlı\n\n\"\"\" 'x' \\ \t# [a]\n";
        let ui = reopened(&typed("", text), None, None, "");
        assert_eq!((ui.summary.as_str(), ui.body.as_str(), ui.amend), ("", text, false));
        let ui = reopened(&typed("Mine", ""), id(1), id(2), "Someone else's");
        assert_eq!(ui.summary, "Mine", "a new commit doesn't matter to it");
    }

    #[test]
    fn nothing_of_the_users_leaves_no_draft() {
        assert_eq!(Draft::of(&typed(" ", "\n"), id(1)), None);
        assert_eq!(Draft::of(&amending("", "Last"), id(1)), None, "the last commit's own message");
    }

    #[test]
    fn a_message_committed_after_closing_does_not_come_back() {
        assert_eq!(reopened(&typed("Mine", "why"), id(1), id(2), "Mine\n\nwhy\n").summary, "");
        assert_eq!(reopened(&typed("wip", ""), id(1), id(1), "wip").summary, "wip", "the same text again, not committed yet");
    }

    #[test]
    fn amend_goes_on_only_for_the_same_commit() {
        let mut ui = amending("Mine", "Last");
        ui.summary = "Last, better".into();
        let same = reopened(&ui, id(1), id(1), "Last");
        assert_eq!((same.amend, same.summary.as_str()), (true, "Last, better"));
        assert_eq!(same.pre_amend, Some(("Mine".into(), String::new())));

        let mut moved = reopened(&ui, id(1), id(2), "Newer");
        assert_eq!((moved.amend, moved.summary.as_str()), (false, "Mine"));
        moved.reuse.bring_back(&mut moved.summary, &mut moved.body);
        assert_eq!(moved.summary, "Last, better", "the edited one isn't lost either");

        ui.pre_amend = None;
        assert_eq!(reopened(&ui, id(1), id(2), "Newer").summary, "Last, better");
        assert_eq!(reopened(&ui, id(1), id(2), "Last, better").summary, "", "amended after closing");
    }
}
