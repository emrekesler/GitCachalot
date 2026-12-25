//! Adding co-authors to a commit message as `Co-authored-by: Name <email>` lines. The message text itself holds
//! them: the button only adds and removes lines, so whatever is typed by hand counts too.

use std::collections::HashSet;

use eframe::egui::{self, pos2, vec2, Align2, Button, FontId, Key, Popup, PopupCloseBehavior, Rect, RichText, Sense, TextEdit};
use gc_git::{Oid, RepoSnapshot};

use super::co_authors;
use crate::avatar::{self, Avatars};
use crate::commit_search::fold_char;
use crate::i18n::t;
use crate::profile::Profile;
use crate::theme::{self, icons};
use crate::tf;

const ROW_H: f32 = 38.0;

#[derive(Debug, Clone, PartialEq)]
struct Person {
    name: String,
    email: String,
    /// One of their commits, for the avatar; zero if there is none.
    commit: Oid,
}

impl Person {
    fn new((name, email): (String, String)) -> Self {
        Self { name, email, commit: Oid::ZERO_SHA1 }
    }
}

/// The open list. Built when it opens, so rows don't move under the pointer.
pub struct Picker {
    filter: String,
    people: Vec<Person>,
    /// Fixed while open: a popup that shrinks with the filter jumps to the other side of the button.
    height: f32,
    focus: bool,
}

/// The email new commits are made with: the profile's identity, otherwise git's own setting.
pub fn my_email(profile: &Profile, snap: &RepoSnapshot) -> String {
    let (name, email) = (profile.git_name.trim(), profile.git_email.trim());
    if name.is_empty() || email.is_empty() { gc_git::user_email(&snap.workdir).unwrap_or_default() } else { email.to_owned() }
}

/// The button below a commit message and the list it opens. `author` gives the email of the commit's author, who
/// isn't offered.
pub fn button(ui: &mut egui::Ui, picker: &mut Option<Picker>, body: &mut String, snap: &RepoSnapshot, author: impl Fn() -> String, avatars: &mut Avatars) {
    let added = co_authors(body).1;
    let label = if added.is_empty() { t("Add co-author").to_owned() } else { format!("{} ({})", t("Co-authors"), added.len()) };
    let mut r = ui.add(Button::new(RichText::new(format!("{}  {label}", icons::USERS)).size(13.0)).frame(false));
    if !added.is_empty() {
        let names: Vec<_> = added.iter().map(|(name, email)| format!("{name} <{email}>")).collect();
        r = r.on_hover_text(names.join("\n"));
    }
    let build = || {
        let people = people(snap, &author(), added);
        let height = 40.0 + ROW_H * (people.len() as f32).clamp(2.0, 6.5);
        Picker { filter: String::new(), people, height, focus: true }
    };
    if r.clicked() {
        *picker = None;
    }
    let width = 300.0;
    Popup::menu(&r).close_behavior(PopupCloseBehavior::CloseOnClickOutside).width(width).show(|ui| {
        ui.set_width(width);
        let picker = picker.get_or_insert_with(build);
        ui.set_height(picker.height);
        list(ui, picker, body, avatars);
    });
}

