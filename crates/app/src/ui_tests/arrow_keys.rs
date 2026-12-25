//! Moving through commits and files with ↑ and ↓.

use eframe::egui::{Key, Modifiers};

use super::support::{App, At, Home, Repo};

fn down(app: &mut App) {
    app.key(Modifiers::NONE, Key::ArrowDown);
}

fn up(app: &mut App) {
    app.key(Modifiers::NONE, Key::ArrowUp);
}

/// Whether this file is open: the sidebar gives way to the diff, whose title starts there.
fn shows(app: &App, file: &str) -> bool {
    app.has(At::Sidebar, file)
}

fn numbered(name: &str, n: usize) -> Repo {
    let repo = Repo::new(name);
    for i in 1..=n {
        repo.commit("n.txt", &i.to_string(), &format!("Number {i}"));
    }
    repo
}

#[test]
fn walk_through_the_commits() {
    for (classic, name) in [(false, "arrows"), (true, "arrows-classic")] {
        let home = Home::new();
        let repo = numbered(name, 60);
        repo.write("n.txt", "changed\n");
        let mut app = home.open_with(&[&repo], &format!("[ui]\nclassic_graph = {classic}"));
        up(&mut app);
        assert!(app.has(At::Panel, "Stage All Changes"), "already at the top");
        down(&mut app);
        assert!(app.has(At::Panel, "Number 60"));
        down(&mut app);
        assert!(app.has(At::Panel, "Number 59"));
        up(&mut app);
        up(&mut app);
        assert!(app.has(At::Panel, "Stage All Changes"), "back on the uncommitted changes");

        assert!(!app.has(At::Middle, "Number 10"));
        for _ in 0..51 {
            down(&mut app);
        }
        app.steps(10);
        assert!(app.has(At::Panel, "Number 10"));
        assert!(app.has(At::Middle, "Number 10"), "the graph follows");
        assert!(!app.has(At::Middle, "Number 60"));
        for _ in 0..20 {
            down(&mut app);
        }
        assert!(app.has(At::Panel, "First"), "stops at the last commit");
        for _ in 0..61 {
            up(&mut app);
        }
        app.steps(10);
        assert!(app.has(At::Middle, "Number 60") && app.has(At::Panel, "Stage All Changes"));
    }
}

#[test]
fn extend_a_range_with_shift() {
    let home = Home::new();
    let repo = numbered("arrows-shift", 5);
    repo.write("n.txt", "changed\n");
    let mut app = home.open(&[&repo]);
    app.click_at(At::Middle, "Number 4");
    app.key(Modifiers::SHIFT, Key::ArrowDown);
    app.sees("2 commits selected");
    app.key(Modifiers::SHIFT, Key::ArrowDown);
    app.sees("3 commits selected");
    app.key(Modifiers::SHIFT, Key::ArrowUp);
    app.sees("2 commits selected");
    app.key(Modifiers::SHIFT, Key::ArrowUp);
    app.sees_not("commits selected");
    assert!(app.has(At::Panel, "Number 4"));
    app.key(Modifiers::SHIFT, Key::ArrowUp);
    app.sees("2 commits selected");
    app.key(Modifiers::SHIFT, Key::ArrowUp);
    app.sees("2 commits selected");
    // Without Shift it goes on from the end that moved.
    app.key(Modifiers::SHIFT, Key::ArrowDown);
    app.key(Modifiers::SHIFT, Key::ArrowDown);
    app.key(Modifiers::SHIFT, Key::ArrowDown);
    app.sees("3 commits selected");
    down(&mut app);
    app.sees_not("commits selected");
    assert!(app.has(At::Panel, "Number 1"));
}

#[test]
fn walk_through_the_files_of_a_commit() {
    let home = Home::new();
    let repo = Repo::new("arrow-files");
    repo.write("src/deep/one.rs", "1\n");
    repo.write("src/two.rs", "2\n");
    repo.write("z.txt", "z\n");
    repo.git(&["add", "-A"]);
    repo.git(&["commit", "-q", "-m", "Files"]);
    let mut app = home.open(&[&repo]);
    app.click_at(At::Panel, "one.rs");
    down(&mut app);
    assert!(shows(&app, "two.rs"));
    down(&mut app);
    down(&mut app);
    assert!(shows(&app, "z.txt"), "stops at the last file");
    up(&mut app);
    assert!(shows(&app, "two.rs"));

    // Only what the panel shows.
    app.click_at(At::Panel, "deep");
    up(&mut app);
    assert!(shows(&app, "two.rs"));
    app.click_at(At::Panel, "deep");

    // With the panel hidden, it stays hidden.
    app.click("Expand diff");
    app.steps(10);
    assert!(!app.has(At::Panel, "z.txt"));
    down(&mut app);
    app.steps(10);
    assert!(shows(&app, "z.txt") && app.has(At::Any, "Show details panel"));
    app.click("Show details panel");

    // The history of a file is not left by accident.
    app.click("History");
    up(&mut app);
    assert!(shows(&app, "z.txt"));
    app.click("Close diff");
    down(&mut app);
    assert!(app.has(At::Panel, "First"), "without a diff they move in the graph");
}

#[test]
fn walk_through_the_uncommitted_changes() {
    let home = Home::new();
    let repo = Repo::new("arrow-wip");
    repo.write("a.txt", "staged\n");
    repo.git(&["add", "a.txt"]);
    repo.write("a.txt", "unstaged\n");
    repo.write("b.txt", "new\n");
    repo.write("c.txt", "new\n");
    let mut app = home.open(&[&repo]);
    app.click_at(At::Panel, "b.txt");
    app.hover(At::Panel, "b.txt");
    app.click_at(At::Panel, "Stage File");
    assert_eq!(repo.status(), "MM a.txt\nA  b.txt\n?? c.txt");
    down(&mut app);
    assert!(shows(&app, "a.txt") && app.has(At::Middle, "Unstaged"), "from the top once the file moved");
    down(&mut app);
    assert!(shows(&app, "c.txt"));
    down(&mut app);
    assert!(shows(&app, "a.txt") && app.has(At::Middle, "Staged"));
}

#[test]
fn walk_through_the_files_of_a_comparison() {
    let home = Home::new();
    let repo = numbered("arrow-compare", 1);
    repo.write("m.txt", "m\n");
    repo.git(&["add", "-A"]);
    let mut app = home.open(&[&repo]);
    app.menu(At::Middle, "First", &["Compare with current files"]);
    down(&mut app);
    assert!(app.has(At::Panel, "m.txt") && app.has(At::Panel, "n.txt"), "the comparison stays open");
    app.click_at(At::Panel, "m.txt");
    down(&mut app);
    assert!(shows(&app, "n.txt"));
}

#[test]
fn arrows_are_ignored_where_they_mean_something_else() {
    let home = Home::new();
    let repo = numbered("arrow-focus", 3);
    repo.write("n.txt", "changed\n");
    let mut app = home.open(&[&repo]);
    app.fill(At::Panel, 0, "Draft");
    down(&mut app);
    assert!(app.has(At::Panel, "Stage All Changes"), "the cursor is in the commit message");

    app.click_at(At::Middle, "Number 3");
    app.menu(At::Middle, "Number 3", &["Create branch here…"]);
    down(&mut app);
    app.click("Cancel");
    assert!(app.has(At::Panel, "Number 3"), "a dialog was open");

    app.click("Click to edit the commit message");
    app.fill(At::Panel, 0, "Better");
    app.click_at(At::Panel, "1 modified");
    down(&mut app);
    assert!(app.has(At::Panel, "Update message"), "the edited message stays");
}
