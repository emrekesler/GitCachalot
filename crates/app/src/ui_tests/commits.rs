//! Staging, committing, changing history, conflicts and stashes.

use eframe::egui::{vec2, Key, Modifiers};

use super::support::{App, At, Home, Repo};

fn lines(n: usize) -> String {
    (1..=n).map(|i| format!("line {i}\n")).collect()
}

#[test]
fn stage_commit_and_amend() {
    let home = Home::new();
    let repo = Repo::new("commit");
    repo.write("a.txt", "two\n");
    repo.write("new.txt", "new\n");
    let mut app = home.open(&[&repo]);
    app.hover(At::Panel, "a.txt");
    app.click("Stage File");
    assert_eq!(repo.status(), "M  a.txt\n?? new.txt");
    app.commit("Change a", "Commit changes to 1 files");
    app.done("Commit done");
    assert_eq!(repo.git(&["show", "--format=%an <%ae>", "--name-only", "HEAD"]), "Tester <tester@example.com>\n\na.txt");
    assert_eq!(repo.status(), "?? new.txt");

    app.click_at(At::Panel, "Stage All Changes");
    app.click_nth(At::Panel, "Amend previous commit", 0);
    app.fill(At::Panel, 0, "Change a, add new");
    app.click_nth(At::Panel, "Amend previous commit", 1);
    assert_eq!(repo.log("main"), ["Change a, add new", "First"]);
    assert_eq!(repo.status(), "");

    // The commit's changes come back staged.
    app.undo();
    assert_eq!(repo.log("main"), ["Change a", "First"]);
    assert_eq!(repo.status(), "A  new.txt");
}

#[test]
fn commit_everything_at_once() {
    let home = Home::new();
    let repo = Repo::empty("first");
    repo.write("a.txt", "one\n");
    let mut app = home.open(&[&repo]);
    app.commit("Start", "Stage Changes to Commit");
    assert_eq!(repo.log("main"), ["Start"]);
    assert_eq!(repo.status(), "");
}

/// Installs a hook; git for Windows runs it with its own `sh`.
fn hook(repo: &Repo, name: &str, script: &str) {
    // A hooks folder set for the whole computer would be used instead.
    repo.git(&["config", "core.hooksPath", ".git/hooks"]);
    let path = format!(".git/hooks/{name}");
    repo.write(&path, &format!("#!/bin/sh\n{script}\n"));
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(repo.dir.join(path), std::fs::Permissions::from_mode(0o755)).unwrap();
    }
}

#[test]
fn a_commit_refused_by_a_hook_can_be_made_without_it() {
    let home = Home::new();
    let repo = Repo::new("hook");
    hook(&repo, "pre-commit", "printf '\\033[31mlint: a.txt is bad\\033[0m\\n'; exit 1");
    repo.write("a.txt", "two\n");
    let mut app = home.open(&[&repo]);
    app.commit("Second", "Stage Changes to Commit");
    app.failed("The pre-commit hook rejected the commit.");
    app.wait("the output", |a| a.has(At::Middle, "lint: a.txt is bad"));

    // Cancelled: nothing is committed and the message is still in its box.
    app.click_at(At::Middle, "Cancel");
    app.sees_not("lint: a.txt is bad");
    assert_eq!((repo.log("main").len(), repo.status().as_str()), (1, "M  a.txt"));
    app.click_at(At::Panel, "Commit changes to 1 files");
    app.key(Modifiers::NONE, Key::Enter);
    assert_eq!(repo.log("main").len(), 1, "Enter must not skip the checks");
    app.click("Commit without hooks");
    app.done("Commit done");
    assert_eq!((repo.log("main"), repo.status()), (vec!["Second".into(), "First".into()], String::new()));
    app.undo();
    assert_eq!((repo.log("main").len(), repo.status().as_str()), (1, "M  a.txt"));

    // The branch moves while the dialog is open.
    app.commit("Third", "Commit changes to 1 files");
    app.wait("the dialog", |a| a.has(At::Middle, "Commit without hooks"));
    repo.git(&["commit", "-q", "--no-verify", "--allow-empty", "--only", "-m", "From outside"]);
    app.click("Commit without hooks");
    app.failed("The branch changed after the hook rejected the commit");
    assert_eq!(repo.log("main"), ["From outside", "First"]);
}

/// The message is kept as a draft after the refusal, and gone for good once it is committed without the hook.
#[test]
fn a_message_refused_by_a_hook_is_a_draft_until_it_is_committed() {
    let home = Home::new();
    let repo = Repo::new("hook-draft");
    hook(&repo, "pre-commit", "exit 1");
    repo.write("a.txt", "two\n");
    let mut app = home.open(&[&repo]);
    app.commit("Second", "Stage Changes to Commit");
    app.wait("the dialog", |a| a.has(At::Middle, "Commit without hooks"));
    app.click_at(At::Middle, "Cancel");

    let mut app = app.restart();
    app.wait("the draft", |a| a.has(At::Panel, "Second"));
    app.click_at(At::Panel, "Commit changes to 1 files");
    app.click("Commit without hooks");
    app.done("Commit done");
    assert_eq!(repo.log("main"), ["Second", "First"]);

    let app = app.restart();
    assert!(app.state().config().drafts.is_empty());
}

#[test]
fn a_message_refused_by_a_hook_can_be_corrected() {
    let home = Home::new();
    let repo = Repo::new("hook-message");
    hook(&repo, "commit-msg", "grep -q '#[0-9]' \"$1\"");
    let mut app = home.open(&[&repo]);
    app.click_at(At::Middle, "First");
    app.click_at(At::Panel, "Click to edit the commit message");
    app.fill(At::Panel, 0, "First, better");
    app.click_at(At::Panel, "Update message");
    app.failed("The commit-msg hook rejected the commit.");
    app.wait("the dialog", |a| a.mentions("The hook didn't say why."));
    app.click_at(At::Middle, "Cancel");
    assert_eq!(repo.log("main"), ["First"]);

    // The text is still there to be corrected.
    app.sees("First, better");
    app.fill(At::Panel, 0, "First, better #7");
    app.click_at(At::Panel, "Update message");
    app.done("Edit commit message done");
    assert_eq!(repo.log("main"), ["First, better #7"]);

    app.click_at(At::Panel, "Click to edit the commit message");
    app.fill(At::Panel, 0, "No number");
    app.click_at(At::Panel, "Update message");
    app.click("Commit without hooks");
    app.done("Edit commit message done");
    assert_eq!(repo.log("main"), ["No number"]);
    app.sees_not("Update message");
}

#[test]
fn unstage_and_discard() {
    let home = Home::new();
    let repo = Repo::new("discard");
    repo.write("a.txt", "two\n");
    repo.write("src/new.txt", "new\n");
    let mut app = home.open(&[&repo]);
    app.click_at(At::Panel, "Stage All Changes");
    assert_eq!(repo.status(), "M  a.txt\nA  src/new.txt");
    app.click_at(At::Panel, "Unstage All");
    app.menu(At::Panel, "src", &["Stage folder"]);
    assert_eq!(repo.status(), " M a.txt\nA  src/new.txt");
    app.menu(At::Panel, "src", &["Unstage folder"]);

    app.menu(At::Panel, "a.txt", &["Discard changes…"]);
    app.sees("this can't be undone");
    app.click("Cancel");
    assert_eq!(repo.read("a.txt"), "two\n");
    app.menu(At::Panel, "a.txt", &["Discard changes…"]);
    app.click("Discard");
    assert_eq!(repo.read("a.txt"), "one\n");

    repo.write("a.txt", "three\n");
    app.refresh();
    app.click_at(At::Panel, "Discard all changes…");
    app.click("Discard all");
    assert_eq!(repo.status(), "");
    assert!(repo.git(&["stash", "list"]).contains("Discarded changes"), "a backup is kept");
}

#[test]
fn filter_the_changed_files() {
    let home = Home::new();
    let repo = Repo::new("filter-files");
    repo.write("a.txt", "two\n");
    let mut app = home.open(&[&repo]);
    assert_eq!(app.fields(At::Panel).len(), 2, "nothing to filter in a single file");
    repo.write("src/Login.rs", "new\n");
    repo.write("src/logout.rs", "new\n");
    repo.write("web/login [1].css", "new\n");
    app.refresh();
    app.click_at(At::Panel, "web");
    app.sees_not("login [1].css");

    app.fill(At::Panel, 0, "login");
    app.sees("Unstaged Files (2/4)");
    app.sees("login [1].css");
    app.sees_not("logout.rs");
    app.sees_not("a.txt");
    app.sees_not("Discard all changes…");
    app.sees("Stage all 4 files and commit");

    // Buttons and folders are only about the files shown.
    app.click_at(At::Panel, "Stage 2 files");
    assert_eq!(repo.status(), " M a.txt\nA  src/Login.rs\nA  \"web/login [1].css\"\n?? src/logout.rs");
    app.sees("Commit changes to 2 files");
    app.click_at(At::Panel, "Unstage 2 files");
    assert_eq!(repo.status(), " M a.txt\n?? src/\n?? web/");
    app.menu(At::Panel, "src", &["Discard changes in folder…"]);
    app.sees("(changed files: 0, untracked files that will be deleted: 1)");
    app.click("Cancel");
    app.menu(At::Panel, "src", &["Stage folder"]);
    assert_eq!(repo.status(), " M a.txt\nA  src/Login.rs\n?? src/logout.rs\n?? web/");

    app.fill(At::Panel, 0, "nowhere");
    app.sees("Unstaged Files (0/3)");
    app.sees("No matches");
    app.sees_not("Stage 0 files");
    app.key(Modifiers::NONE, Key::Escape);
    app.sees("Unstaged Files (3)");
    app.sees("logout.rs");
    app.sees_not("login [1].css");

    app.fill(At::Panel, 0, "login");
    app.commit("Add the login", "Commit changes to 1 files");
    assert_eq!(repo.git(&["show", "--format=", "--name-only", "HEAD"]), "src/Login.rs");
    app.sees("Unstaged Files (3)");
}

#[test]
fn the_file_filter_belongs_to_one_list() {
    let home = Home::new();
    let repo = Repo::new("filter-commit");
    for name in ["Second", "Third"] {
        repo.write("x/one.txt", name);
        repo.write("x/two.txt", name);
        repo.git(&["add", "-A"]);
        repo.git(&["commit", "-q", "-m", name]);
    }
    let mut app = home.open(&[&repo]);
    app.click_at(At::Middle, "Third");
    // Typed letter by letter: the box keeps the cursor and the panel its width.
    let left = app.fields(At::Panel)[0].left();
    app.fill(At::Panel, 0, "O");
    app.type_text("N");
    app.type_text("E");
    assert_eq!(app.fields(At::Panel)[0].left(), left);
    app.sees("1/2");
    app.sees_not("two.txt");
    app.click_at(At::Panel, "one.txt");
    app.sees("1/2");
    app.click_nth(At::Middle, "Close diff", 0);

    app.click_at(At::Middle, "Second");
    app.sees("two.txt");
    app.fill(At::Panel, 0, "one");
    app.sees_not("two.txt");
    app.click_at(At::Panel, "Clear filter");
    app.sees("two.txt");
}

/// Of several conflicted files, the filter's button resolves only those it shows.
#[test]
fn filter_conflicted_files() {
    let home = Home::new();
    let repo = Repo::new("filter-conflicts");
    let both = |text: &str| {
        repo.write("a.txt", text);
        repo.write("b.txt", text);
        repo.git(&["add", "-A"]);
        repo.git(&["commit", "-q", "-m", text]);
    };
    repo.git(&["switch", "-qc", "other"]);
    both("theirs");
    repo.git(&["switch", "-q", "main"]);
    both("ours");
    let mut app = home.open(&[&repo]);
    app.menu(At::Sidebar, "other", &["Merge 'other' into 'main'"]);
    app.fill(At::Panel, 0, "zzz");
    app.sees("Conflicted Files (0/2)");
    app.fill(At::Panel, 0, "b.txt");
    app.sees("Conflicted Files (1/2)");
    app.click_at(At::Panel, "Mark 1 resolved");
    assert_eq!(repo.git(&["diff", "--name-only", "--diff-filter=U"]), "a.txt");
    app.sees("Conflicted Files (0/1)");
}