fn list(ui: &mut egui::Ui, picker: &mut Picker, body: &mut String, avatars: &mut Avatars) {
    let search = ui.add(TextEdit::singleline(&mut picker.filter).hint_text(t("Search, or type Name <email>")).margin(vec2(8.0, 6.0)).desired_width(f32::INFINITY));
    if std::mem::take(&mut picker.focus) {
        search.request_focus();
    }
    ui.add_space(4.0);
    let typed = parse_person(&picker.filter).filter(|(_, email)| !picker.people.iter().any(|p| same(&p.email, email)));
    let shown = matching(&picker.people, &picker.filter);
    let enter = search.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter));
    if enter {
        search.request_focus();
    }

    let mut new = None;
    if let Some((name, email)) = &typed {
        let text = tf!("Add {person}", person = format!("{name} <{email}>"));
        if ui.add(Button::new(text).truncate()).clicked() || enter {
            new = typed.clone();
        }
    }
    let mut toggle = None;
    // Enter only ever adds; the first match may already be on the commit.
    if enter && typed.is_none() && !picker.filter.trim().is_empty() {
        toggle = shown.first().copied().filter(|&i| !has(body, &picker.people[i].email));
        if toggle.is_some() {
            picker.filter.clear();
        }
    }
    if shown.is_empty() && typed.is_none() {
        let text = if picker.people.is_empty() { t("No other authors in the loaded commits.") } else { t("No matches") };
        ui.label(RichText::new(text).size(13.0).color(theme::c().text_dim));
    }
    ui.spacing_mut().item_spacing.y = 0.0;
    egui::ScrollArea::vertical().auto_shrink([false, true]).show_rows(ui, ROW_H, shown.len(), |ui, rows| {
        for &i in &shown[rows] {
            let p = &picker.people[i];
            if person_row(ui, p, has(body, &p.email), avatars) {
                toggle = Some(i);
            }
        }
    });

    if new.is_some() || toggle.is_some() {
        // A click took the focus away; keep it here so typing goes on in the search.
        search.request_focus();
    }
    if let Some(person) = new {
        *body = add(body, &person.0, &person.1);
        picker.people.insert(0, Person::new(person));
        picker.filter.clear();
    } else if let Some(i) = toggle {
        let p = &picker.people[i];
        *body = if has(body, &p.email) { remove(body, &p.email) } else { add(body, &p.name, &p.email) };
    }
}

/// Returns whether it was clicked.
fn person_row(ui: &mut egui::Ui, person: &Person, on: bool, avatars: &mut Avatars) -> bool {
    let (rect, resp) = ui.allocate_exact_size(vec2(ui.available_width(), ROW_H), Sense::click());
    crate::rows::name(&resp, &format!("{} <{}>", person.name, person.email));
    let p = ui.painter_at(rect);
    if resp.hovered() {
        p.rect_filled(rect, 4.0, theme::c().row_hover);
    }
    let url = avatars.url(ui.ctx(), &person.email, person.commit);
    avatar::paint(ui, Rect::from_center_size(rect.left_center() + vec2(18.0, 0.0), vec2(24.0, 24.0)), url.as_deref(), &person.name, theme::c().accent);
    if on {
        p.text(rect.right_center() - vec2(8.0, 0.0), Align2::RIGHT_CENTER, icons::CHECK, FontId::proportional(15.0), theme::c().green);
    }
    let x = rect.left() + 38.0;
    let clip = p.with_clip_rect(Rect::from_x_y_ranges(x..=rect.right() - 28.0, rect.y_range()));
    clip.text(pos2(x, rect.top() + 12.0), Align2::LEFT_CENTER, &person.name, FontId::proportional(13.5), theme::c().text);
    clip.text(pos2(x, rect.top() + 28.0), Align2::LEFT_CENTER, &person.email, FontId::proportional(11.5), theme::c().text_dim);
    resp.on_hover_text(format!("{} <{}>", person.name, person.email)).clicked()
}

fn same(a: &str, b: &str) -> bool {
    a.trim().to_lowercase() == b.trim().to_lowercase()
}

/// Everyone who can be picked: those already in the message, then the authors of the loaded commits, newest first.
fn people(snap: &RepoSnapshot, author: &str, added: Vec<(String, String)>) -> Vec<Person> {
    let mut seen = HashSet::from([author.trim().to_lowercase()]);
    let authors = snap.commits.iter().filter(|c| !c.is_wip()).map(|c| Person { name: c.author.trim().into(), email: c.email.trim().into(), commit: c.id });
    // Someone in the message stays removable even if they are the author.
    let mut out: Vec<Person> = Vec::new();
    for p in added.into_iter().map(Person::new) {
        if !out.iter().any(|o| same(&o.email, &p.email)) {
            seen.insert(p.email.to_lowercase());
            out.push(p);
        }
    }
    out.extend(authors.filter(|p| !p.name.is_empty() && !p.email.is_empty() && seen.insert(p.email.to_lowercase())));
    out
}

