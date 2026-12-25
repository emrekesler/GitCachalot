//! "Recent messages" below the commit box: a list of messages committed before, to write one of them again. What was
//! typed until then is kept and can be brought back.

use eframe::egui::{self, pos2, vec2, Button, FontId, Key, Popup, PopupCloseBehavior, RichText, Sense, TextEdit};
use gc_git::RecentMessage;
use serde::{Deserialize, Serialize};

use super::split_message;
use crate::app::Action;
use crate::commit_search::fold_char;
use crate::i18n::t;
use crate::rows::one_line;
use crate::theme::{self, icons};

const ROW_H: f32 = 40.0;

/// Summary and description.
type Message = (String, String);

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Reuse {
    #[serde(skip)]
    picker: Option<Picker>,
    /// The message put in the box from the list; as long as it is unchanged there is nothing of the user's to keep.
    picked: Option<Message>,
    /// Texts of the user that a picked message replaced; the last one comes back first.
    replaced: Vec<Message>,
    /// The same for the message set aside while amending.
    before_amend: Option<Box<Reuse>>,
}

#[derive(Debug, Clone, Default, PartialEq)]
struct Picker {
    filter: String,
    /// `None` while loading.
    list: Option<Result<Vec<RecentMessage>, String>>,
    focused: bool,
}

impl Reuse {
    /// The list asked for with `Action::LoadRecentMessages`.
    pub fn loaded(&mut self, list: Result<Vec<RecentMessage>, String>) {
        if let Some(p) = &mut self.picker {
            p.list = Some(list);
        }
    }

    /// The box now holds the last commit's message; everything about the draft waits with it.
    pub fn amend_on(&mut self, summary: &str, body: &str) {
        let draft = std::mem::take(self);
        self.picked = Some((summary.to_owned(), body.to_owned()));
        self.before_amend = Some(Box::new(draft));
    }

    pub fn amend_off(&mut self) {
        *self = self.before_amend.take().map(|r| *r).unwrap_or_default();
    }

    /// The amended message can't be used any more; it waits with the other replaced texts.
    pub fn amend_dropped(&mut self, text: Message) {
        let kept = self.worth_keeping(&text).then_some(text);
        let replaced = std::mem::take(&mut self.replaced);
        self.amend_off();
        self.replaced.extend(replaced.into_iter().chain(kept));
    }

    /// Whether this is the message put in the box, unchanged.
    pub fn is_picked(&self, summary: &str, body: &str) -> bool {
        self.picked.as_ref().is_some_and(|(s, b)| s == summary && b == body)
    }

    /// Whether there are texts to bring back, now or after amending.
    pub fn keeps_texts(&self) -> bool {
        !self.replaced.is_empty() || self.before_amend.as_ref().is_some_and(|r| r.keeps_texts())
    }

    /// A copy without the open list, which is read again anyway.
    pub fn without_list(&self) -> Self {
        Self { picker: None, picked: self.picked.clone(), replaced: self.replaced.clone(), before_amend: self.before_amend.as_ref().map(|r| Box::new(r.without_list())) }
    }

    /// Whether the box holds something that was typed and isn't kept yet.
    fn worth_keeping(&self, text: &Message) -> bool {
        !(text.0.trim().is_empty() && text.1.trim().is_empty()) && self.picked.as_ref() != Some(text) && !self.replaced.contains(text)
    }

    fn pick(&mut self, message: &str, summary: &mut String, body: &mut String) {
        let (s, b) = split_message(message);
        let new = (s.to_owned(), b.to_owned());
        let old = (std::mem::replace(summary, new.0.clone()), std::mem::replace(body, new.1.clone()));
        if old != new && self.worth_keeping(&old) {
            self.replaced.push(old);
        }
        self.picked = Some(new);
    }

    /// Swaps in the text replaced last. What is in the box goes to the end of the line, so pressing on goes round.
    pub fn bring_back(&mut self, summary: &mut String, body: &mut String) {
        let Some(text) = self.replaced.pop() else { return };
        let old = (std::mem::replace(summary, text.0), std::mem::replace(body, text.1));
        if self.worth_keeping(&old) {
            self.replaced.insert(0, old);
        }
        self.picked = None;
    }
}

