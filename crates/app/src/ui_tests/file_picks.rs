//! Picking several uncommitted files with Ctrl and Shift.

use eframe::egui::{Key, Modifiers};

use super::support::{App, At, Home, Repo};

fn ctrl(app: &mut App, file: &str) {
    app.click_with(At::Panel, file, Modifiers::COMMAND);
}

fn shift(app: &mut App, file: &str) {
    app.click_with(At::Panel, file, Modifiers::SHIFT);
}

/// `a.txt` is changed; `b.txt`, `src/c.txt` and `src/d [1].txt` are new. The tree shows the folder first.
fn changed(name: &str) -> Repo {
    let repo = Repo::new(name);
    repo.write("a.txt", "two\n");
    for path in ["b.txt", "src/c.txt", "src/d [1].txt"] {
        repo.write(path, "new\n");
    }
    repo
}

fn staged(repo: &Repo) -> Vec<String> {
    repo.git(&["diff", "--cached", "--name-only"]).lines().map(str::to_owned).collect()
}

#[test]
fn stage_and_unstage_the_picked_files() {
    let home = Home::new();
    let repo = changed("picks-stage");
    let mut app = home.open(&[&repo]);
    ctrl(&mut app, "a.txt");
    app.sees("Stage All Changes");
    app.sees("Stage all 4 files and commit");
    ctrl(&mut app, "d [1].txt");
    assert!(!app.has(At::Sidebar, "d [1].txt"), "picking doesn't open the file");
    app.click_at(At::Panel, "Stage 2 files");
    assert_eq!(staged(&repo), ["a.txt", "src/d [1].txt"]);
    app.sees("Stage All Changes");

    // A range within the list, the last one is taken out again.
    ctrl(&mut app, "c.txt");
    shift(&mut app, "b.txt");
    app.sees("Stage 2 files");
    ctrl(&mut app, "b.txt");
    app.sees("Stage All Changes");

    // Picking in the other list starts over there.
    ctrl(&mut app, "d [1].txt");
    app.sees("Unstage All");
    shift(&mut app, "a.txt");
    app.menu(At::Panel, "a.txt", &["Copy paths"]);
    assert_eq!(app.copied(), "a.txt\nsrc/d [1].txt");
    app.click_at(At::Panel, "Unstage 2 files");
    assert_eq!(staged(&repo), [""; 0]);
    assert_eq!(repo.read("a.txt"), "two\n");
}

#[test]
fn discard_the_picked_files() {
    let home = Home::new();
    let repo = changed("picks-discard");
    let mut app = home.open(&[&repo]);
    // The open file is the first one.
    app.click_at(At::Panel, "a.txt");
    ctrl(&mut app, "c.txt");
    app.menu(At::Panel, "c.txt", &["Discard changes in 2 files…"]);
    app.sees("(changed files: 1, untracked files that will be deleted: 1)");
    app.click("Cancel");
    assert_eq!(repo.read("a.txt"), "two\n");
    assert!(repo.dir.join("src/c.txt").exists());

    app.menu(At::Panel, "c.txt", &["Discard changes in 2 files…"]);
    app.click("Discard");
    assert_eq!(repo.read("a.txt"), "one\n");
    assert_eq!(repo.git(&["status", "--porcelain", "-uall"]), "?? b.txt\n?? \"src/d [1].txt\"");
}

#[test]
fn only_files_on_screen_stay_picked() {
    let home = Home::new();
    let repo = changed("picks-hidden");
    let mut app = home.open(&[&repo]);
    let pick = |app: &mut App| {
        ctrl(app, "c.txt");
        shift(app, "b.txt");
        app.sees("Stage 4 files");
    };
    pick(&mut app);
    app.click_at(At::Panel, "src");
    app.sees("Stage 2 files");
    app.click_at(At::Panel, "src");
    app.sees("Stage 2 files");
    app.key(Modifiers::NONE, Key::Escape);
    app.sees("Stage All Changes");

    pick(&mut app);
    app.fill(At::Panel, 0, "src");
    app.sees("Stage 2 files");
    app.click_at(At::Panel, "Clear filter");
    app.sees("Stage 2 files");

    // The menu of another file is about that one.
    app.menu(At::Panel, "a.txt", &["Discard changes…"]);
    app.sees("The changes in a.txt");
    app.click("Cancel");

    app.click_at(At::Panel, "a.txt");
    app.sees("Stage All Changes");
    pick(&mut app);
    app.key(Modifiers::NONE, Key::ArrowDown);
    app.sees("Stage All Changes");
    app.click("Close diff");
    pick(&mut app);
    app.click_at(At::Middle, "First");
    app.click_nth(At::Middle, "// Changes", 0);
    app.sees("Stage All Changes");
}

#[test]
fn conflicts_are_not_picked() {
    let home = Home::new();
    let repo = Repo::new("picks-conflict");
    repo.git(&["switch", "-qc", "other"]);
    repo.commit("a.txt", "theirs\n", "Theirs");
    repo.git(&["switch", "-q", "main"]);
    repo.commit("a.txt", "ours\n", "Ours");
    repo.try_git(&["merge", "other"]).unwrap_err();
    repo.write("b.txt", "new\n");
    repo.write("c.txt", "new\n");
    let mut app = home.open(&[&repo]);
    ctrl(&mut app, "b.txt");
    shift(&mut app, "c.txt");
    app.sees("Stage 2 files");
    app.sees("Mark All Resolved");
    ctrl(&mut app, "a.txt");
    app.sees("Save and mark resolved");
    app.sees("Stage All Changes");
}