/// Indexes of the people whose name or email contains `filter`. A full `Name <email>` finds the email, whatever
/// the name.
fn matching(people: &[Person], filter: &str) -> Vec<usize> {
    let fold = |s: &str| s.chars().flat_map(fold_char).collect::<String>();
    let filter = parse_person(filter).map_or_else(|| fold(filter.trim()), |(_, email)| fold(&format!("<{email}>")));
    (0..people.len()).filter(|&i| fold(&format!("{} <{}>", people[i].name, people[i].email)).contains(&filter)).collect()
}

/// `Name <email>` typed by hand.
fn parse_person(text: &str) -> Option<(String, String)> {
    let (name, email) = text.trim().strip_suffix('>')?.split_once('<')?;
    let (name, email) = (name.trim(), email.trim());
    let (user, host) = email.split_once('@')?;
    let ok = !name.is_empty() && !name.contains('>') && !user.is_empty() && !host.is_empty() && !email.contains(|c: char| c.is_whitespace() || "<>".contains(c));
    ok.then(|| (name.to_owned(), email.to_owned()))
}

fn has(body: &str, email: &str) -> bool {
    co_authors(body).1.iter().any(|(_, e)| same(e, email))
}

/// Where the trailers at the end of the message start; the end of the text if there are none.
fn trailers_start(lines: &[&str]) -> usize {
    let end = lines.iter().rposition(|l| !l.trim().is_empty()).map_or(0, |i| i + 1);
    let start = lines[..end].iter().rposition(|l| l.trim().is_empty()).map_or(0, |i| i + 1);
    let trailer = |l: &str| {
        l.starts_with("(cherry picked from commit ")
            || l.split_once(':').is_some_and(|(key, value)| {
                !key.is_empty() && key.chars().all(|c| c.is_ascii_alphanumeric() || c == '-') && !value.starts_with("//")
            })
    };
    let block = &lines[start..end];
    // An indented line continues the trailer above it.
    let all = block.iter().enumerate().all(|(i, l)| trailer(l) || (i > 0 && l.starts_with([' ', '\t'])));
    if all { start } else { end }
}

/// Git and the hosting sites only read trailers from the last paragraph, so the line joins the trailers there or
/// starts a paragraph of its own.
pub fn add(body: &str, name: &str, email: &str) -> String {
    if has(body, email) {
        return body.to_owned();
    }
    let body = body.trim_end();
    let lines: Vec<_> = body.lines().collect();
    let gap = match () {
        _ if body.is_empty() => "",
        _ if trailers_start(&lines) < lines.len() => "\n",
        _ => "\n\n",
    };
    format!("{body}{gap}Co-authored-by: {name} <{email}>")
}

fn remove(body: &str, email: &str) -> String {
    let kept: Vec<_> = body.lines().filter(|l| !has(l, email)).collect();
    kept.join("\n").trim_end().to_owned()
}

/// Moves `Co-authored-by` lines that ended up above other text (a description typed after picking someone) to the
/// end, where they count. `original` is the text of the commit being rewritten; if it wasn't edited, it stays as is.
pub fn place(body: &str, original: Option<&str>) -> String {
    let lines: Vec<_> = body.lines().collect();
    let start = trailers_start(&lines);
    // Indented lines are quotes.
    let misplaced = |i: usize| i < start && !lines[i].starts_with([' ', '\t']) && !co_authors(lines[i]).1.is_empty();
    if original == Some(body) || !(0..start).any(misplaced) {
        return body.to_owned();
    }
    let rest: Vec<_> = (0..lines.len()).filter(|&i| !misplaced(i)).map(|i| lines[i]).collect();
    let rest = rest.join("\n").trim_start_matches('\n').to_owned();
    (0..start).filter(|&i| misplaced(i)).flat_map(|i| co_authors(lines[i]).1).fold(rest, |text, (name, email)| add(&text, &name, &email))
}

#[cfg(test)]
mod tests {
    use super::*;

    const ADA: &str = "Co-authored-by: Ada <ada@x.com>";