#[test]
fn ignore_a_file() {
    let home = Home::new();
    let repo = Repo::new("ignore");
    repo.write("debug.log", "x");
    let mut app = home.open(&[&repo]);
    app.menu(At::Panel, "debug.log", &["Add to .gitignore", "*.log"]);
    assert_eq!(repo.read(".gitignore").trim(), "*.log");
    assert_eq!(repo.status(), "?? .gitignore");
}

#[test]
fn stop_tracking_a_file_or_a_folder() {
    let home = Home::new();
    let repo = Repo::new("untrack");
    repo.write("bin/a.dll", "a");
    repo.commit("bin/b.dll", "b", "Build");
    repo.write("a.txt", "mine\n");
    let mut app = home.open(&[&repo]);
    app.menu(At::Panel, "a.txt", &["Stop tracking file…"]);
    app.wait("the question", |a| a.mentions("overwrites your copy"));
    app.click("Cancel");
    assert_eq!(repo.status(), " M a.txt");
    app.menu(At::Panel, "a.txt", &["Stop tracking file…"]);
    app.click("Stop tracking");
    app.done("Stop tracking a.txt done");
    assert_eq!(repo.status(), "A  .gitignore\nD  a.txt");
    assert_eq!((repo.read("a.txt"), repo.read(".gitignore")), ("mine\n".into(), "/a.txt\n".into()));

    // From the files of a commit, this time without a rule.
    app.click_at(At::Middle, "Build");
    app.menu(At::Panel, "bin", &["Stop tracking folder…"]);
    app.wait("the question", |a| a.mentions("tracked files: 2"));
    app.click("Also add /bin/ to .gitignore, so it isn't added again by mistake");
    app.sees_not("overwrites your copy");
    app.click("Stop tracking");
    assert_eq!(repo.status(), "A  .gitignore\nD  a.txt\nD  bin/a.dll\nD  bin/b.dll\n?? bin/");

    // The commit still lists it, but there is nothing left to do.
    app.menu(At::Panel, "bin", &["Stop tracking folder…"]);
    app.wait("the refusal", |a| a.mentions("Git doesn't track this path"));
    app.failed("Git doesn't track this path");
}

#[test]
fn stop_tracking_refuses_to_lose_staged_changes() {
    let home = Home::new();
    let repo = Repo::new("untrack-staged");
    repo.write("a.txt", "staged\n");
    repo.git(&["add", "a.txt"]);
    repo.write("a.txt", "later\n");
    repo.write("new.txt", "new\n");
    let mut app = home.open(&[&repo]);
    app.wait("both lists", |a| a.has(At::Panel, "new.txt"));
    // An untracked file has nothing to stop.
    app.menu(At::Panel, "new.txt", &[]);
    app.sees_not("Stop tracking file…");
    app.key(Modifiers::NONE, Key::Escape);
    app.menu_first(At::Panel, "a.txt", &["Stop tracking file…"]);
    app.wait("the refusal", |a| a.mentions("Some staged changes would be lost"));
    app.failed("Some staged changes would be lost");
    assert_eq!(repo.status(), "MM a.txt\n?? new.txt");
}