/// The button and the list it opens. `email` gives the email the user commits with.
pub fn button(ui: &mut egui::Ui, st: &mut Reuse, summary: &mut String, body: &mut String, email: impl Fn() -> String, actions: &mut Vec<Action>) {
    let text = format!("{}  {}", icons::CLOCK_COUNTER_CLOCKWISE, t("Recent messages"));
    let r = ui.add(Button::new(RichText::new(text).size(13.0)).frame(false)).on_hover_text(t("Use the message of an earlier commit again"));
    if r.clicked() {
        st.picker = None;
    }
    let width = 340.0;
    let mut picked = None;
    Popup::menu(&r).close_behavior(PopupCloseBehavior::CloseOnClickOutside).width(width).show(|ui| {
        ui.set_width(width);
        // Always the same height: a popup that grows or shrinks jumps to the other side of the button.
        ui.set_height(40.0 + ROW_H * 6.5);
        let picker = st.picker.get_or_insert_with(|| {
            actions.push(Action::LoadRecentMessages { email: email() });
            Picker::default()
        });
        picked = list(ui, picker);
        if picked.is_some() {
            ui.close();
        }
    });
    if let Some(message) = picked {
        st.pick(&message, summary, body);
    }
}

/// Shown only while there is a text to bring back.
pub fn bring_back_button(ui: &mut egui::Ui, st: &mut Reuse, summary: &mut String, body: &mut String) {
    let Some((s, b)) = st.replaced.last() else { return };
    let text = format!("{}  {}", icons::ARROW_COUNTER_CLOCKWISE, t("Bring back what I had written"));
    let r = ui.add(Button::new(RichText::new(text).size(13.0).color(theme::c().accent)).frame(false));
    if r.on_hover_text(preview(&super::join_message(s, b))).clicked() {
        st.bring_back(summary, body);
    }
}

/// Returns the message that was picked.
fn list(ui: &mut egui::Ui, picker: &mut Picker) -> Option<String> {
    let search = ui.add(TextEdit::singleline(&mut picker.filter).hint_text(t("Search messages")).margin(vec2(8.0, 6.0)).desired_width(f32::INFINITY));
    if !std::mem::replace(&mut picker.focused, true) {
        search.request_focus();
    }
    let enter = search.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter));
    ui.add_space(4.0);
    let dim = |text: &str| RichText::new(text).size(13.0).color(theme::c().text_dim);
    let messages = match &picker.list {
        None => {
            ui.label(dim(t("Loading…")));
            return None;
        }
        Some(Err(e)) => {
            ui.label(RichText::new(e).size(13.0).color(theme::c().red));
            return None;
        }
        Some(Ok(messages)) => messages,
    };
    let shown = matching(messages, &picker.filter);
    if shown.is_empty() {
        ui.label(dim(if messages.is_empty() { t("You haven't committed anything here yet.") } else { t("No matches") }));
    }
    let mut picked = None;
    if enter {
        if picker.filter.trim().is_empty() || shown.is_empty() {
            search.request_focus();
        } else {
            picked = Some(shown[0].message.clone());
        }
    }
    ui.spacing_mut().item_spacing.y = 0.0;
    egui::ScrollArea::vertical().auto_shrink([false, true]).show_rows(ui, ROW_H, shown.len(), |ui, rows| {
        for m in &shown[rows] {
            if row(ui, m) {
                picked = Some(m.message.clone());
            }
        }
    });
    picked
}