    #[test]
    fn a_co_author_joins_the_trailers_or_starts_a_paragraph() {
        let add = |body| add(body, "Ada", "ada@x.com");
        assert_eq!(add(""), ADA);
        assert_eq!(add(" \n"), ADA);
        assert_eq!(add("Why\n"), format!("Why\n\n{ADA}"));
        assert_eq!(add("Why\n\nSigned-off-by: Bo <bo@x.com>\n"), format!("Why\n\nSigned-off-by: Bo <bo@x.com>\n{ADA}"));
        assert_eq!(add("Why\n\n(cherry picked from commit 1a2b)"), format!("Why\n\n(cherry picked from commit 1a2b)\n{ADA}"));
        assert_eq!(add("See:\nhttps://x.com/1"), format!("See:\nhttps://x.com/1\n\n{ADA}"));
        // Already there, in another letter case.
        assert_eq!(add("co-authored-by: A <ADA@x.com>"), "co-authored-by: A <ADA@x.com>");
    }

    #[test]
    fn removing_a_co_author_leaves_the_rest() {
        let body = format!("Why\n\n{ADA}\nCo-authored-by: Bo <bo@x.com>");
        assert_eq!(remove(&body, "ADA@x.com"), "Why\n\nCo-authored-by: Bo <bo@x.com>");
        assert_eq!(remove(&add("Why", "Ada", "ada@x.com"), "ada@x.com"), "Why");
    }

    #[test]
    fn co_authors_above_the_description_move_to_the_end() {
        let end = format!("Why\n\n{ADA}");
        assert_eq!(place(&format!("{ADA}\nWhy"), None), end);
        assert_eq!(place(&format!("{ADA}\n\nWhy"), None), end);
        assert_eq!(place(&format!("{ADA}\n\nWhy\n\n{ADA}"), None), end, "listed once");
        let signed = format!("{ADA}\nWhy\n\nSigned-off-by: Bo <bo@x.com>");
        assert_eq!(place(&signed, None), format!("Why\n\nSigned-off-by: Bo <bo@x.com>\n{ADA}"));
        for fine in [end.as_str(), "", "Why\n", "  Co-authored-by: Ada <ada@x.com>\n\nis how it looks"] {
            assert_eq!(place(fine, None), fine);
        }
        let old = format!("{ADA}\nWhy");
        assert_eq!(place(&old, Some(&old)), old, "an unedited message isn't touched");
        assert_eq!(place(&old, Some("Why")), end);
    }

    #[test]
    fn typed_people_need_a_name_and_an_email() {
        assert_eq!(parse_person(" Ada Lovelace <ada@x.com> "), Some(("Ada Lovelace".into(), "ada@x.com".into())));
        for bad in ["", "Ada", "Ada <ada>", "<ada@x.com>", "Ada <ada@x.com", "Ada <a da@x.com>", "A > <ada@x.com>", "Ada <@x.com>", "Ada <a<b@x.com>"] {
            assert_eq!(parse_person(bad), None, "{bad}");
        }
    }

    #[test]
    fn people_are_found_by_name_or_email() {
        let person = |name: &str, email: &str| Person::new((name.into(), email.into()));
        let all = [person("Işık İnce", "isik@x.com"), person("Bo", "bo@y.com")];
        assert_eq!(matching(&all, ""), [0, 1]);
        assert_eq!(matching(&all, "ince"), [0]);
        assert_eq!(matching(&all, "Y.COM"), [1]);
        assert!(matching(&all, "zoe").is_empty());
        assert_eq!(matching(&all, "Robert <bo@y.com>"), [1]);
        assert!(matching(&all, "Someone else <o@y.com>").is_empty());
    }

