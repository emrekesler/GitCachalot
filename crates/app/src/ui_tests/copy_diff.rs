//! Copying text out of a diff.

use eframe::egui::{pos2, vec2, Key, Modifiers};

use super::support::{App, At, Home, Repo};

fn lines(n: usize) -> String {
    (1..=n).map(|i| format!("line {i}\n")).collect()
}

/// Drags over the code from the start of row `from` to the end of row `to`.
fn select_rows(app: &mut App, from: &str, to: &str, right: bool) {
    let (a, b) = (app.item(At::Middle, from).rect, app.item(At::Middle, to).rect);
    let (start, end) = if right { (a.center().x + 30.0, a.right() - 20.0) } else { (a.left() + 30.0, a.center().x - 20.0) };
    app.drag(pos2(start, a.center().y), pos2(end, b.center().y));
}

#[test]
fn copy_text_from_a_diff() {
    let home = Home::new();
    let repo = Repo::new("copy");
    repo.commit("long.txt", &lines(30), "Long");
    let changed = lines(30).replace("line 15\n", "\tline 15\n").replace("line 16\n", "LINE 16\nextra\n");
    repo.commit("long.txt", &changed, "Shout");
    let mut app = home.open(&[&repo]);
    app.click_at(At::Panel, "long.txt");

    // Split: only the side the drag started on; a line without a counterpart leaves nothing on the other one.
    select_rows(&mut app, "line 14", "line 17", true);
    app.copy_shortcut();
    assert_eq!(app.copied(), "line 14\n\tline 15\nLINE 16\nextra\nline 17");
    select_rows(&mut app, "line 17", "line 14", false);
    app.copy_shortcut();
    assert_eq!(app.copied(), "\nline 15\nline 16\n", "upwards, from the start of line 17 to the end of line 14");
}

#[test]
fn copying_from_a_diff_leaves_the_rest_alone() {
    let home = Home::new();
    let repo = Repo::new("copy-wip");
    repo.commit("long.txt", &lines(30), "Long");
    repo.write("long.txt", &lines(30).replace("line 16\n", "line 16\nadded a\nadded b\n"));
    let mut app = home.open(&[&repo]);
    app.click_at(At::Panel, "long.txt");
    let first = app.fields(At::Panel).len() - 2;
    app.fill(At::Panel, first, "My message");

    // The commit box had the focus; the drag must not select lines for staging either.
    select_rows(&mut app, "added a", "added b", true);
    app.sees_not("Stage 1 lines");
    app.copy_shortcut();
    assert_eq!(app.copied(), "added a\nadded b");
    app.sees("My message");
    // Read again without a change.
    app.refresh();
    let copy = format!("Copy {}", crate::diff_select::SHORTCUT);
    app.menu(At::Middle, "line 17", &[&copy]);
    assert_eq!(app.copied(), "added a\nadded b");

    // A plain click still selects the line for staging, and ends the selection of text.
    app.click_at(At::Middle, "added b");
    app.sees("Stage 1 lines");
    app.copy_shortcut();
    assert!(app.copied_nothing());

    // So does a click elsewhere, for example into a text box.
    select_rows(&mut app, "added a", "added b", true);
    app.fill(At::Panel, first, "Other");
    app.copy_shortcut();
    app.click_at(At::Middle, "line 17");
    app.copy_shortcut();
    assert!(app.copied_nothing());

    let row = app.item(At::Middle, "added a").rect;
    app.menu_pos(row.center() + vec2(60.0, 0.0), &["Copy line"]);
    assert_eq!(app.copied(), "added a");
    // On the left there is no line to copy.
    app.menu_pos(pos2(row.left() + 100.0, row.center().y), &[]);
    let off = |app: &mut App, text: &str| !app.item(At::Any, text).enabled;
    assert!(off(&mut app, &copy) && off(&mut app, "Copy line"));
    app.key(Modifiers::NONE, Key::Escape);

    app.click("Inline");
    let row = app.item(At::Middle, "added a").rect;
    let next = app.item(At::Middle, "added b").rect.left_center();
    app.drag(pos2(row.left() + 20.0, row.center().y), next + vec2(20.0, 0.0));
    app.copy_shortcut();
    assert_eq!(app.copied(), "added a\n", "a whole line");
    // Another view has other rows.
    app.click("Split");
    app.copy_shortcut();
    assert!(app.copied_nothing());
}