fn row(ui: &mut egui::Ui, m: &RecentMessage) -> bool {
    let (rect, resp) = ui.allocate_exact_size(vec2(ui.available_width(), ROW_H), Sense::click());
    let (summary, body) = split_message(&m.message);
    crate::rows::name(&resp, summary);
    let p = ui.painter_at(rect);
    if resp.hovered() {
        p.rect_filled(rect, 4.0, theme::c().row_hover);
    }
    let mut about = theme::fmt_time(m.time);
    if let Some(first) = body.lines().next() {
        about = format!("{about}  ·  {first}");
    }
    for (text, size, color, y) in [(summary, 13.5, theme::c().text, 13.0), (about.as_str(), 11.5, theme::c().text_dim, 29.0)] {
        let line = one_line(&p, text, FontId::proportional(size), color, rect.width() - 16.0);
        p.galley(pos2(rect.left() + 8.0, rect.top() + y - line.size().y / 2.0), line, color);
    }
    resp.on_hover_cursor(egui::CursorIcon::PointingHand).on_hover_text(preview(&m.message)).clicked()
}

/// A message as long as a tooltip can show.
fn preview(message: &str) -> String {
    let lines: Vec<_> = message.lines().take(15).collect();
    let mut text: String = lines.join("\n").chars().take(800).collect();
    if text.len() < message.len() {
        text.push('…');
    }
    text
}

/// Messages that contain `filter` anywhere, in upper or lower case.
fn matching<'a>(messages: &'a [RecentMessage], filter: &str) -> Vec<&'a RecentMessage> {
    let fold = |s: &str| s.chars().flat_map(fold_char).collect::<String>();
    let filter = fold(filter.trim());
    messages.iter().filter(|m| filter.is_empty() || fold(&m.message).contains(&filter)).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn text(s: &str) -> Message {
        (s.to_owned(), String::new())
    }

    #[test]
    fn what_was_typed_is_never_lost_to_a_picked_message() {
        let (mut st, (mut s, mut b)) = (Reuse::default(), text("mine"));
        st.pick("Old one\n\nWhy\n", &mut s, &mut b);
        assert_eq!((s.as_str(), b.as_str()), ("Old one", "Why"));
        // The picked message is in the list anyway, unless it was edited.
        st.pick("Old two", &mut s, &mut b);
        assert_eq!(st.replaced, [text("mine")]);
        s.push_str(", edited");
        st.pick("Old three", &mut s, &mut b);
        assert_eq!(st.replaced, [text("mine"), text("Old two, edited")]);
        let mut seen = Vec::new();
        for _ in 0..3 {
            st.bring_back(&mut s, &mut b);
            seen.push(s.clone());
        }
        assert_eq!(seen, ["Old two, edited", "mine", "Old two, edited"]);
        assert_eq!(st.replaced, [text("mine")]);
    }

    #[test]
    fn an_empty_box_leaves_nothing_to_bring_back() {
        let (mut st, (mut s, mut b)) = (Reuse::default(), text("  "));
        st.pick("Old", &mut s, &mut b);
        assert!(st.replaced.is_empty());
    }

    #[test]
    fn the_draft_and_the_amended_message_are_kept_apart() {
        let (mut st, (mut s, mut b)) = (Reuse::default(), text("mine"));
        st.pick("Old", &mut s, &mut b);
        st.amend_on("Last", "");
        (s, b) = text("Last");
        st.pick("Other", &mut s, &mut b);
        assert!(st.replaced.is_empty(), "the last commit's message wasn't typed here");
        st.amend_off();
        assert_eq!(st.replaced, [text("mine")]);
    }

    #[test]
    fn messages_are_found_by_any_part() {
        let all = ["Fix Işık\n\nRefs: #12", "Other"].map(|m| RecentMessage { message: m.into(), time: 0 });
        assert_eq!(matching(&all, "").len(), 2);
        assert_eq!(matching(&all, " ISIK").len(), 0, "s and ş are different letters");
        assert_eq!(matching(&all, "ışık"), [&all[0]]);
        assert_eq!(matching(&all, "#12"), [&all[0]]);
    }

    #[test]
    fn a_long_message_is_cut_in_the_tooltip() {
        assert_eq!(preview("a\n\nb"), "a\n\nb");
        assert_eq!(preview(&"ş".repeat(5000)).chars().count(), 801);
        assert_eq!(preview(&"x\n".repeat(100)).lines().count(), 15);
    }
}