#[test]
fn stage_a_hunk_and_a_line() {
    let home = Home::new();
    let repo = Repo::new("hunks");
    repo.commit("long.txt", &lines(30), "Long");
    let changed = lines(30).replace("line 2\n", "line 2\nadded top\n").replace("line 28\n", "line 28\nadded a\nadded b\n");
    repo.write("long.txt", &changed);
    let mut app = home.open(&[&repo]);
    app.click_at(At::Panel, "long.txt");
    app.click_nth(At::Middle, "Stage Hunk", 0);
    let staged = repo.git(&["diff", "--cached"]);
    assert!(staged.contains("+added top") && !staged.contains("+added a"));

    app.click_at(At::Middle, "added b");
    // As after a fetch in the background: the diff is read again, but it is the same.
    app.refresh();
    let start = std::time::Instant::now();
    while start.elapsed() < std::time::Duration::from_millis(600) {
        app.steps(1);
        assert!(app.has(At::Any, "Stage 1 lines"), "the line is still selected");
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    app.click("Stage 1 lines");
    let staged = repo.git(&["diff", "--cached"]);
    assert!(staged.contains("+added b") && !staged.contains("+added a\n"));

    app.click_nth(At::Middle, "Discard Hunk", 0);
    app.click("Discard");
    assert!(!repo.read("long.txt").contains("added a\n"));
}

fn png(w: u32, h: u32, color: [u8; 4]) -> Vec<u8> {
    let mut data = std::io::Cursor::new(Vec::new());
    image::RgbaImage::from_pixel(w, h, image::Rgba(color)).write_to(&mut data, image::ImageFormat::Png).unwrap();
    data.into_inner()
}

#[test]
fn compare_two_versions_of_an_image() {
    let home = Home::new();
    let repo = Repo::new("images");
    let write = |name: &str, data: &[u8]| std::fs::write(repo.dir.join(name), data).unwrap();
    write("logo.png", &png(40, 20, [200, 0, 0, 255]));
    repo.git(&["add", "-A"]);
    repo.git(&["commit", "-q", "-m", "Logo"]);
    write("logo.png", &png(80, 20, [0, 0, 200, 90]));
    write("data.bin", b"\0\x01");
    let mut app = home.open(&[&repo]);

    // Next to each other and at the same scale, then one above the other.
    app.click_at(At::Panel, "logo.png");
    app.sees("40 × 20 px · ");
    app.sees("80 × 20 px · ");
    let (old, new) = (app.item(At::Middle, "Before: image").rect, app.item(At::Middle, "After: image").rect);
    assert!(old.right() < new.left() && old.center().y == new.center().y);
    assert_eq!((old.width() * 2.0, old.height()), (new.width(), new.height()));
    app.click("Inline");
    let (old, new) = (app.item(At::Middle, "Before: image").rect, app.item(At::Middle, "After: image").rect);
    assert!(old.bottom() < new.top() && old.center().x == new.center().x);
    app.click("Split");

    // The open image follows the file, also when that stops being an image.
    write("logo.png", b"\0broken");
    app.refresh();
    app.wait("the unreadable version", |a| a.mentions("This version can't be shown"));
    app.sees("40 × 20 px · ");
    assert!(!app.has(At::Middle, "After: image"));
    write("logo.png", &png(80, 20, [0, 0, 200, 90]));
    app.refresh();
    app.wait("the new image", |a| a.has(At::Middle, "After: image"));

    app.click_at(At::Middle, "Stage File");
    assert_eq!(repo.status(), "M  logo.png\n?? data.bin");
    app.sees_not("px · ");

    // Other binary files have nothing to show.
    app.click_at(At::Panel, "data.bin");
    app.sees("Binary file — no diff to show");
    app.click("Close diff");

    // A commit that adds the image, and its deletion.
    app.click_at(At::Middle, "Logo");
    app.click_at(At::Panel, "logo.png");
    app.sees("New image");
    assert!(app.has(At::Middle, "New image: image") && !app.mentions("Before"));
    app.click("History");
    app.click_at(At::Sidebar, "Logo");
    app.sees("New image");
    app.click("Close diff");
    repo.git(&["rm", "-q", "-f", "logo.png"]);
    app.refresh();
    app.click_at(At::Middle, "// Changes");
    app.click_at(At::Panel, "logo.png");
    assert!(app.has(At::Middle, "Deleted image: image") && !app.mentions("After"));
}

#[test]
fn the_diff_viewer() {
    let home = Home::new();
    let repo = Repo::new("diff");
    repo.commit("long.txt", &lines(30), "Long");
    repo.commit("long.txt", &lines(30).replace("line 15\n", "  line 15\n"), "Indent");
    repo.commit("long.txt", &lines(30).replace("line 15\n", "  line 15\n").replace("line 16\n", "LINE 16\n"), "Shout");
    let mut app = home.open(&[&repo]);
    app.click_at(At::Panel, "long.txt");
    assert!(app.has(At::Middle, "line 16\nLINE 16") && !app.has(At::Middle, "line 1"));
    app.click("Inline");
    assert!(app.has(At::Middle, "line 16") && app.has(At::Middle, "LINE 16"));
    app.click("File View");
    app.wait("the whole file", |a| a.has(At::Middle, "line 1"));

    app.key(Modifiers::COMMAND, Key::F);
    app.type_text("line 2");
    app.steps(3);
    app.sees("1 / 11");
    app.key(Modifiers::NONE, Key::Escape);

    app.click("History");
    app.wait("the history", |a| a.has(At::Any, "Indent"));
    app.click("Indent");
    app.click("Ignore whitespace");
    app.sees("No changes to show while whitespace is ignored");
    app.click("Blame");
    app.wait("blame", |a| a.has(At::Middle, "Tester: LINE 16"));
    app.click("Close diff");
    assert!(app.has(At::Middle, "Shout"), "back to the graph");

    // The chosen view is remembered.
    let mut app = app.restart();
    app.click_at(At::Panel, "long.txt");
    assert!(app.has(At::Middle, "LINE 16"));
}

#[test]
fn blame_leads_to_the_commit_and_to_what_was_before_it() {
    let home = Home::new();
    let repo = Repo::new("blame");
    let text = |line: &str| lines(200).replace("line 150\n", line);
    repo.commit("old.txt", &text("forty\n"), "Write it");
    repo.commit("old.txt", &text("FORTY\n"), "Shout\n\nBecause nobody listened.");
    let shout = repo.sha("HEAD");
    repo.git(&["mv", "old.txt", "new.txt"]);
    repo.commit("new.txt", &format!("top\n{}", text("Forty!\n")), "Calm down");
    let calm = repo.sha("HEAD");
    let mut app = home.open(&[&repo]);
    app.click_at(At::Panel, "new.txt");
    app.click("Blame");
    app.key(Modifiers::COMMAND, Key::F);
    app.type_text("forty");
    app.wait("the line", |a| a.has(At::Middle, "Tester: Forty!"));
    let left = |app: &mut App, text: &str| app.item(At::Middle, text).rect.left_center() + vec2(40.0, 0.0);
    let height = |app: &mut App, text: &str| app.item(At::Middle, text).rect.top();

    // Closing the menu does nothing.
    let pos = left(&mut app, "Tester: Forty!");
    app.menu_pos(pos, &[]);
    app.key(Modifiers::NONE, Key::Escape);
    assert!(app.has(At::Middle, "Tester: Forty!") && !app.has(At::Any, "Back"));

    // Through the rename, with the line where it was on screen.
    let y = height(&mut app, "Tester: Forty!");
    app.menu_pos(pos, &["Blame before this commit"]);
    app.wait("the older version", |a| a.has(At::Middle, "Tester: FORTY"));
    app.sees(&format!("old.txt  ·  Before {}: Calm down", &calm[..7]));
    let moved = height(&mut app, "Tester: FORTY") - y;
    assert!(moved.abs() < 1.0, "{moved}");
    let pos = left(&mut app, "Tester: FORTY");
    app.point_at(pos);
    app.steps(10);
    app.sees("Because nobody listened.");
    app.menu_pos(pos, &["Copy SHA"]);
    assert_eq!(app.copied(), shout);
    app.menu_pos(pos, &["Blame before this commit"]);
    app.wait("the first version", |a| a.has(At::Middle, "Tester: forty"));

    // The commit that added the file: there is nothing before it, and the view stays.
    let pos = left(&mut app, "Tester: forty");
    app.menu_pos(pos, &["Blame before this commit"]);
    app.wait("the answer", |a| a.state().status().is_some());
    app.failed("old.txt didn't exist before");
    assert!(app.has(At::Middle, "Tester: forty"));

    app.click("Back");
    assert!(app.has(At::Middle, "Tester: FORTY"));
    // Another view of the file ends the walk.
    app.click("File View");
    app.click("Blame");
    assert!(app.has(At::Middle, "Tester: Forty!") && !app.has(At::Any, "Back"));

    let pos = left(&mut app, "Tester: Forty!");
    app.menu_pos(pos, &["Blame before this commit"]);
    app.wait("the older version", |a| a.has(At::Middle, "Tester: FORTY"));
    // The code itself isn't a link; the column with the commit is.
    let item = app.item(At::Middle, "Tester: FORTY");
    app.click_pos(item.rect.center());
    assert!(app.has(At::Middle, "Tester: FORTY"));
    let pos = left(&mut app, "Tester: FORTY");
    app.click_pos(pos);
    assert!(app.has(At::Middle, "Calm down"), "the graph");
    app.sees("Because nobody listened.");
}

#[test]
fn blame_of_the_first_commit_and_of_a_stash() {
    let home = Home::new();
    let repo = Repo::new("blame-ends");
    repo.write("a.txt", "one\nstashed\n");
    repo.git(&["stash", "push", "-q", "-m", "Later"]);
    let mut app = home.open(&[&repo]);
    app.click_at(At::Sidebar, "STASHES");
    if !app.has(At::Sidebar, "On main: Later") {
        app.click_at(At::Sidebar, "STASHES");
    }
    app.click_at(At::Sidebar, "On main: Later");
    app.click_at(At::Panel, "a.txt");
    app.click("Blame");
    app.wait("blame", |a| a.has(At::Middle, "Tester: stashed"));

    let pos = app.item(At::Middle, "Tester: one").rect.left_center() + vec2(40.0, 0.0);
    app.menu_pos(pos, &[]);
    assert!(!app.item(At::Any, "Blame before this commit").enabled, "nothing came before the first commit");
    app.key(Modifiers::NONE, Key::Escape);

    // A stash isn't in the graph; its details are shown instead of an error.
    let pos = app.item(At::Middle, "Tester: stashed").rect.left_center() + vec2(40.0, 0.0);
    app.click_pos(pos);
    assert!(app.has(At::Middle, "First"), "the graph");
    assert!(app.state().status().is_none());
    assert!(app.has(At::Panel, "a.txt"), "the files of the stash");
}

#[test]
fn change_an_earlier_commit() {
    let home = Home::new();
    let repo = Repo::new("rewrite");
    repo.commit("b.txt", "b\n", "Second");
    repo.commit("c.txt", "c\n", "Third");
    repo.write("b.txt", "better\n");
    let mut app = home.open(&[&repo]);
    app.click_at(At::Panel, "Stage All Changes");
    app.menu(At::Middle, "Second", &["Add staged changes to this commit"]);
    assert_eq!(repo.git(&["show", "HEAD~1:b.txt"]), "better");
    assert_eq!(repo.log("main"), ["Third", "Second", "First"]);

    app.click_at(At::Middle, "Second");
    app.click("Click to edit the commit message");
    app.fill(At::Panel, 0, "The second one");
    app.click("Update message");
    assert_eq!(repo.log("main"), ["Third", "The second one", "First"]);

    // Two commits into one.
    app.click_at(At::Middle, "Third");
    app.click_with(At::Middle, "The second one", Modifiers::SHIFT);
    app.sees("2 commits selected");
    app.menu(At::Middle, "The second one", &["Squash 2 commits"]);
    assert_eq!(repo.log("main"), ["The second one", "First"]);
    assert_eq!(repo.git(&["show", "HEAD:c.txt"]), "c");
}

#[test]
fn interactive_rebase() {
    let home = Home::new();
    let repo = Repo::new("interactive");
    for n in ["Two", "Three", "Four"] {
        repo.commit(&format!("{n}.txt"), n, n);
    }
    let mut app = home.open(&[&repo]);
    app.menu(At::Middle, "First", &["Interactive rebase: commits after this one…"]);
    app.wait("the list", |a| a.mentions("oldest to newest"));
    app.click_nth(At::Middle, "Move down", 0);
    app.click_nth(At::Middle, "pick", 2);
    app.click("drop");
    app.click("Start rebase");
    assert_eq!(repo.log("main"), ["Two", "Three", "First"]);
    app.undo();
    assert_eq!(repo.log("main"), ["Four", "Three", "Two", "First"]);
}

#[test]
fn cherry_pick_revert_reset_and_detached_head() {
    let home = Home::new();
    let repo = Repo::new("pick");
    repo.git(&["switch", "-qc", "side"]);
    repo.commit("side.txt", "s\n", "Side work");
    repo.git(&["switch", "-q", "main"]);
    let mut app = home.open(&[&repo]);
    app.menu(At::Middle, "Side work", &["Cherry-pick commit"]);
    app.done("Cherry-pick");
    assert!(repo.dir.join("side.txt").exists() && repo.head() == "main");
    app.menu(At::Middle, "First", &["Reset 'main' to this commit", "Hard: discard all changes"]);
    assert_eq!(repo.log("main"), ["First"]);
    app.double_click(At::Sidebar, "side");
    app.menu(At::Middle, "Side work", &["Revert commit"]);
    assert_eq!(repo.log("side")[0], "Revert \"Side work\"");
    app.menu(At::Middle, "First", &["Checkout (detached HEAD)"]);
    assert_eq!(repo.head(), "HEAD");
    app.sees("(detached)");
}

#[test]
fn move_commits_to_a_new_branch() {
    let home = Home::new();
    let repo = Repo::new("move").with_origin();
    repo.commit("b.txt", "two\n", "Second");
    repo.commit("c.txt", "three\n", "Third");
    repo.write("a.txt", "not committed\n");
    let mut app = home.open(&[&repo]);
    let item = "Move this and later commits to a new branch…";
    app.menu(At::Middle, "Second", &[item]);
    app.wait("the dialog", |a| a.mentions("Move 2 commits to a new branch"));
    app.sees("'main' goes back to");
    app.sees_not("the next pull brings them back");
    app.click("Cancel");
    assert_eq!((repo.head().as_str(), repo.branches().len()), ("main", 1));

    app.menu(At::Middle, "Second", &[item]);
    app.wait("the dialog", |a| a.mentions("Move 2 commits to a new branch"));
    assert!(!app.item(At::Middle, "Move commits").enabled);
    app.fill(At::Middle, 0, "Main");
    app.sees("A branch with this name already exists.");
    assert!(!app.item(At::Middle, "Move commits").enabled);
    app.fill(At::Middle, 0, "my work");
    app.sees("This isn't a valid branch name.");
    app.fill(At::Middle, 0, "feature/work");
    app.click("Move commits");
    app.done("Move commits to feature/work done");
    assert_eq!((repo.head().as_str(), repo.log("main"), repo.log("feature/work")), ("feature/work", vec!["First".into()], vec!["Third".into(), "Second".into(), "First".into()]));
    assert_eq!(repo.read("a.txt"), "not committed\n");
    app.undo();
    assert_eq!((repo.head().as_str(), repo.log("main").len(), repo.branches().len()), ("main", 3, 1));
    app.redo();
    assert_eq!((repo.head().as_str(), repo.log("main").len()), ("feature/work", 1));
    assert_eq!(repo.read("a.txt"), "not committed\n");
}

#[test]
fn moving_commits_warns_or_refuses() {
    let home = Home::new();
    let repo = Repo::new("move-warn");
    repo.commit("b.txt", "two\n", "Second");
    let repo = repo.with_origin();
    repo.commit("c.txt", "three\n", "Third");
    let mut app = home.open(&[&repo]);
    let item = "Move this and later commits to a new branch…";
    // The first commit has nothing before it.
    app.menu(At::Middle, "First", &[]);
    assert!(!app.item(At::Any, item).enabled);
    app.key(Modifiers::NONE, Key::Escape);

    app.menu(At::Middle, "Second", &[item]);
    app.wait("the dialog", |a| a.mentions("Move 2 commits to a new branch"));
    app.sees("1 of these commits are already on origin/main");
    // A commit made elsewhere while the dialog is open must not be left out silently.
    repo.commit("d.txt", "four\n", "Fourth");
    app.fill(At::Middle, 0, "work");
    app.click("Move commits");
    app.failed("The branch changed in the meantime, so nothing was done. Try again.");
    assert_eq!((repo.head().as_str(), repo.log("main").len(), repo.branches().len()), ("main", 4, 1));

    repo.git(&["switch", "-q", "--detach"]);
    app.refresh();
    app.menu(At::Middle, "Fourth", &[]);
    assert!(!app.item(At::Any, "Move this commit to a new branch…").enabled);
}

#[test]
fn drop_commits_from_the_branch() {
    let home = Home::new();
    let repo = Repo::new("drop");
    for name in ["Second", "Third", "Fourth"] {
        repo.commit(&format!("{name}.txt"), name, name);
    }
    repo.write("a.txt", "not committed\n");
    let mut app = home.open(&[&repo]);
    app.menu(At::Middle, "Third", &["Drop commit…"]);
    app.wait("the dialog", |a| a.mentions("Commits to drop"));
    app.sees("Later commits that are applied again: 1.");
    app.sees("Your uncommitted changes are set aside");
    app.sees_not("force push");
    // Enter doesn't pick what takes something away.
    app.key(Modifiers::NONE, Key::Enter);
    app.click("Cancel");
    assert_eq!(repo.log("main"), ["Fourth", "Third", "Second", "First"]);

    // Two that aren't next to each other.
    app.click_at(At::Middle, "Fourth");
    app.click_with(At::Middle, "Second", Modifiers::COMMAND);
    app.menu(At::Middle, "Second", &["Drop 2 commits…"]);
    app.wait("the dialog", |a| a.mentions("Commits to drop"));
    app.click("Drop");
    app.done("Drop 2 commits done");
    assert_eq!(repo.log("main"), ["Third", "First"]);
    assert!(!repo.dir.join("Second.txt").exists() && repo.dir.join("Third.txt").exists());
    assert_eq!(repo.read("a.txt"), "not committed\n");
    repo.git(&["restore", "a.txt"]);
    app.refresh();
    app.undo();
    assert_eq!(repo.log("main"), ["Fourth", "Third", "Second", "First"]);
    app.redo();
    assert_eq!(repo.log("main"), ["Third", "First"]);
}

#[test]
fn dropping_commits_warns_or_refuses() {
    let home = Home::new();
    let repo = Repo::new("drop-warn");
    repo.commit("b.txt", "two\n", "Second");
    let repo = repo.with_origin();
    repo.commit("c.txt", "three\n", "Third");
    repo.git(&["switch", "-qc", "side", "HEAD~1"]);
    repo.commit("side.txt", "s\n", "Side work");
    repo.git(&["switch", "-q", "main"]);
    let mut app = home.open(&[&repo]);
    for commit in ["First", "Side work"] {
        app.menu(At::Middle, commit, &[]);
        assert!(!app.item(At::Any, "Drop commit…").enabled, "{commit}");
        app.key(Modifiers::NONE, Key::Escape);
    }
    app.menu(At::Middle, "Second", &["Drop commit…"]);
    app.wait("the dialog", |a| a.mentions("Commits to drop"));
    app.sees("already pushed: after changing them you'll need to force push");
    // A commit made elsewhere while the dialog is open must not disappear.
    repo.commit("d.txt", "four\n", "Fourth");
    app.click("Drop");
    app.failed("The branch changed in the meantime, so nothing was done. Try again.");
    assert_eq!(repo.log("main"), ["Fourth", "Third", "Second", "First"]);

    // An ignored file that would be replaced by its old version.
    repo.commit("local.ini", "old\n", "Settings");
    repo.git(&["rm", "-q", "--cached", "local.ini"]);
    repo.commit(".gitignore", "*.ini\n", "Stop tracking");
    repo.write("local.ini", "mine\n");
    app.refresh();
    app.menu(At::Middle, "Stop tracking", &["Drop commit…"]);
    app.wait("the refusal", |a| a.mentions("Nothing was dropped"));
    app.sees_not("Commits to drop");
    assert_eq!(repo.read("local.ini"), "mine\n");

    // Nothing after a merge can be built again without it.
    repo.git(&["merge", "-q", "--no-edit", "side"]);
    app.refresh();
    app.menu(At::Middle, "Third", &[]);
    assert!(!app.item(At::Any, "Drop commit…").enabled);
}

#[test]
fn a_dropped_commit_that_others_build_on_stops_with_a_conflict() {
    let home = Home::new();
    let repo = Repo::new("drop-conflict");
    repo.commit("a.txt", "two\n", "Second");
    repo.commit("a.txt", "three\n", "Third");
    let mut app = home.open(&[&repo]);
    let drop = |app: &mut App| {
        app.menu(At::Middle, "Second", &["Drop commit…"]);
        app.wait("the dialog", |a| a.mentions("Commits to drop"));
        app.click("Drop");
        app.sees("Rebase in progress");
    };
    drop(&mut app);
    app.click("Abort");
    app.click_nth(At::Any, "Abort", 1);
    assert_eq!((repo.log("main").len(), repo.read("a.txt").as_str()), (3, "three\n"));
    drop(&mut app);
    app.menu(At::Panel, "a.txt", &["Take theirs"]);
    app.click("Continue");
    assert_eq!(repo.log("main"), ["Third", "First"]);
    assert_eq!((repo.read("a.txt").as_str(), repo.status().as_str()), ("three\n", ""));
}

#[test]
fn restore_an_old_version_of_a_file() {
    let home = Home::new();
    let repo = Repo::new("restore");
    repo.commit("a.txt", "two\n", "Second");
    let mut app = home.open(&[&repo]);
    app.menu(At::Panel, "a.txt", &["Restore the version before this commit"]);
    assert_eq!(repo.read("a.txt"), "one\n");
}

/// `main` and `other` both changed the only line of `a.txt`.
fn conflicting(name: &str) -> Repo {
    let repo = Repo::new(name);
    repo.git(&["switch", "-qc", "other"]);
    repo.commit("a.txt", "theirs\n", "Their change");
    repo.git(&["switch", "-q", "main"]);
    repo.commit("a.txt", "ours\n", "Our change");
    repo
}

#[test]
fn resolve_a_merge_conflict() {
    let home = Home::new();
    let repo = conflicting("conflict");
    let mut app = home.open(&[&repo]);
    app.menu(At::Sidebar, "other", &["Merge 'other' into 'main'"]);
    app.failed("Merge other failed");
    app.sees("Merge in progress");
    app.click_at(At::Panel, "a.txt");
    app.sees("0/1 conflicts chosen");
    app.click("All theirs");
    app.click("Save and mark resolved");
    assert_eq!(repo.read("a.txt"), "theirs\n");
    app.click("Commit merge");
    assert_eq!(repo.git(&["rev-list", "--count", "--merges", "HEAD"]), "1");
    assert_eq!(repo.status(), "");
}

#[test]
fn abort_or_take_one_side() {
    let home = Home::new();
    let repo = conflicting("sides");
    let mut app = home.open(&[&repo]);
    app.menu(At::Sidebar, "other", &["Merge 'other' into 'main'"]);
    app.click("Abort");
    app.sees("conflicts resolved so far are lost");
    app.click_nth(At::Any, "Abort", 1);
    assert_eq!((repo.read("a.txt").as_str(), repo.status().as_str()), ("ours\n", ""));

    app.menu(At::Sidebar, "other", &["Rebase 'main' onto 'other'"]);
    app.sees("Rebase in progress (1/1)");
    app.menu(At::Panel, "a.txt", &["Take theirs"]);
    app.click("Continue");
    assert_eq!(repo.log("main"), ["Our change", "Their change", "First"]);
    assert_eq!(repo.read("a.txt"), "ours\n");
}

#[test]
fn a_resolved_conflict_can_be_brought_back() {
    let home = Home::new();
    let repo = conflicting("reopen");
    let mut app = home.open(&[&repo]);
    app.menu(At::Sidebar, "other", &["Merge 'other' into 'main'"]);
    app.sees_not("Resolved conflicts");
    // The same as before the merge: no file is listed as changed any more.
    app.menu(At::Panel, "a.txt", &["Take ours"]);
    assert_eq!(repo.status(), "");
    app.click("Resolved conflicts (1)…");
    app.sees("How you resolved them, and anything you changed in them since, is lost.");
    app.sees("changed on both sides");
    assert!(!app.item(At::Middle, "Bring back").enabled, "nothing is ticked at first");
    app.click_at(At::Middle, "a.txt");
    app.key(Modifiers::NONE, Key::Enter);
    app.click("Cancel");
    assert_eq!((repo.status(), repo.read("a.txt")), (String::new(), "ours\n".into()));

    app.click("Resolved conflicts (1)…");
    app.click_at(At::Middle, "a.txt");
    app.click_at(At::Middle, "Bring back");
    app.done("Bring back conflicts done");
    assert_eq!(repo.status(), "UU a.txt");
    app.sees_not("Resolved conflicts");
    assert!(!app.item(At::Any, "Commit merge").enabled);
    app.click_at(At::Panel, "a.txt");
    app.sees("0/1 conflicts chosen");
    assert!(app.has(At::Middle, "theirs") && !app.mentions("theirs: theirs"));
    app.click("All theirs");
    app.click("Save and mark resolved");
    app.click("Commit merge");
    assert_eq!(repo.read("a.txt"), "theirs\n");
    app.sees_not("Resolved conflicts");
}

#[test]
fn bringing_a_conflict_back_refuses_what_it_would_overwrite() {
    let home = Home::new();
    let repo = Repo::new("reopen-refused");
    repo.write("a.txt", "one\n");
    repo.commit("b.txt", "one\n", "Second");
    repo.git(&["switch", "-qc", "other"]);
    repo.write("a.txt", "theirs\n");
    repo.commit("b.txt", "theirs\n", "Their change");
    repo.git(&["switch", "-q", "main"]);
    repo.git(&["rm", "-q", "a.txt"]);
    repo.commit("b.txt", "ours\n", "Our change");
    repo.try_git(&["merge", "other"]).unwrap_err();
    repo.git(&["rm", "-q", "a.txt"]);
    repo.write("a.txt", "a note of mine\n");
    let mut app = home.open(&[&repo]);
    app.click_at(At::Panel, "Mark All Resolved");
    app.click("Resolved conflicts (2)…");
    app.sees("deleted on one side");
    app.click("Select all");
    app.click_at(At::Middle, "Bring back");
    app.failed("something else is in this file's place now");
    assert_eq!((repo.git(&["ls-files", "-u"]), repo.read("a.txt")), (String::new(), "a note of mine\n".into()));

    // The dialog follows the merge: resolved files come and go, and it closes when the merge is over.
    std::fs::remove_file(repo.dir.join("a.txt")).unwrap();
    app.refresh();
    app.click("Resolved conflicts (2)…");
    app.click("Select all");
    repo.git(&["checkout", "-q", "-m", "--", "b.txt"]);
    app.refresh();
    assert!(!app.has(At::Middle, "b.txt") && !app.has(At::Middle, "Select all"));
    repo.git(&["merge", "--abort"]);
    app.refresh();
    app.sees_not("Pick the files you want to resolve again.");
    assert_eq!(repo.status(), "");
}

#[test]
fn an_unsaved_resolution_is_not_lost_without_asking() {
    let home = Home::new();
    let repo = conflicting("unsaved");
    repo.git(&["switch", "-q", "other"]);
    repo.commit("extra.txt", "x\n", "Extra");
    repo.git(&["switch", "-q", "main"]);
    let mut app = home.open(&[&repo]);
    app.menu(At::Sidebar, "other", &["Merge 'other' into 'main'"]);
    app.click_at(At::Panel, "a.txt");
    app.click("All theirs");
    app.click_at(At::Panel, "extra.txt");
    app.sees("Close without saving?");
    app.click("Cancel");
    app.sees("1/1 conflicts chosen");
    // Undo must not run behind an open question.
    app.click_nth(At::Middle, "Close", 0);
    app.key(Modifiers::COMMAND, Key::Z);
    app.sees("Close without saving?");
    app.click("Close without saving");
    app.sees_not("conflicts chosen");
    assert!(repo.read("a.txt").contains("<<<<<<<"), "the file is as git left it");
}

/// Leaves the app with `a.txt` resolved but not saved.
fn resolving(app: &mut super::support::App) {
    app.menu(At::Sidebar, "other", &["Merge 'other' into 'main'"]);
    app.click_at(At::Panel, "a.txt");
    app.click("All theirs");
    app.sees("1/1 conflicts chosen");
}

#[test]
fn closing_a_tab_asks_about_an_unsaved_resolution() {
    let home = Home::new();
    let (repo, second) = (conflicting("tab-conflict"), Repo::new("second"));
    let mut app = home.open(&[&repo, &second]);
    resolving(&mut app);
    // From the other tab: the one that would lose something comes to the front.
    app.click_at(At::Toolbar, "second");
    app.hover(At::Toolbar, "tab-conflict");
    app.click("Close: tab-conflict");
    app.sees("Close without saving?");
    app.click("Cancel");
    app.sees("1/1 conflicts chosen");
    assert!(app.has(At::Toolbar, "tab-conflict"));

    app.click("Close: tab-conflict");
    app.click("Close without saving");
    assert!(!app.has(At::Toolbar, "tab-conflict") && app.has(At::Toolbar, "second"));
    assert!(repo.read("a.txt").contains("<<<<<<<"), "the file is as git left it");
}

#[test]
fn the_middle_button_asks_about_an_unsaved_resolution_too() {
    let home = Home::new();
    let (repo, second) = (conflicting("middle-conflict"), Repo::new("second"));
    let mut app = home.open(&[&repo, &second]);
    resolving(&mut app);
    app.middle_click(At::Toolbar, "middle-conflict");
    app.sees("Close without saving?");
    app.click("Cancel");
    app.sees("1/1 conflicts chosen");
    app.middle_click(At::Toolbar, "middle-conflict");
    app.click("Close without saving");
    assert!(!app.has(At::Toolbar, "middle-conflict") && app.has(At::Toolbar, "second"));
}

#[test]
fn switching_the_profile_asks_about_every_unsaved_resolution() {
    let home = Home::new();
    let (one, two) = (conflicting("one"), conflicting("two"));
    let mut app = home.open(&[&one, &two]);
    resolving(&mut app);
    app.click_at(At::Toolbar, "two");
    resolving(&mut app);
    let switch = |app: &mut super::support::App| {
        app.click_at(At::Toolbar, "Work");
        app.click("Personal");
    };
    switch(&mut app);
    app.click("Cancel");
    app.sees("1/1 conflicts chosen");
    assert_eq!(app.state().config().active, 0);

    // The same from the settings, which make way for the question.
    app.click_at(At::Toolbar, "Work");
    app.click("Manage profiles…");
    app.click("Make active");
    app.sees("Close without saving?");
    app.click("Close without saving");
    app.sees("Close without saving?");
    assert_eq!(app.state().config().active, 0, "the second one is still open");
    app.click("Close without saving");
    assert_eq!(app.state().config().active, 1);
    assert!(!app.has(At::Toolbar, "one") && !app.has(At::Toolbar, "two"));
}

#[test]
fn closing_the_window_asks_about_an_unsaved_resolution() {
    let home = Home::new();
    let repo = conflicting("quit-conflict");
    let mut app = home.open(&[&repo]);
    assert!(app.close_window(), "nothing to lose");
    resolving(&mut app);
    app.click_at(At::Toolbar, "New tab");
    assert!(!app.close_window());
    app.click("Cancel");
    app.sees("1/1 conflicts chosen");

    assert!(!app.close_window());
    app.click_only("Close without saving");
    app.wait("the window to close", |a| a.sent(&eframe::egui::ViewportCommand::Close));
    assert!(app.close_window());
}

#[test]
fn stashes() {
    let home = Home::new();
    let repo = Repo::new("stash");
    repo.commit("b.txt", "b\n", "Second");
    repo.write("a.txt", "changed\n");
    repo.write("b.txt", "changed\n");
    let mut app = home.open(&[&repo]);
    app.menu(At::Panel, "a.txt", &["Stash file…"]);
    app.type_text("only a");
    app.click_at(At::Middle, "Stash");
    assert_eq!(repo.status(), " M b.txt");
    app.click_at(At::Toolbar, "Stash");
    assert_eq!(repo.status(), "");
    app.click_at(At::Toolbar, "Pop");
    assert_eq!(repo.read("b.txt"), "changed\n");

    app.click_at(At::Sidebar, "STASHES");
    app.menu(At::Sidebar, "On main: only a", &["Rename…"]);
    app.fill(At::Middle, 0, "half done");
    app.click("Rename");
    assert!(repo.git(&["stash", "list"]).contains("half done"));
    app.menu(At::Sidebar, "On main: half done", &["Apply"]);
    assert_eq!(repo.read("a.txt"), "changed\n");
    app.menu(At::Sidebar, "On main: half done", &["Delete…"]);
    app.click("Delete");
    assert_eq!(repo.git(&["stash", "list"]), "");
}

#[test]
fn stash_only_what_is_staged() {
    const MENU: &str = "Stash staged changes…";
    let home = Home::new();
    let repo = Repo::new("stash-staged");
    repo.commit("a.txt", "1\n2\n3\n4\n5\n", "Second");
    repo.write("a.txt", "staged\n2\n3\n4\n5\n");
    repo.write("new.txt", "new\n");
    repo.git(&["add", "-A"]);
    repo.write("a.txt", "staged\n2\n3\n4\nunstaged\n");
    let mut app = home.open(&[&repo]);

    app.menu(At::Panel, "Staged Files (2)", &[MENU]);
    app.sees("unstaged changes and untracked files stay as they are");
    app.click_at(At::Middle, "Cancel");
    assert_eq!((repo.status(), repo.git(&["stash", "list"])), ("MM a.txt\nA  new.txt".into(), String::new()));

    app.menu(At::Panel, "Staged Files (2)", &[MENU]);
    app.type_text("half done");
    app.click_at(At::Middle, "Stash");
    app.done("Stash done");
    assert_eq!((repo.status(), repo.read("a.txt")), (" M a.txt".into(), "1\n2\n3\n4\nunstaged\n".into()));
    assert!(repo.git(&["stash", "list"]).ends_with("On main: half done"));

    // Nothing is staged any more.
    app.menu(At::Panel, "Staged Files (0)", &[]);
    app.sees_not(MENU);
    app.menu(At::Middle, "// Changes", &[]);
    app.sees("Stash changes");
    app.sees_not(MENU);
}

#[test]
fn stash_of_staged_changes_is_refused_if_unstaged_ones_overlap() {
    const MENU: &str = "Stash staged changes…";
    let home = Home::new();
    let repo = Repo::new("stash-overlap");
    repo.write("a.txt", "staged\n");
    repo.write("b.txt", "b\n");
    repo.git(&["add", "-A"]);
    repo.write("a.txt", "edited again\n");
    let mut app = home.open(&[&repo]);
    // The filter hides files that would be stashed too.
    app.fill(At::Panel, 0, "b.txt");
    app.menu(At::Panel, "Staged Files (1/2)", &[]);
    app.sees_not(MENU);
    app.fill(At::Panel, 0, "");

    app.menu(At::Middle, "// Changes", &[MENU]);
    app.click_at(At::Middle, "Stash");
    app.failed("unstaged changes that can't be separated from the staged ones");
    app.sees("a.txt");
    assert_eq!((repo.status(), repo.read("a.txt")), ("MM a.txt\nA  b.txt".into(), "edited again\n".into()));
    assert_eq!(repo.git(&["stash", "list"]), "");
}

#[test]
fn branch_from_a_stash() {
    const MENU: &str = "Create branch from stash…";
    let home = Home::new();
    let repo = Repo::new("stash-branch");
    repo.write("a.txt", "stashed\n");
    repo.git(&["stash", "push", "-q", "-m", "work"]);
    // Popping it here would conflict.
    repo.commit("a.txt", "two\n", "Second");
    repo.write("a.txt", "edited\n");
    let mut app = home.open(&[&repo]);
    app.click_at(At::Sidebar, "STASHES");

    app.menu(At::Sidebar, "On main: work", &[MENU]);
    app.type_text("topic");
    app.sees("There are uncommitted changes in the working directory; commit or stash them first.");
    assert!(!app.item(At::Middle, "Create").enabled);
    app.key(Modifiers::NONE, Key::Enter);
    assert_eq!(repo.branches(), ["main"]);
    app.click("Cancel");
    assert_eq!((repo.branches().len(), repo.read("a.txt")), (1, "edited\n".into()));

    repo.git(&["checkout", "-q", "a.txt"]);
    repo.write("notes.txt", "untracked\n");
    app.refresh();
    app.menu(At::Sidebar, "On main: work", &[MENU]);
    app.sees_not("There are uncommitted changes");
    assert!(!app.item(At::Middle, "Create").enabled, "it needs a name");
    app.fill(At::Middle, 0, "main");
    app.sees("A branch with this name already exists.");
    app.fill(At::Middle, 0, "to..pic");
    app.sees("This isn't a valid branch name.");
    app.fill(At::Middle, 0, "topic");
    app.click_at(At::Middle, "Create");
    app.done("Create branch from stash: topic done");
    assert_eq!((repo.head(), repo.log("HEAD")), ("topic".into(), vec!["First".to_owned()]));
    assert_eq!((repo.read("a.txt"), repo.status()), ("stashed\n".into(), " M a.txt\n?? notes.txt".into()));
    assert_eq!(repo.git(&["stash", "list"]), "");
}

#[test]
fn branch_from_a_stash_never_overwrites_an_ignored_file() {
    let home = Home::new();
    let repo = Repo::new("stash-ignored");
    repo.write("local.ini", "stashed\n");
    repo.git(&["stash", "push", "-q", "-u", "-m", "work"]);
    repo.commit(".gitignore", "local.ini\n", "Ignore");
    repo.write("local.ini", "mine\n");
    let mut app = home.open(&[&repo]);
    app.click_at(At::Sidebar, "STASHES");
    app.menu(At::Sidebar, "On main: work", &["Create branch from stash…"]);
    app.type_text("topic");
    app.click_at(At::Middle, "Create");
    app.failed("the stash would overwrite a file that git doesn't track. Move it away first.\nlocal.ini");
    assert_eq!((repo.branches(), repo.read("local.ini")), (vec!["main".to_owned()], "mine\n".into()));
    assert!(repo.git(&["stash", "list"]).contains("work"));
}

#[test]
fn find_commits() {
    let home = Home::new();
    let repo = Repo::new("search");
    for i in 0..60 {
        repo.commit("n.txt", &i.to_string(), &format!("Number {i}"));
    }
    let sha = repo.sha("HEAD~55");
    let mut app = home.open(&[&repo]);
    app.key(Modifiers::COMMAND, Key::F);
    app.type_text("number 1");
    app.settle();
    app.sees("1 / 15");
    app.key(Modifiers::NONE, Key::Enter);
    app.sees("2 / 15");
    app.fill(At::Middle, 0, &sha[..8]);
    app.settle();
    app.sees("1 / 1");
    assert!(app.has(At::Middle, "Number 4"), "scrolled to it");
    assert!(app.has(At::Panel, "Number 4"), "and selected it");
}

#[test]
fn find_commits_by_a_changed_text() {
    let home = Home::new();
    let repo = Repo::new("changed-text");
    repo.commit("src/calc.rs", &format!("{}fn total() {{}}\n", "// filler\n".repeat(200)), "Add the sum");
    repo.commit("src/calc.rs", &format!("{}pub fn total() {{}}\n", "// filler\n".repeat(200)), "Make it public");
    repo.commit("src/calc.rs", "// nothing\n", "Remove the sum");
    repo.commit("a.txt", "two\n", "Unrelated");
    let mut app = home.open(&[&repo]);
    app.key(Modifiers::COMMAND, Key::F);
    app.click("Changed text");
    app.type_text("TOTAL()");
    // It starts by itself.
    app.wait("the matches", |a| a.mentions("1 / 2"));
    app.settle();
    assert!(app.has(At::Panel, "Remove the sum"), "selected the newest match");
    app.key(Modifiers::NONE, Key::Enter);
    app.sees("2 / 2");
    app.key(Modifiers::SHIFT, Key::Enter);
    app.sees("1 / 2");
    app.key(Modifiers::NONE, Key::Enter);
    app.sees("2 / 2");
    assert!(app.has(At::Panel, "Add the sum"));

    // The file opens at the text, and the search is still there afterwards.
    app.click_at(At::Middle, "calc.rs");
    app.sees("1 / 1");
    assert!(app.mentions("fn total() {}"), "scrolled to it");
    app.click("Close diff");
    app.sees("2 / 2");
}

#[test]
fn a_changed_text_search_can_be_changed_or_closed() {
    let home = Home::new();
    let repo = Repo::new("changed-text-close");
    repo.commit("b.txt", "needle\n", "Second");
    repo.commit("c.txt", "needle\n", "Third");
    std::fs::remove_file(repo.dir.join("b.txt")).unwrap();
    std::fs::remove_file(repo.dir.join("c.txt")).unwrap();
    repo.commit("n.txt", "", "Both gone");
    let mut app = home.open(&[&repo]);
    app.key(Modifiers::COMMAND, Key::F);
    app.click("Changed text");
    app.type_text("needle");
    app.key(Modifiers::NONE, Key::Enter);
    app.sees("1 / 3");
    // Several files: they are listed.
    app.click_at(At::Middle, "2 files");
    assert!(app.has(At::Middle, "b.txt") && app.has(At::Middle, "c.txt"));
    app.key(Modifiers::NONE, Key::Escape);

    // A commit made meanwhile is searched too.
    repo.commit("d.txt", "needle\n", "Fourth");
    app.refresh();
    app.sees("1 / 4");

    app.fill(At::Middle, 0, "nowhere");
    app.sees_not("1 / 4");
    app.sees_not("No matches");
    app.wait("the end of the search", |a| a.mentions("No matches"));
    // The same words, looked up in the commits' own details.
    app.click("Commit info");
    app.fill(At::Middle, 0, "third");
    app.settle();
    app.sees("1 / 1");
    app.key(Modifiers::NONE, Key::Escape);
    app.sees_not("Changed text");
}

#[test]
fn a_changed_text_search_waits_for_a_pause_and_for_more_than_a_letter() {
    let home = Home::new();
    let repo = Repo::new("changed-text-pause");
    repo.commit("b.txt", "xylophone\n", "Second");
    repo.commit("b.txt", "xy\n", "Third");
    repo.commit("a.txt", "two\n", "Fourth");
    let mut app = home.open(&[&repo]);
    app.key(Modifiers::COMMAND, Key::F);
    app.click("Changed text");
    app.type_text("x");
    app.steps(20);
    app.sees("Press Enter to search");
    app.sees_not(" / ");
    // Each letter comes before the pause is over.
    for letter in ["y", "l", "o", "p"] {
        app.type_text(letter);
        app.steps(1);
        assert!(app.state().idle(), "not searching yet");
        app.sees_not("Press Enter to search");
    }
    app.wait("the matches", |a| a.mentions("1 / 2"));
    app.settle();
    assert!(app.has(At::Panel, "Third"));

    // Enter doesn't wait, and is the way to look for a single letter.
    app.fill(At::Middle, 0, "x");
    app.key(Modifiers::NONE, Key::Enter);
    app.sees("1 / 1");
    assert!(app.has(At::Panel, "Second"));

    // What was typed for the commits' details is looked up in the changes too.
    app.click("Commit info");
    app.fill(At::Middle, 0, "two");
    app.click("Changed text");
    app.wait("the match", |a| a.mentions("1 / 1"));
    app.settle();
    assert!(app.has(At::Panel, "Fourth"));

    // Closed during the pause: nothing starts.
    app.fill(At::Middle, 0, "xylophone");
    app.press_only(Key::Escape);
    app.steps(10);
    app.sees_not("Changed text");
    assert!(app.has(At::Panel, "Fourth"));
}

#[test]
fn a_changed_text_search_leaves_a_commit_picked_meanwhile_alone() {
    let home = Home::new();
    let repo = Repo::new("changed-text-away");
    repo.commit("b.txt", "needle\n", "Second");
    repo.commit("a.txt", "two\n", "Third");
    let mut app = home.open(&[&repo]);
    app.key(Modifiers::COMMAND, Key::F);
    app.click("Changed text");
    let first = app.item(At::Middle, "First").rect.center();
    app.type_text("needle");
    // Within the pause.
    app.click_pos(first);
    app.wait("the match", |a| a.mentions("1 matches"));
    app.settle();
    assert!(app.has(At::Panel, "First"));
    let field = app.fields(At::Middle)[0];
    app.click_pos(field.center());
    app.key(Modifiers::NONE, Key::Enter);
    assert!(app.has(At::Panel, "Second"));
}

#[test]
fn a_changed_text_search_reports_what_git_cant_read() {
    let home = Home::new();
    let repo = Repo::new("changed-text-broken");
    repo.commit("b.txt", "needle\n", "Second");
    let blob = repo.sha("HEAD:b.txt");
    repo.commit("b.txt", "other\n", "Third");
    repo.commit("a.txt", "two\n", "Fourth");
    let object = repo.dir.join(".git/objects").join(&blob[..2]).join(&blob[2..]);
    let hidden = repo.dir.join(".git/hidden");
    std::fs::rename(&object, &hidden).unwrap();
    let mut app = home.open(&[&repo]);
    app.key(Modifiers::COMMAND, Key::F);
    app.click("Changed text");
    app.type_text("needle");
    app.wait("the error", |a| a.mentions("The search stopped: "));
    app.sees_not("No matches");
    // Enter tries again.
    std::fs::rename(&hidden, &object).unwrap();
    app.key(Modifiers::NONE, Key::Enter);
    app.sees_not("The search stopped: ");
    app.sees("1 / 2");
}

#[test]
fn the_classic_graph_has_the_same_menus() {
    let home = Home::new();
    let repo = Repo::new("classic");
    repo.commit("b.txt", "b\n", "Second");
    let mut app = home.open_with(&[&repo], "[ui]\nclassic_graph = true");
    app.click_at(At::Middle, "First");
    assert!(app.has(At::Panel, "a.txt"));
    app.menu(At::Middle, "First", &["Copy SHA"]);
    assert_eq!(app.copied(), repo.sha("HEAD~1"));
    app.menu(At::Middle, "First", &["Create branch here…"]);
    app.type_text("old");
    app.click("Create");
    assert_eq!(repo.sha("old"), repo.sha("main~1"));
}

#[test]
fn changes_made_elsewhere_show_up_by_themselves() {
    let home = Home::new();
    let repo = Repo::new("watch");
    let mut app = home.open(&[&repo]);
    repo.write("surprise.txt", "x");
    app.wait("the new file", |a| a.has(At::Middle, "// Changes"));
}

#[test]
fn bring_lost_commits_back() {
    let home = Home::new();
    let repo = Repo::new("lost");
    repo.git(&["switch", "-qc", "experiment"]);
    repo.commit("e.txt", "1\n", "Try something");
    repo.commit("e.txt", "2\n", "Try harder");
    let tip = repo.sha("HEAD");
    repo.git(&["switch", "-q", "main"]);
    repo.git(&["branch", "-q", "-D", "experiment"]);
    repo.commit("b.txt", "b\n", "Second");
    repo.git(&["commit", "-q", "--amend", "-m", "Second, reworded"]);
    let mut app = home.open(&[&repo]);
    app.menu(At::Sidebar, "LOCAL", &["Find lost commits…"]);
    app.wait("the list", |a| a.has(At::Middle, "Try harder"));
    // An amended commit isn't lost work; it is there on request.
    assert!(!app.has(At::Middle, "Second"));
    app.click("Show older versions of commits that are still in the history (1)");
    assert!(app.has(At::Middle, "Second"));
    app.click_at(At::Middle, "Try harder");
    app.wait("its files", |a| a.has(At::Middle, "e.txt"));
    app.click("Create branch here…");
    app.click("Create");
    assert_eq!(repo.sha("experiment"), tip, "under its old name");
    assert_eq!(repo.head(), "main");
    app.menu(At::Sidebar, "LOCAL", &["Find lost commits…"]);
    app.wait("the list", |a| a.mentions("No lost work found"));
}

#[test]
fn revert_a_merge() {
    let home = Home::new();
    let repo = Repo::new("revert-merge");
    repo.git(&["switch", "-qc", "feature"]);
    repo.commit("feature.txt", "f\n", "Feature work");
    repo.git(&["switch", "-q", "main"]);
    repo.commit("b.txt", "b\n", "Main work");
    repo.git(&["merge", "-q", "--no-ff", "-m", "Merge the feature", "feature"]);
    let mut app = home.open(&[&repo]);
    app.menu(At::Middle, "Merge the feature", &["Revert merge…"]);
    app.wait("the question", |a| a.mentions("Which side should stay?"));
    app.sees("received the merge · undoes 1 commits, 1 files");
    app.click("Revert merge");
    assert_eq!(repo.log("main")[0], "Revert \"Merge the feature\"");
    assert!(!repo.dir.join("feature.txt").exists() && repo.dir.join("b.txt").exists());

    // Once more: nothing is left to undo on that side.
    app.menu(At::Middle, "Merge the feature", &["Revert merge…"]);
    app.wait("the question", |a| a.mentions("received the merge · nothing to undo"));
    assert!(!app.item(At::Middle, "Revert merge").enabled);
    app.click("Cancel");
    app.undo();
    assert!(repo.dir.join("feature.txt").exists());

    // Changed again since the merge: the question names the file, and git stops there.
    repo.commit("feature.txt", "changed later\n", "Later");
    app.refresh();
    app.menu(At::Middle, "Merge the feature", &["Revert merge…"]);
    app.wait("the question", |a| a.mentions("These files were changed again after the merge."));
    assert!(app.has(At::Middle, "feature.txt"));
    app.click("Revert merge");
    assert!(!app.mentions("hint:"));
    app.failed("feature.txt deleted in");
    app.sees("Revert in progress");
    app.click("Abort");
    app.click_nth(At::Any, "Abort", 1);
    assert_eq!((repo.status(), repo.read("feature.txt")), (String::new(), "changed later\n".into()));

    app.double_click(At::Sidebar, "feature");
    app.menu(At::Middle, "Merge the feature", &["Revert merge…"]);
    app.wait("the reason", |a| a.mentions("This merge isn't in the history of the checked-out branch"));
}

/// Selects these commits, which are on screen.
fn select(app: &mut App, summaries: &[&str]) {
    app.click_at(At::Middle, summaries[0]);
    for s in &summaries[1..] {
        app.click_with(At::Middle, s, Modifiers::COMMAND);
    }
}

/// The end of an operation leaves only HEAD selected, which was one of several before.
#[test]
fn the_panel_is_filled_after_several_commits_were_selected() {
    let home = Home::new();
    let repo = Repo::new("panel-filled");
    repo.git(&["switch", "-qc", "side"]);
    repo.commit("s.txt", "s\n", "Side work");
    repo.git(&["switch", "-q", "main"]);
    repo.commit("b.txt", "1\n", "Add b");
    repo.commit("c.txt", "1\n", "Add c");
    repo.git(&["merge", "-q", "--no-commit", "--no-ff", "side"]);
    let mut app = home.open(&[&repo]);
    select(&mut app, &["Add b", "Add c"]);
    repo.git(&["merge", "--abort"]);
    app.refresh();
    app.wait("the commit's file", |a| a.has(At::Panel, "c.txt"));
    assert!(!app.has(At::Panel, "b.txt"));
}

#[test]
fn revert_several_commits() {
    let home = Home::new();
    let repo = Repo::new("revert-several");
    repo.git(&["branch", "side"]);
    for name in ["b", "c", "d"] {
        repo.commit(&format!("{name}.txt"), "1\n", &format!("Add {name}"));
    }
    repo.git(&["switch", "-q", "side"]);
    repo.commit("s.txt", "s\n", "Side work");
    repo.git(&["switch", "-q", "main"]);
    let start = repo.sha("main");
    let mut app = home.open(&[&repo]);

    // Closing the menu changes nothing.
    select(&mut app, &["Add b", "Add d"]);
    app.menu(At::Middle, "Add d", &[]);
    app.sees("Revert 2 commits");
    app.key(Modifiers::NONE, Key::Escape);
    assert_eq!(repo.sha("main"), start);

    app.menu(At::Middle, "Add d", &["Revert 2 commits"]);
    app.done("Revert 2 commits done");
    assert_eq!(repo.log("main")[..2], ["Revert \"Add b\"", "Revert \"Add d\""]);
    assert!(!repo.dir.join("b.txt").exists() && repo.dir.join("c.txt").exists() && !repo.dir.join("d.txt").exists());
    app.undo();
    assert_eq!((repo.sha("main"), repo.status()), (start.clone(), String::new()));

    // An uncommitted change is in the way of the second one: nothing happens to the first either.
    repo.write("b.txt", "edited\n");
    app.refresh();
    select(&mut app, &["Add b", "Add d"]);
    app.menu(At::Middle, "Add d", &["Revert 2 commits"]);
    app.failed("Nothing was changed: git couldn't go through all of the commits.");
    assert_eq!((repo.sha("main"), repo.read("b.txt")), (start, "edited\n".into()));
    app.sees_not("Revert in progress");

    // A commit of another branch, and the first commit.
    for (other, why) in [("Side work", "Only commits in the checked-out branch's history can be reverted."), ("First", "Not available for merge commits and the first commit.")] {
        select(&mut app, &["Add d", other]);
        app.menu(At::Middle, "Add d", &[]);
        assert!(!app.item(At::Any, "Revert 2 commits").enabled);
        app.hover(At::Any, "Revert 2 commits");
        app.wait("the reason", |a| a.mentions(why));
        app.key(Modifiers::NONE, Key::Escape);
    }
}

#[test]
fn revert_several_commits_with_a_conflict() {
    let home = Home::new();
    let repo = Repo::new("revert-conflict");
    for name in ["b", "c", "d"] {
        repo.commit(&format!("{name}.txt"), "1\n", &format!("Add {name}"));
    }
    repo.commit("c.txt", "2\n", "Change c");
    let start = repo.sha("main");
    let mut app = home.open(&[&repo]);
    let stop = |app: &mut App| {
        select(app, &["Add d", "Add c", "Add b"]);
        app.menu(At::Middle, "Add d", &["Revert 3 commits"]);
        app.failed("could not revert");
        app.sees("Revert in progress");
        app.sees("· 1 more commits after this one");
    };

    stop(&mut app);
    app.click("Abort");
    app.sees("Everything goes back to how it was before it started");
    app.click_nth(At::Any, "Abort", 1);
    assert_eq!((repo.sha("main"), repo.status()), (start.clone(), String::new()));

    // Not skipped after all, then skipped.
    stop(&mut app);
    app.click("Skip");
    app.click("Cancel");
    app.sees("Revert in progress");
    app.click("Skip");
    app.click_nth(At::Any, "Skip", 1);
    assert_eq!(repo.log("main")[..3], ["Revert \"Add b\"", "Revert \"Add d\"", "Change c"]);
    app.sees_not("Revert in progress");

    // Resolved: the last commit follows by itself.
    repo.git(&["reset", "-q", "--hard", &start]);
    app.refresh();
    stop(&mut app);
    repo.git(&["rm", "-q", "c.txt"]);
    app.refresh();
    app.click("Continue");
    app.done("Revert continue done");
    assert_eq!(repo.log("main")[..3], ["Revert \"Add b\"", "Revert \"Add c\"", "Revert \"Add d\""]);

    // Committed by hand: the rest still waits, and giving up keeps that commit.
    repo.git(&["reset", "-q", "--hard", &start]);
    app.refresh();
    stop(&mut app);
    repo.git(&["rm", "-q", "c.txt"]);
    repo.git(&["commit", "-qm", "By hand"]);
    app.refresh();
    app.sees("Revert in progress");
    assert!(!app.has(At::Any, "Skip"));
    app.click("Abort");
    app.sees("the commits made so far stay");
    app.click_nth(At::Any, "Abort", 1);
    app.sees_not("Revert in progress");
    assert_eq!(repo.log("main")[0], "By hand");
}

#[test]
fn reverting_over_an_ignored_file_is_asked_about() {
    let home = Home::new();
    let repo = Repo::new("revert-ignored");
    repo.commit("local.env", "old\n", "Add settings");
    repo.git(&["rm", "-q", "--cached", "local.env"]);
    repo.commit(".gitignore", "*.env\n", "Stop tracking");
    repo.commit("b.txt", "b\n", "Add b");
    repo.write("local.env", "mine\n");
    let start = repo.sha("main");
    let mut app = home.open(&[&repo]);
    let revert = |app: &mut App| {
        select(app, &["Add b", "Stop tracking"]);
        app.menu(At::Middle, "Add b", &["Revert 2 commits"]);
        app.wait("the question", |a| a.mentions("Write over ignored files?"));
        app.sees("local.env");
    };
    revert(&mut app);
    app.click("Cancel");
    assert_eq!((repo.sha("main"), repo.read("local.env")), (start, "mine\n".into()));
    revert(&mut app);
    app.click("Overwrite");
    app.done("Revert 2 commits done");
    assert_eq!(repo.read("local.env"), "old\n");
}

/// The next commit conflicts in the same file: the resolution on screen was for the skipped one.
#[test]
fn skipping_to_another_conflict_closes_the_old_one() {
    let home = Home::new();
    let repo = Repo::new("revert-skip");
    for text in ["2", "3", "4"] {
        repo.commit("a.txt", &format!("{text}\n"), &format!("Set {text}"));
    }
    let mut app = home.open(&[&repo]);
    select(&mut app, &["Set 2", "Set 3"]);
    app.menu(At::Middle, "Set 3", &["Revert 2 commits"]);
    app.click_at(At::Panel, "a.txt");
    app.sees("Save and mark resolved");
    app.click("Skip");
    app.click_nth(At::Any, "Skip", 1);
    app.failed("could not revert");
    app.sees("Revert in progress");
    app.sees_not("more commits after this one");
    app.sees_not("Save and mark resolved");
}

/// Continue used to finish only the commit git had stopped at and forget the later ones.
#[test]
fn cherry_pick_goes_on_after_a_conflict() {
    let home = Home::new();
    let repo = Repo::new("pick-several");
    repo.git(&["switch", "-qc", "side"]);
    repo.commit("a.txt", "side\n", "Change a");
    repo.commit("b.txt", "b\n", "Add b");
    repo.git(&["switch", "-q", "main"]);
    repo.commit("a.txt", "main\n", "Main work");
    let mut app = home.open(&[&repo]);
    select(&mut app, &["Change a", "Add b"]);
    app.menu(At::Middle, "Add b", &["Cherry-pick 2 commits"]);
    app.sees("Cherry-pick in progress");
    repo.write("a.txt", "both\n");
    repo.git(&["add", "a.txt"]);
    app.refresh();
    app.click("Continue");
    app.done("Cherry-pick continue done");
    assert_eq!(repo.log("main")[..3], ["Add b", "Change a", "Main work"]);
    app.sees_not("in progress");
}

#[test]
fn add_co_authors() {
    let home = Home::new();
    let repo = Repo::new("co-authors");
    repo.git(&["-c", "user.name=Ada", "-c", "user.email=ada@example.com", "commit", "-q", "--allow-empty", "-m", "By Ada"]);
    repo.write("a.txt", "two\n");
    let trailers = |rev: &str| repo.git(&["log", "-1", "--format=%(trailers:key=Co-authored-by,valueonly)", rev]);
    let mut app = home.open(&[&repo]);
    app.click_at(At::Panel, "Add co-author");
    assert!(!app.mentions("Tester <tester@example.com>"), "not the author of the commit");
    app.click("Ada <ada@example.com>");
    app.type_text("Bo <bo@example.com>");
    app.key(Modifiers::NONE, Key::Enter);
    app.key(Modifiers::NONE, Key::Escape);
    app.sees("Co-authors (2)");
    // A description typed after them still ends up above, where git expects them last.
    app.commit("Together", "Stage Changes to Commit");
    assert_eq!(trailers("HEAD"), "Ada <ada@example.com>\nBo <bo@example.com>");

    // Take one off again, in the finished commit.
    app.click("Click to edit the commit message");
    app.click_at(At::Panel, "Co-authors (2)");
    app.click("Bo <bo@example.com>");
    app.key(Modifiers::NONE, Key::Escape);
    app.click("Update message");
    assert_eq!(trailers("HEAD"), "Ada <ada@example.com>");
    assert_eq!(repo.log("main"), ["Together", "By Ada", "First"]);
}

#[test]
fn write_a_recent_message_again() {
    let home = Home::new();
    let repo = Repo::new("messages");
    repo.commit("a.txt", "two\n", "Update list\n\nRefs: #12");
    repo.git(&["-c", "user.name=Ada", "-c", "user.email=ada@example.com", "commit", "-q", "--allow-empty", "--author=Ada <ada@example.com>", "-m", "Undone"]);
    repo.git(&["reset", "-q", "--hard", "HEAD~1"]);
    repo.write("a.txt", "three\n");
    let mut app = home.open(&[&repo]);
    let summary = app.fields(At::Panel).len() - 2;

    // Closing the list changes nothing.
    app.fill(At::Panel, summary, "Typed by hand");
    app.click_at(At::Panel, "Recent messages");
    app.wait("the list", |a| a.mentions("Undone"));
    app.key(Modifiers::NONE, Key::Escape);
    app.sees_not("Undone");
    app.sees_not("Bring back what I had written");

    // Found by its description, taken with Enter; what was typed comes back on request.
    app.click_at(At::Panel, "Recent messages");
    app.wait("the list", |a| a.mentions("Undone"));
    app.type_text("nothing like it");
    app.sees("No matches");
    app.key(Modifiers::NONE, Key::Enter);
    app.sees("No matches");
    app.key(Modifiers::COMMAND, Key::A);
    app.type_text("#12");
    app.sees_not("Undone");
    app.key(Modifiers::NONE, Key::Enter);
    app.sees_not("Typed by hand");
    app.click_at(At::Panel, "Bring back what I had written");
    app.sees("Typed by hand");
    app.sees_not("Bring back what I had written");

    app.click_at(At::Panel, "Recent messages");
    app.wait("the list", |a| a.mentions("Undone"));
    // The same text is in the graph, behind the list.
    let row = app.items().into_iter().filter(|i| i.text == "Update list").max_by(|a, b| a.rect.left().total_cmp(&b.rect.left())).unwrap();
    app.click_pos(row.rect.center());
    app.click_at(At::Panel, "Stage Changes to Commit");
    app.done("Commit done");
    assert_eq!(repo.git(&["log", "-1", "--format=%B"]), "Update list\n\nRefs: #12");
    assert_eq!(repo.log("main"), ["Update list", "Update list", "First"]);
    app.sees_not("Bring back what I had written");
}

#[test]
fn recent_messages_before_the_first_commit_and_after_an_error() {
    let home = Home::new();
    let repo = Repo::empty("no-messages");
    repo.write("a.txt", "one\n");
    let mut app = home.open(&[&repo]);
    app.click_at(At::Panel, "Recent messages");
    app.wait("the answer", |a| a.mentions("You haven't committed anything here yet."));
    app.key(Modifiers::NONE, Key::Escape);

    // A failure is not shown as an empty list.
    repo.write(".git/HEAD", "damaged");
    app.click_at(At::Panel, "Recent messages");
    app.wait("the error", |a| a.mentions("corrupted"));
    app.sees_not("You haven't committed anything here yet.");
}

/// Types in the commit box: 0 is the summary, 1 the description. The file filter above them comes and goes.
fn fill_message(app: &mut App, field: usize, text: &str) {
    let summary = app.fields(At::Panel).len() - 2;
    app.fill(At::Panel, summary + field, text);
}

#[test]
fn commit_from_the_keyboard() {
    let home = Home::new();
    let repo = Repo::new("keyboard");
    repo.write("a.txt", "two\n");
    repo.write("new.txt", "new\n");
    let mut app = home.open(&[&repo]);
    app.hover(At::Panel, "a.txt");
    app.click("Stage File");

    // From the summary: only what is staged, like the button.
    fill_message(&mut app, 0, "Change a");
    app.key(Modifiers::COMMAND, Key::Enter);
    app.done("Commit done");
    assert_eq!(repo.log("main"), ["Change a", "First"]);
    assert_eq!(repo.status(), "?? new.txt");

    // From the description, where Enter alone starts a new line and other combinations do nothing.
    fill_message(&mut app, 0, "Add new");
    fill_message(&mut app, 1, "one");
    app.key(Modifiers::NONE, Key::Enter);
    app.type_text("two");
    app.key(Modifiers::COMMAND | Modifiers::SHIFT, Key::Enter);
    app.key(Modifiers::COMMAND | Modifiers::ALT, Key::Enter);
    assert_eq!(repo.log("main"), ["Change a", "First"]);
    app.key(Modifiers::COMMAND, Key::Enter);
    app.done("Commit done");
    assert_eq!(repo.git(&["log", "-1", "--format=%B"]), "Add new\n\none\ntwo");
    assert_eq!(repo.status(), "");
    app.undo();
    assert_eq!(repo.log("main"), ["Change a", "First"]);

    // Amending works the same way.
    app.click_nth(At::Panel, "Amend previous commit", 0);
    fill_message(&mut app, 0, "Change a, add new");
    app.key(Modifiers::COMMAND, Key::Enter);
    app.done("Amend done");
    assert_eq!(repo.log("main"), ["Change a, add new", "First"]);
}

#[test]
fn the_commit_shortcut_says_why_it_refuses() {
    let home = Home::new();
    let repo = conflicting("keyboard-refused");
    repo.write("new.txt", "new\n");
    let mut app = home.open(&[&repo]);

    // Without a summary the cursor goes there.
    fill_message(&mut app, 1, "Only a description");
    app.key(Modifiers::COMMAND, Key::Enter);
    app.failed("Write a commit summary first.");
    app.type_text("Typed in the summary");
    app.sees("Typed in the summary");

    // Outside the two boxes it does nothing.
    app.click_at(At::Sidebar, "LOCAL");
    app.key(Modifiers::COMMAND, Key::Enter);
    app.click_at(At::Sidebar, "LOCAL");
    assert_eq!(repo.log("main"), ["Our change", "First"]);

    app.menu(At::Sidebar, "other", &["Merge 'other' into 'main'"]);
    app.failed("Merge other failed");
    fill_message(&mut app, 0, "Too early");
    app.key(Modifiers::COMMAND, Key::Enter);
    app.failed("Resolve the conflicts first.");
    app.sees("Too early");
    assert_eq!(repo.log("main"), ["Our change", "First"]);
}

#[test]
fn change_the_author() {
    let home = Home::new();
    let repo = Repo::new("author");
    let by = |name: &str, message: &str| {
        let (user, email) = (format!("user.name={name}"), format!("user.email={name}@example.com"));
        repo.git(&["-c", &user, "-c", &email, "commit", "-q", "--allow-empty", "-m", message]);
    };
    by("wrong", "Second");
    by("wrong", "Third");
    by("Other", "Fourth");
    repo.write("a.txt", "not committed\n");
    let authors = || repo.git(&["log", "--format=%an", "main"]).replace('\n', " ");
    let mut app = home.open(&[&repo]);
    app.click_at(At::Middle, "Third");
    app.click_with(At::Middle, "Second", Modifiers::COMMAND);
    app.menu(At::Middle, "Second", &["Change author…"]);
    app.wait("the dialog", |a| a.mentions("Change the author of 2 commits"));
    app.sees("wrong <wrong@example.com>");
    app.fill(At::Middle, 1, "not an email <");
    assert!(!app.item(At::Middle, "Change author").enabled);
    app.fill(At::Middle, 1, "tester@example.com");
    app.click("Change author");
    assert_eq!(authors(), "Other Tester Tester Tester");
    assert_eq!(repo.read("a.txt"), "not committed\n");

    // The versions with the wrong author aren't lost work.
    app.menu(At::Sidebar, "LOCAL", &["Find lost commits…"]);
    app.wait("the list", |a| a.mentions("No lost work found"));
    app.click("Cancel");
    app.undo();
    assert_eq!(authors(), "Other wrong wrong Tester");
}

#[test]
fn commits_travel_as_a_patch_file() {
    let home = Home::new();
    let folder = home.path();
    let repo = Repo::new("patch");
    repo.commit("b.txt", "b\n", "Add b");
    repo.commit("a.txt", "two\n", "Change a");
    repo.git(&["switch", "-qc", "side", "HEAD~2"]);
    repo.commit("s.txt", "s\n", "Side work");
    repo.git(&["switch", "-q", "main"]);
    repo.git(&["merge", "-q", "--no-ff", "-m", "Merge side", "side"]);
    let other = Repo::new("patch-other");
    let mut app = home.open(&[&repo, &other]);
    let answer = |path: &std::path::Path| crate::system::state().picks.push_back(path.to_owned());

    // No answer is a cancelled file picker.
    app.menu(At::Middle, "Change a", &["More", "Save as patch…"]);
    assert!(!std::fs::read_dir(&folder).unwrap().flatten().any(|e| e.path().extension().is_some_and(|x| x == "patch")));
    let sha = repo.sha("main~1");
    answer(&folder);
    app.menu(At::Middle, "Change a", &["More", "Save as patch…"]);
    app.done(&format!("Save patch: {}-Change-a.patch done", &sha[..7]));
    assert!(folder.join(format!("{}-Change-a.patch", &sha[..7])).exists());

    let file = folder.join("two.patch");
    answer(&file);
    app.click_at(At::Middle, "Change a");
    app.click_with(At::Middle, "Add b", Modifiers::COMMAND);
    app.menu(At::Middle, "Add b", &["Save 2 commits as patch…"]);
    app.done("Save patch: two.patch done");

    app.click_at(At::Middle, "Merge side");
    let row = app.item(At::Middle, "Merge side").rect.center();
    app.menu_pos(row, &["More"]);
    assert!(!app.item(At::Any, "Save as patch…").enabled, "a merge can't be a patch");
    app.key(Modifiers::NONE, Key::Escape);

    app.click("patch-other");
    answer(&file);
    app.menu(At::Sidebar, "LOCAL", &["Apply patch file…"]);
    app.wait("the preview", |a| a.has(At::Middle, "Apply two.patch?"));
    app.sees("These commits are added to 'main'");
    assert!(app.has(At::Middle, "Add b  ·  Tester") && app.has(At::Middle, "Change a  ·  Tester"));
    app.sees("Changed files: 2");
    app.click("Cancel");
    assert_eq!(other.log("main"), ["First"]);

    answer(&file);
    app.menu(At::Sidebar, "main", &["Apply patch file…"]);
    app.wait("the preview", |a| a.has(At::Middle, "Apply two.patch?"));
    app.click("Apply patch");
    app.done("Apply patch: two.patch done");
    assert_eq!(other.log("main"), ["Change a", "Add b", "First"]);
    app.undo();
    assert_eq!((other.log("main"), other.status()), (vec!["First".to_owned()], String::new()));
}

#[test]
fn a_patch_that_cannot_be_applied_says_why() {
    let home = Home::new();
    let folder = home.path();
    let repo = Repo::new("patch-refused");
    repo.commit("a.txt", "two\n", "Change a");
    let mail = repo.git(&["format-patch", "--stdout", "-1"]) + "\n";
    let diff = repo.git(&["diff", "HEAD~1"]) + "\n";
    repo.git(&["reset", "-q", "--hard", "HEAD~1"]);
    for (name, text) in [("mail.patch", mail.as_str()), ("plain.diff", &diff), ("notes.txt", "hello\n")] {
        std::fs::write(folder.join(name), text).unwrap();
    }
    let mut app = home.open(&[&repo]);
    let pick = |app: &mut super::support::App, name: &str| {
        crate::system::state().picks.push_back(folder.join(name));
        app.menu(At::Sidebar, "LOCAL", &["Apply patch file…"]);
    };
    pick(&mut app, "notes.txt");
    app.wait("the error", |a| a.state().status().is_some_and(|s| s.1));
    app.failed("Git can't read a patch from this file.");
    app.wait_out_notification();

    // A plain diff goes to the working directory.
    pick(&mut app, "plain.diff");
    app.wait("the preview", |a| a.has(At::Middle, "Apply plain.diff?"));
    app.sees("nothing is committed");
    app.click("Apply patch");
    app.done("Apply patch: plain.diff done");
    assert_eq!((repo.read("a.txt").as_str(), repo.log("main").len()), ("two\n", 1));

    // Commits need a clean working directory.
    pick(&mut app, "mail.patch");
    app.wait("the preview", |a| a.has(At::Middle, "Apply mail.patch?"));
    app.sees("commit or stash them first");
    assert!(!app.item(At::Middle, "Apply patch").enabled);
    app.click("Cancel");

    repo.commit("a.txt", "something else\n", "Ours");
    app.refresh();
    pick(&mut app, "mail.patch");
    app.wait("the preview", |a| a.has(At::Middle, "Apply mail.patch?"));
    app.click("Apply patch");
    app.failed("git couldn't apply the patch");
    assert_eq!((repo.log("main").as_slice(), repo.status().as_str()), (["Ours".to_owned(), "First".to_owned()].as_slice(), ""));
}

#[test]
fn compare_a_commit_with_the_files_on_disk() {
    let home = Home::new();
    let repo = Repo::new("since");
    repo.git(&["tag", "v1"]);
    repo.commit("later.txt", "later\n", "Second");
    repo.write("a.txt", "one\nedited\n");
    repo.write("new.txt", "new\n");
    let mut app = home.open(&[&repo]);

    app.menu(At::Middle, "First", &["Compare with current files"]);
    app.sees("Compared with '");
    for file in ["a.txt", "later.txt", "new.txt"] {
        assert!(app.has(At::Panel, file), "{file}");
    }
    app.click_at(At::Panel, "a.txt");
    app.sees("→ current files");
    assert!(!app.has(At::Middle, "Stage File"), "nothing to stage from here");

    // The list follows the files.
    repo.write("a.txt", "one\n");
    repo.write("newer.txt", "newer\n");
    app.refresh();
    app.wait("the list to follow the files", |a| a.has(At::Panel, "newer.txt") && !a.has(At::Panel, "a.txt"));
    app.click_at(At::Panel, "Close");
    app.sees_not("Compared with '");
    app.sees_not("→ current files");
}

#[test]
fn bring_a_file_back_from_a_comparison() {
    let home = Home::new();
    let repo = Repo::new("since-restore");
    repo.git(&["tag", "v1"]);
    repo.commit("a.txt", "two\n", "Second");
    let sha = repo.git(&["rev-parse", "--short=7", "v1"]);
    let mut app = home.open(&[&repo]);
    app.click_at(At::Sidebar, "TAGS");
    app.menu(At::Sidebar, "v1", &["Compare with current files"]);
    app.sees("Compared with 'v1'");
    let restore = format!("Restore the version in {sha}");

    // An edit that isn't in any commit is not written over.
    repo.write("a.txt", "mine\n");
    app.menu(At::Panel, "a.txt", &[&restore]);
    app.failed("uncommitted");
    assert_eq!(repo.read("a.txt"), "mine\n");

    repo.git(&["restore", "a.txt"]);
    app.menu(At::Panel, "a.txt", &[&restore]);
    assert_eq!(repo.read("a.txt"), "one\n");
    app.wait("the list to become empty", |a| a.mentions("Your files are the same as in this commit."));
}

#[test]
fn one_authors_commits_can_be_picked_out() {
    let home = Home::new();
    let repo = Repo::new("authors");
    let by = |who: &str, summary: &str| repo.git(&["commit", "-q", "--allow-empty", &format!("--author={who}"), "-m", summary]);
    by("ada <ada@work.com>", "Ada one");
    by("Bob <bob@x.com>", "Bob one");
    by("Ada <ada@home.com>", "Ada two");
    let mut app = home.open(&[&repo]);
    for classic in [false, true] {
        app.state_mut().set_classic(classic);
        app.steps(2);
        assert_eq!(app.state().bright().len(), 4);
        app.click_at(At::Middle, "Author: everyone");
        app.click("Ada");
        app.wait("the heading", |a| a.has(At::Middle, "Author: Ada"));
        assert_eq!(app.state().bright(), ["Ada two", "Ada one"], "both spellings and addresses");

        // Searching, and Enter for the first match.
        app.click_at(At::Middle, "Author: Ada");
        app.type_text("BOB@");
        app.key(Modifiers::NONE, Key::Enter);
        app.wait("the heading", |a| a.has(At::Middle, "Author: Bob"));
        assert_eq!(app.state().bright(), ["Bob one"]);

        // Escape changes nothing.
        app.click_at(At::Middle, "Author: Bob");
        app.key(Modifiers::NONE, Key::Escape);
        app.steps(3);
        assert_eq!(app.state().bright(), ["Bob one"]);
        app.click_at(At::Middle, "Author: Bob");
        app.click("Everyone");
        app.wait("the heading", |a| a.has(At::Middle, "Author: everyone"));
    }

    app.menu(At::Middle, "Bob one", &["More", "Pick out the commits of Bob"]);
    assert_eq!(app.state().bright(), ["Bob one"]);
    // New commits count too, and uncommitted changes never fade.
    by("Bob <bob@x.com>", "Bob two");
    repo.write("a.txt", "changed\n");
    app.refresh();
    assert_eq!(app.state().bright()[1..], ["Bob two", "Bob one"]);
}