    #[test]
    fn authors_are_listed_once_and_without_the_commits_own() {
        let dir = std::env::temp_dir().join(format!("gc-co-author-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        gc_git::init_repo(&dir, &Default::default()).unwrap();
        for (i, (name, email)) in [("Me", "me@x.com"), ("Bo", "bo@x.com"), ("Ada", "ada@x.com"), ("Bobby", "BO@x.com")].iter().enumerate() {
            std::fs::write(dir.join("f.txt"), i.to_string()).unwrap();
            let env = gc_git::GitEnv { identity: Some((name.to_string(), email.to_string())), ..Default::default() };
            gc_git::run_op(&dir, &env, &gc_git::Op::Commit { message: "x".into(), amend: false, all: true }).unwrap();
        }
        std::fs::write(dir.join("f.txt"), "uncommitted").unwrap();
        // Git itself sees the lines as trailers, in a message without a description too.
        for body in ["", "Why", "Why\n\nRefs: #1"] {
            let message = crate::panel::join_message("x", &add(&add(body, "Ada", "ada@x.com"), "Işık", "isik@x.com"));
            let mut cmd = gc_git::GitEnv::default().command(&dir, false);
            cmd.args(["interpret-trailers", "--parse"]);
            let out = gc_git::run(cmd, Some(message.as_bytes())).unwrap().stdout;
            assert!(out.ends_with(&format!("{ADA}\nCo-authored-by: Işık <isik@x.com>\n")), "{message:?}: {out}");
        }
        let snap = gc_git::load(&dir, 100).unwrap();
        let names = |author: &str, added: &[(&str, &str)]| {
            let added = added.iter().map(|(n, e)| (n.to_string(), e.to_string())).collect();
            people(&snap, author, added).into_iter().map(|p| p.name).collect::<Vec<_>>()
        };
        assert_eq!(names("ME@x.com", &[]), ["Bobby", "Ada"]);
        assert_eq!(names("me@x.com", &[("Zoe", "zoe@x.com"), ("A.", "ada@x.com"), ("Zoe", "ZOE@x.com")]), ["Zoe", "A.", "Bobby"]);
        assert_eq!(names("me@x.com", &[("Me", "me@x.com")]), ["Me", "Bobby", "Ada"]);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn enter_adds_and_a_click_toggles() {
        let ctx = egui::Context::default();
        let mut avatars = Avatars::new();
        let mut picker = Picker { filter: String::new(), people: vec![Person::new(("Ada".into(), "ada@users.noreply.github.com".into()))], height: 0.0, focus: true };
        let mut body = "Why".to_owned();
        let mut frame = |events: Vec<egui::Event>| {
            let input = egui::RawInput { screen_rect: Some(Rect::from_min_size(egui::Pos2::ZERO, vec2(300.0, 600.0))), events, ..Default::default() };
            let mut list_top = 0.0;
            ctx.run_ui(input, |ui| {
                list(ui, &mut picker, &mut body, &mut avatars);
                list_top = ui.min_rect().bottom() - ROW_H / 2.0;
            })
            .drop_without_applying_deltas();
            (body.clone(), list_top)
        };
        let enter = || [true, false].map(|pressed| egui::Event::Key { key: Key::Enter, physical_key: None, pressed, repeat: false, modifiers: Default::default() }).to_vec();
        let ada = "Why\n\nCo-authored-by: Ada <ada@users.noreply.github.com>";
        frame(vec![]);
        frame(vec![]);
        assert_eq!(frame(enter()).0, "Why", "Enter without a filter adds no one");
        frame(vec![egui::Event::Text("ad".into())]);
        assert_eq!(frame(enter()).0, ada);
        frame(vec![egui::Event::Text("ad".into())]);
        assert_eq!(frame(enter()).0, ada, "Enter doesn't take anyone off");
        frame(vec![egui::Event::Text("a Bo <1+bo@users.noreply.github.com>".into())]);
        let (both, _) = frame(enter());
        assert_eq!(both, format!("{ada}\nCo-authored-by: ada Bo <1+bo@users.noreply.github.com>"));
        // The last row is Ada: people typed by hand go to the top.
        let y = frame(vec![]).1;
        let click = |pressed| egui::Event::PointerButton { pos: pos2(100.0, y), button: egui::PointerButton::Primary, pressed, modifiers: Default::default() };
        frame(vec![egui::Event::PointerMoved(pos2(100.0, y))]);
        frame(vec![click(true)]);
        assert_eq!(frame(vec![click(false)]).0, "Why\n\nCo-authored-by: ada Bo <1+bo@users.noreply.github.com>");
    }
}
