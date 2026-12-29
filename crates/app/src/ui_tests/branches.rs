//! Branches, focus, comparing, dragging, undo and worktrees.

use eframe::egui::{Key, Modifiers};

use super::support::{At, Home, Repo};

/// `main` with two commits and `feature/login` with one of its own.
fn two_branches(name: &str) -> Repo {
    let repo = Repo::new(name);
    repo.git(&["switch", "-qc", "feature/login"]);
    repo.commit("login.txt", "login\n", "Add login");
    repo.git(&["switch", "-q", "main"]);
    repo.commit("b.txt", "b\n", "Second");
    repo
}

#[test]
fn create_and_check_out() {
    let home = Home::new();
    let repo = two_branches("create");
    let mut app = home.open(&[&repo]);
    app.click_at(At::Toolbar, "Branch");
    app.type_text("main");
    app.sees("A branch with this name already exists.");
    app.fill(At::Middle, 0, "fix bug");
    app.sees("This isn't a valid branch name.");
    app.fill(At::Middle, 0, "fix/bug");
    app.click("Create");
    app.done("Create branch: fix/bug done");
    assert_eq!(repo.head(), "fix/bug");

    app.double_click(At::Sidebar, "login");
    app.done("Checkout feature/login done");
    assert_eq!(repo.head(), "feature/login");

    app.menu(At::Sidebar, "main", &["Checkout"]);
    assert_eq!(repo.head(), "main");
}

#[test]
fn switching_from_the_keyboard() {
    let home = Home::new();
    let repo = two_branches("switch");
    repo.git(&["branch", "old/login-form"]);
    let mut app = home.open(&[&repo]);

    // Enter alone goes back to the branch used before.
    app.key(Modifiers::COMMAND, Key::B);
    app.sees("You are on 'main'.");
    assert!(!app.has(At::Middle, "main"), "the current branch is no choice");
    app.key(Modifiers::NONE, Key::Enter);
    app.done("Checkout feature/login done");
    assert_eq!(repo.head(), "feature/login");
    app.key(Modifiers::COMMAND, Key::B);
    app.key(Modifiers::NONE, Key::Enter);
    assert_eq!(repo.head(), "main");
    app.undo();
    assert_eq!(repo.head(), "feature/login");
    app.redo();

    // The arrows move the choice while the cursor stays in the box, and stop at the ends.
    app.key(Modifiers::COMMAND, Key::B);
    app.type_text("login");
    for key in [Key::ArrowUp, Key::ArrowDown, Key::ArrowDown] {
        app.key(Modifiers::NONE, key);
    }
    app.key(Modifiers::NONE, Key::Enter);
    app.done("Checkout old/login-form done");
    assert_eq!(repo.head(), "old/login-form");

    // Typing after moving starts from the best match again.
    app.key(Modifiers::COMMAND, Key::B);
    app.key(Modifiers::NONE, Key::ArrowDown);
    app.type_text("mai");
    app.key(Modifiers::NONE, Key::Enter);
    assert_eq!(repo.head(), "main");
}

#[test]
fn switching_with_the_mouse_or_not_at_all() {
    let home = Home::new();
    let repo = two_branches("switch-mouse");
    let mut app = home.open(&[&repo]);

    // Escape and Cancel change nothing, whatever was chosen.
    app.click_at(At::Toolbar, "main");
    app.click_at(At::Middle, "feature/login");
    app.key(Modifiers::NONE, Key::Escape);
    app.sees_not("You are on 'main'.");
    app.key(Modifiers::COMMAND, Key::B);
    app.click("Cancel");
    assert_eq!(repo.head(), "main");

    // An open menu keeps the keyboard.
    app.menu(At::Sidebar, "main", &[]);
    app.key(Modifiers::COMMAND, Key::B);
    app.sees_not("You are on 'main'.");
    app.key(Modifiers::NONE, Key::Escape);

    // Neither a name that doesn't exist nor the current branch can be checked out.
    app.key(Modifiers::COMMAND, Key::B);
    app.type_text("nothing");
    app.sees("No matches");
    assert!(!app.item(At::Middle, "Checkout").enabled);
    app.key(Modifiers::NONE, Key::Enter);
    app.fill(At::Middle, 0, "main");
    app.sees("current");
    assert!(!app.item(At::Middle, "Checkout").enabled);
    app.key(Modifiers::NONE, Key::Enter);
    app.sees("You are on 'main'.");
    app.fill(At::Middle, 0, "log");
    app.double_click(At::Middle, "feature/login");
    assert_eq!(repo.head(), "feature/login");

    // Changes in the way are carried over as with every checkout; a failure is reported.
    repo.git(&["switch", "-q", "main"]);
    repo.write("login.txt", "untracked\n");
    app.refresh();
    app.key(Modifiers::COMMAND, Key::B);
    app.key(Modifiers::NONE, Key::Enter);
    app.failed("login.txt");
    assert_eq!((repo.head(), repo.read("login.txt")), ("main".into(), "untracked\n".into()));
}

#[test]
fn switching_to_a_remote_branch_and_to_one_in_another_worktree() {
    let home = Home::new();
    let repo = two_branches("switch-remote").with_origin();
    let other = repo.colleague();
    other.git(&["switch", "-qc", "feature/theirs"]);
    other.commit("c.txt", "c\n", "Theirs");
    other.git(&["push", "-q", "origin", "feature/theirs"]);
    repo.git(&["fetch", "-q"]);
    let folder = repo.dir.with_file_name("switch-worktree");
    repo.git(&["worktree", "add", "-q", folder.to_str().unwrap(), "feature/login"]);
    let mut app = home.open(&[&repo]);

    app.key(Modifiers::COMMAND, Key::B);
    assert!(!app.has(At::Middle, "origin/main"), "it is here already");
    app.type_text("theirs");
    app.sees("A local branch that tracks it is created and checked out.");
    app.key(Modifiers::NONE, Key::Enter);
    assert_eq!(repo.head(), "feature/theirs");
    assert_eq!(repo.git(&["rev-parse", "--abbrev-ref", "@{u}"]), "origin/feature/theirs");

    app.key(Modifiers::COMMAND, Key::B);
    app.type_text("login");
    app.sees("Another worktree is on this branch");
    app.click("Open in a tab");
    assert!(app.has(At::Toolbar, "switch-worktree") && app.has(At::Toolbar, "feature/login"));
    assert_eq!(repo.head(), "feature/theirs");
}

#[test]
fn switching_waits_for_a_conflict_and_needs_another_branch() {
    let home = Home::new();
    let repo = Repo::new("switch-conflict");
    let mut app = home.open(&[&repo]);
    app.key(Modifiers::COMMAND, Key::B);
    app.sees("There is no other branch.");
    assert!(!app.item(At::Middle, "Checkout").enabled);
    app.click("Cancel");

    repo.git(&["switch", "-qc", "side"]);
    repo.commit("a.txt", "side\n", "Side");
    repo.git(&["switch", "-q", "main"]);
    repo.commit("a.txt", "main\n", "Main");
    assert!(repo.try_git(&["merge", "side"]).is_err());
    app.refresh();
    app.click_at(At::Panel, "a.txt");
    app.sees("All ours");
    app.key(Modifiers::COMMAND, Key::B);
    app.sees_not("You are on");
    app.click_at(At::Toolbar, "main");
    app.sees_not("You are on");
}

#[test]
fn a_long_list_follows_the_arrows() {
    let home = Home::new();
    let repo = Repo::new("switch-long");
    for i in 0..60 {
        repo.git(&["branch", &format!("b{i:02}-{}", "long-".repeat(30))]);
    }
    let mut app = home.open(&[&repo]);
    app.key(Modifiers::COMMAND, Key::B);
    let button = app.item(At::Middle, "Checkout").rect;
    for _ in 0..40 {
        app.press_only(Key::ArrowDown);
    }
    app.settle();
    let row = app.item(At::Middle, &format!("b40-{}", "long-".repeat(30))).rect;
    assert!(row.bottom() < button.top() && row.right() <= button.right() + 8.0, "{row:?} {button:?}");
    assert_eq!(app.item(At::Middle, "Checkout").rect, button, "the dialog stays where it is");
    app.key(Modifiers::NONE, Key::Enter);
    assert!(repo.head().starts_with("b40-"));
}

#[test]
fn rename_and_undo() {
    let home = Home::new();
    let repo = two_branches("rename");
    let mut app = home.open(&[&repo]);
    app.menu(At::Sidebar, "login", &["Rename…"]);
    app.fill(At::Middle, 0, "main");
    app.sees("A branch with this name already exists.");
    app.fill(At::Middle, 0, "feature/signin");
    app.click("Rename");
    assert_eq!(repo.branches(), ["feature/signin", "main"]);
    app.undo();
    assert_eq!(repo.branches(), ["feature/login", "main"]);
    app.redo();
    assert_eq!(repo.branches(), ["feature/signin", "main"]);
}

#[test]
fn delete_asks_and_can_be_undone() {
    let home = Home::new();
    let repo = two_branches("delete");
    let tip = repo.sha("feature/login");
    let mut app = home.open(&[&repo]);
    app.menu(At::Sidebar, "login", &["Delete…"]);
    app.sees("2 commits that aren't on any remote will be lost.");
    app.click("Cancel");
    assert_eq!(repo.branches().len(), 2);
    app.menu(At::Sidebar, "login", &["Delete…"]);
    app.click("Delete");
    assert_eq!(repo.branches(), ["main"]);
    app.undo();
    assert_eq!(repo.sha("feature/login"), tip);
}

#[test]
fn delete_a_folder_of_branches_and_clean_up_merged_ones() {
    let home = Home::new();
    let repo = two_branches("cleanup").with_origin();
    repo.git(&["branch", "merged", "main~1"]);
    for b in ["old/a", "old/b"] {
        repo.git(&["branch", b]);
    }
    let mut app = home.open(&[&repo]);
    app.menu(At::Sidebar, "old", &["Delete the 2 branches in this folder…"]);
    app.sees("Every commit is on a remote; nothing will be lost.");
    app.click("Delete");
    assert_eq!(repo.branches(), ["feature/login", "main", "merged"]);
    app.menu(At::Sidebar, "LOCAL", &["Clean up branches…"]);
    app.click("Delete 1 branches");
    assert_eq!(repo.branches(), ["feature/login", "main"]);
}

#[test]
fn merge_fast_forward_and_rebase_from_the_menu() {
    let home = Home::new();
    let repo = two_branches("merge");
    let mut app = home.open(&[&repo]);
    app.menu(At::Sidebar, "login", &["Merge 'feature/login' into 'main'"]);
    app.done("Merge feature/login done");
    assert_eq!(repo.log("main")[0], "Merge branch 'feature/login'");
    app.undo();
    assert_eq!(repo.log("main"), ["Second", "First"]);

    app.menu(At::Sidebar, "login", &["Rebase 'main' onto 'feature/login'"]);
    assert_eq!(repo.log("main"), ["Second", "Add login", "First"]);
    app.double_click(At::Sidebar, "login");
    app.menu(At::Sidebar, "main", &["Fast-forward 'feature/login' to 'main'"]);
    assert_eq!(repo.sha("feature/login"), repo.sha("main"));
}

#[test]
fn drop_a_branch_on_another() {
    let home = Home::new();
    let repo = two_branches("drag");
    let mut app = home.open(&[&repo]);
    let (from, to) = (app.item(At::Sidebar, "login").rect.center(), app.item(At::Sidebar, "main").rect.center());
    app.drag(from, to);
    app.sees("feature/login → main");
    app.click("Merge feature/login into main");
    assert_eq!(repo.log("main")[0], "Merge branch 'feature/login'");
}

#[test]
fn a_branch_can_be_squash_merged() {
    let home = Home::new();
    let repo = two_branches("squash-merge");
    repo.git(&["switch", "-q", "feature/login"]);
    repo.write("form.txt", "form\n");
    repo.git(&["add", "-A"]);
    repo.git(&["commit", "-q", "--author=Ada <ada@example.com>", "-m", "Add form"]);
    repo.git(&["switch", "-q", "main"]);
    let (main, login) = (repo.sha("main"), repo.sha("feature/login"));
    let mut app = home.open(&[&repo]);

    app.menu(At::Sidebar, "login", &["Squash merge 'feature/login' into 'main'…"]);
    app.wait("the dialog", |a| a.mentions("Commits: 2, changed files: 2"));
    app.click("Cancel");
    assert_eq!((repo.sha("main"), repo.status()), (main.clone(), String::new()));

    app.menu(At::Sidebar, "login", &["Squash merge 'feature/login' into 'main'…"]);
    app.wait("the dialog", |a| a.mentions("Message of the new commit"));
    app.fill(At::Middle, 0, " ");
    assert!(!app.item(At::Middle, "Squash and commit").enabled);
    app.fill(At::Middle, 0, "Login page");
    app.click("Squash and commit");
    app.done("Squash merge feature/login done");
    app.sees_not("Message of the new commit");
    assert_eq!(repo.git(&["log", "-1", "--format=%P %B"]), format!("{main} Login page\n\n- Add login\n- Add form\n\nCo-authored-by: Ada <ada@example.com>"));
    assert_eq!((repo.sha("feature/login"), repo.status()), (login, String::new()));
    app.undo();
    assert_eq!(repo.sha("main"), main);
    app.redo();
    assert_eq!(repo.log("main")[0], "Login page");

    // Git doesn't know the branch is merged; there is only nothing left to commit.
    app.menu(At::Sidebar, "login", &["Squash merge 'feature/login' into 'main'…"]);
    app.wait("the dialog", |a| a.mentions("Message of the new commit"));
    app.click("Squash and commit");
    app.failed("Nothing to merge");
}

#[test]
fn a_failed_squash_merge_changes_nothing_and_keeps_the_message() {
    let home = Home::new();
    let repo = two_branches("squash-merge-conflict");
    repo.commit("login.txt", "ours\n", "Our login");
    repo.write("b.txt", "staged\n");
    repo.git(&["add", "b.txt"]);
    let main = repo.sha("main");
    let mut app = home.open(&[&repo]);
    app.menu(At::Sidebar, "login", &["Squash merge 'feature/login' into 'main'…"]);
    app.wait("the dialog", |a| a.mentions("Your staged changes would end up in the new commit."));
    assert!(!app.item(At::Middle, "Squash and commit").enabled);

    // The warning goes away with the staged change.
    repo.git(&["reset", "-q", "--hard"]);
    app.refresh();
    app.sees_not("Your staged changes would end up");
    app.fill(At::Middle, 0, "Written with care");
    app.click("Squash and commit");
    app.failed("these files conflict");
    app.sees("login.txt");
    assert!(app.has(At::Middle, "Written with care"));
    assert_eq!((repo.sha("main"), repo.status(), repo.read("login.txt")), (main, String::new(), "ours\n".into()));

    // The checked-out branch moves while the dialog is open.
    repo.git(&["switch", "-qc", "other"]);
    app.refresh();
    app.sees("The checked-out branch has changed since this window was opened.");
    assert!(!app.item(At::Middle, "Squash and commit").enabled);
}

#[test]
fn a_merged_branch_or_a_merge_in_progress_opens_no_squash_dialog() {
    let home = Home::new();
    let repo = two_branches("squash-merge-refused");
    repo.git(&["branch", "old", "main~1"]);
    let mut app = home.open(&[&repo]);
    app.menu(At::Sidebar, "old", &["Squash merge 'old' into 'main'…"]);
    app.wait("the refusal", |a| a.mentions("Nothing to merge"));
    app.failed("Nothing to merge");
    app.sees_not("Message of the new commit");
    repo.commit("login.txt", "ours\n", "Our login");
    repo.try_git(&["merge", "feature/login"]).unwrap_err();
    app.refresh();
    app.menu(At::Sidebar, "login", &["Squash merge 'feature/login' into 'main'…"]);
    app.wait("the refusal", |a| a.mentions("Resolve the conflicts or finish the operation in progress first."));
    app.failed("Resolve the conflicts or finish the operation in progress first.");
    app.sees_not("Message of the new commit");
}

#[test]
fn a_dropped_branch_can_be_squash_merged() {
    let home = Home::new();
    let repo = two_branches("squash-merge-drag");
    let mut app = home.open(&[&repo]);
    let (login, main) = (app.item(At::Sidebar, "login").rect.center(), app.item(At::Sidebar, "main").rect.center());
    // The checked-out branch receives the changes, whichever of the two is dragged.
    app.drag(main, login);
    app.click("Squash merge 'feature/login' into 'main'…");
    app.wait("the dialog", |a| a.mentions("Message of the new commit"));
    app.click("Cancel");
    app.drag(login, main);
    app.click("Squash merge 'feature/login' into 'main'…");
    app.wait("the dialog", |a| a.mentions("Message of the new commit"));
    app.click("Squash and commit");
    // The only commit keeps its message.
    assert_eq!(repo.log("main"), ["Add login", "Second", "First"]);
}

#[test]
fn undo_refuses_after_a_change_from_outside() {
    let home = Home::new();
    let repo = two_branches("undo");
    let mut app = home.open(&[&repo]);
    app.double_click(At::Sidebar, "login");
    repo.git(&["branch", "outside"]);
    app.undo();
    app.failed("Can't undo: the repo changed after this operation");
    assert_eq!(repo.head(), "feature/login");
}

#[test]
fn checkout_carries_blocking_changes_along() {
    let home = Home::new();
    let repo = Repo::new("autostash");
    let lines: String = (1..=20).map(|i| format!("line {i}\n")).collect();
    repo.commit("long.txt", &lines, "Long file");
    repo.git(&["switch", "-qc", "other"]);
    repo.commit("long.txt", &lines.replace("line 1\n", "LINE 1\n"), "Change the top");
    repo.git(&["switch", "-q", "main"]);
    repo.write("long.txt", &lines.replace("line 20\n", "LINE 20\n"));
    let mut app = home.open(&[&repo]);
    app.double_click(At::Sidebar, "other");
    app.done("Checkout other done");
    let text = repo.read("long.txt");
    assert!(text.contains("LINE 1\n") && text.contains("LINE 20\n"));
    assert_eq!(repo.git(&["stash", "list"]), "");
}

#[test]
fn focus_shows_only_the_chosen_branches() {
    let home = Home::new();
    let repo = two_branches("focus");
    let mut app = home.open(&[&repo]);
    assert!(app.has(At::Middle, "Second"));
    app.menu(At::Sidebar, "login", &["Focus"]);
    app.sees("In focus: 1/2");
    assert!(app.has(At::Middle, "Add login") && !app.has(At::Middle, "Second"));
    app.click("Show all branches");
    assert!(app.has(At::Middle, "Second"));
}

#[test]
fn compare_two_branches() {
    let home = Home::new();
    let repo = two_branches("compare");
    let mut app = home.open(&[&repo]);
    app.menu(At::Sidebar, "login", &["Compare with 'main'"]);
    app.wait("the comparison", |a| a.mentions("Changes since it split from 'main'"));
    assert!(app.has(At::Panel, "login.txt") && !app.has(At::Panel, "b.txt"));
    app.click_at(At::Panel, "login.txt");
    assert!(app.has(At::Middle, "login"));
    app.click("Swap");
    app.wait("the other side", |a| a.has(At::Panel, "b.txt"));
    app.click_at(At::Panel, "Close");
    app.sees_not("Changes since it split");
}

#[test]
fn find_the_branches_and_tags_with_a_commit() {
    const ASK: &str = "Which branches and tags have it?";
    let home = Home::new();
    let repo = Repo::new("containing").with_origin();
    repo.git(&["branch", "old"]);
    repo.commit("fix.txt", "fix", "Fix");
    repo.git(&["tag", "v1"]);
    repo.git(&["branch", "release/2"]);
    repo.commit("b.txt", "b", "Later");
    let mut app = home.open(&[&repo]);

    app.menu(At::Middle, "Fix", &["More", ASK]);
    app.wait("the list", |a| a.mentions("'main', the checked-out branch, has this commit."));
    for name in ["main", "release/2", "v1", "Local branches", "Tags, oldest first"] {
        assert!(app.has(At::Middle, name), "{name}");
    }
    // Neither the branch from before the fix nor the remote, where it wasn't pushed.
    assert!(!app.has(At::Middle, "old") && !app.has(At::Middle, "origin/main") && !app.has(At::Middle, "Remote branches"));

    app.fill(At::Middle, 0, "REL");
    assert!(app.has(At::Middle, "release/2") && !app.has(At::Middle, "v1"));
    app.fill(At::Middle, 0, "old");
    app.sees("None of the branches and tags with this commit has such a name.");
    app.click_at(At::Middle, "Close");
    app.sees_not("Branches and tags with this commit");

    // A name leads to its commit.
    app.menu(At::Middle, "First", &["More", ASK]);
    app.wait("the list", |a| a.has(At::Middle, "origin/main"));
    app.click_at(At::Middle, "release/2");
    app.sees_not("Branches and tags with this commit");
    assert!(app.has(At::Panel, "fix.txt"), "its commit is selected");
    assert_eq!(repo.head(), "main");
}

#[test]
fn read_what_an_annotated_tag_says() {
    let home = Home::new();
    let repo = Repo::new("tag-details");
    repo.git(&["tag", "-a", "v1", "-m", "Version one", "-m", "Opens whales faster"]);
    repo.commit("b.txt", "b", "Second");
    repo.git(&["tag", "light"]);
    let notes = repo.dir.with_extension("notes");
    std::fs::write(&notes, format!("Signed notes\n{}-----BEGIN SSH SIGNATURE-----\nU1NIU0lH\n-----END SSH SIGNATURE-----\n", "a line\n".repeat(200))).unwrap();
    repo.git(&["tag", "-a", "--cleanup=verbatim", "-F", notes.to_str().unwrap(), "signed"]);
    let mut app = home.open(&[&repo]);
    app.click_at(At::Sidebar, "TAGS");

    app.menu(At::Sidebar, "v1", &["Tag details…"]);
    assert!(app.has(At::Middle, "v1") && app.has(At::Middle, "Tagged commit"));
    app.sees("Opens whales faster");
    app.sees("tagged");
    app.sees_not("This tag is signed.");
    app.click_at(At::Middle, "Copy message");
    assert_eq!(app.copied(), "Version one\n\nOpens whales faster");
    app.key(Modifiers::NONE, Key::Escape);
    app.sees_not("Tagged commit");

    app.menu(At::Sidebar, "light", &["Tag details…"]);
    app.sees("A lightweight tag");
    assert!(!app.has(At::Middle, "Copy message"), "there is nothing to copy");
    app.click_at(At::Middle, "Close");
    app.sees_not("A lightweight tag");

    // The signature is left out, and the notes scroll instead of pushing the buttons off the screen.
    app.menu(At::Sidebar, "signed", &["Tag details…"]);
    app.sees("This tag is signed.");
    app.sees_not("BEGIN SSH SIGNATURE");
    app.click_at(At::Middle, "Close");

    // The commit leads to its place in the graph.
    app.menu(At::Sidebar, "v1", &["Tag details…"]);
    let card = app.items().into_iter().filter(|i| i.text == "First").max_by(|a, b| a.rect.height().total_cmp(&b.rect.height())).unwrap();
    app.click_pos(card.rect.center());
    app.sees_not("Tagged commit");
    assert!(app.has(At::Panel, "a.txt"), "its commit is selected");
    assert_eq!(repo.head(), "main");
}

#[test]
fn a_tag_deleted_from_outside_says_so() {
    let home = Home::new();
    let repo = Repo::new("tag-gone");
    repo.git(&["tag", "-a", "v1", "-m", "Version one"]);
    let mut app = home.open(&[&repo]);
    app.click_at(At::Sidebar, "TAGS");
    let row = app.item(At::Sidebar, "v1").rect;
    app.menu_pos(row.left_center() + eframe::egui::vec2(60.0, 0.0), &[]);
    repo.git(&["tag", "-d", "v1"]);
    app.click_only("Tag details…");
    app.wait("the reason", |a| a.mentions("This tag no longer exists."));
    app.sees_not("Tagged commit");
}

#[test]
fn a_commit_missing_from_the_branch_or_from_all_of_them() {
    const ASK: &str = "Which branches and tags have it?";
    let home = Home::new();
    let repo = two_branches("nowhere");
    let mut app = home.open(&[&repo]);
    app.menu(At::Middle, "Add login", &["More", ASK]);
    app.wait("the list", |a| a.mentions("'main', the checked-out branch, doesn't have this commit."));
    assert!(app.has(At::Middle, "feature/login"));
    app.click_at(At::Middle, "Close");

    repo.git(&["checkout", "-q", "--detach"]);
    repo.commit("loose.txt", "x", "Loose");
    app.refresh();
    app.menu(At::Middle, "Loose", &["More", ASK]);
    app.wait("the answer", |a| a.mentions("No branch or tag has this commit."));
    app.sees_not("the checked-out branch");
    app.key(Modifiers::NONE, Key::Escape);
    app.sees_not("No branch or tag has this commit.");
}

#[test]
fn filter_the_sidebar() {
    let home = Home::new();
    let repo = two_branches("filter");
    let mut app = home.open(&[&repo]);
    app.fill(At::Sidebar, 0, "LOG");
    app.sees("Filtering 1/2");
    assert!(app.has(At::Sidebar, "login") && !app.has(At::Sidebar, "main"));
    app.click("Clear filter");
    assert!(app.has(At::Sidebar, "main"));
}

#[test]
fn a_worktree_opens_in_its_own_tab_and_can_be_removed() {
    let home = Home::new();
    let repo = two_branches("trees");
    let folder = repo.dir.with_file_name("trees-feature-login");
    let mut app = home.open(&[&repo]);
    app.menu(At::Sidebar, "login", &["Create worktree…"]);
    app.click("Create");
    assert!(folder.join("login.txt").exists());
    assert!(app.has(At::Toolbar, "trees-feature-login"), "opened in a tab");
    app.click_at(At::Toolbar, "trees");
    app.menu(At::Sidebar, "trees-feature-login", &["Remove…"]);
    app.sees("The folder is deleted. Branches and their commits are kept.");
    app.click("Remove");
    assert!(!folder.exists() && !app.has(At::Toolbar, "trees-feature-login"));
    assert_eq!(repo.branches(), ["feature/login", "main"]);
}

#[test]
fn tags() {
    let home = Home::new();
    let repo = two_branches("tags").with_origin();
    let mut app = home.open(&[&repo]);
    app.menu(At::Middle, "First", &["Create tag here…"]);
    app.fill(At::Middle, 0, "v1");
    app.fill(At::Middle, 1, "The first release");
    app.click("Create");
    assert_eq!(repo.git(&["tag", "-l", "--format=%(objecttype) %(subject)", "v1"]), "tag The first release");
    app.wait_out_notification();
    app.click_at(At::Sidebar, "TAGS");
    app.menu(At::Sidebar, "v1", &["Push tag to origin"]);
    assert!(repo.git(&["ls-remote", "--tags", "origin"]).contains("refs/tags/v1"));
    app.menu(At::Sidebar, "v1", &["Delete…"]);
    app.click("Also delete it from origin");
    app.click("Delete");
    assert_eq!(repo.git(&["tag"]), "");
    assert_eq!(repo.git(&["ls-remote", "--tags", "origin"]), "");
}

/// `topic`, checked out and pushed, with one commit of its own; `main` is `behind` commits ahead of it, on `origin` too.
fn fallen_behind(name: &str, behind: usize) -> Repo {
    let repo = Repo::new(name).with_origin();
    repo.git(&["switch", "-qc", "topic"]);
    repo.commit("topic.txt", "t\n", "Topic work");
    repo.git(&["push", "-q", "-u", "origin", "topic"]);
    repo.git(&["switch", "-q", "main"]);
    for i in 0..behind {
        repo.commit("main.txt", &format!("{i}\n"), &format!("Main {i}"));
    }
    repo.git(&["push", "-q"]);
    repo.git(&["switch", "-q", "topic"]);
    repo
}

/// As if the last reminder had been on an earlier day.
fn another_day(app: super::support::App) -> super::support::App {
    let path = crate::profile::Config::path().unwrap();
    let mut app = app;
    app.steps(1);
    let text = std::fs::read_to_string(&path).unwrap();
    let today = crate::rebase_guard::today();
    assert!(text.contains(&today), "the reminder was noted: {text}");
    app.restart_after(|| {
        let text = std::fs::read_to_string(&path).unwrap();
        std::fs::write(&path, text.replace(&today, "2020-01-01")).unwrap();
    })
}

#[test]
fn a_branch_that_fell_behind_is_brought_up_once_a_day() {
    const TITLE: &str = "This branch has fallen behind";
    let home = Home::new();
    let repo = fallen_behind("behind", 5);
    repo.write("topic.txt", "not committed\n");
    let mut app = home.open(&[&repo]);
    app.wait("the reminder", |a| a.mentions(TITLE));
    app.sees("origin/main has 5 commits that 'topic' doesn't have yet.");
    app.sees("This branch is already pushed to origin/topic.");
    app.click("Cancel");
    let mut app = app.restart();
    app.steps(40);
    app.sees_not(TITLE);

    // The mark stays and opens it at any time.
    app.click_at(At::Toolbar, "5 behind");
    app.sees(TITLE);
    app.click("Cancel");

    // The next day it comes by itself again; "never" ends that, but not the mark.
    let mut app = another_day(app);
    app.wait("the reminder", |a| a.mentions(TITLE));
    app.click("Don't remind me of this branch again");
    app.click("Cancel");
    let mut app = another_day(app);
    app.steps(40);
    app.sees_not(TITLE);
    app.click_at(At::Toolbar, "5 behind");
    app.sees(TITLE);

    // The uncommitted change survives the rebase, and the mark goes without moving its neighbours.
    let pull = app.item(At::Toolbar, "Pull").rect;
    app.click("Rebase");
    assert_eq!(repo.log("topic")[..2], ["Topic work", "Main 4"]);
    assert_eq!(repo.read("topic.txt"), "not committed\n");
    app.wait("the mark to go", |a| !a.has(At::Toolbar, "5 behind"));
    assert_eq!(app.item(At::Toolbar, "Pull").rect, pull);
}

/// A branch that was updated with a merge before, one others work on, and one without commits.
#[test]
fn every_branch_that_fell_behind_gets_fitting_advice() {
    const TITLE: &str = "This branch has fallen behind";
    let home = Home::new();
    let repo = fallen_behind("behind-ways", 5);
    let more = |from: usize| {
        repo.git(&["switch", "-q", "main"]);
        for i in from..from + 5 {
            repo.commit("main.txt", &format!("{i}\n"), &format!("Main {i}"));
        }
        repo.git(&["push", "-q"]);
        repo.git(&["switch", "-q", "topic"]);
    };
    repo.git(&["merge", "-q", "--no-edit", "main"]);
    more(5);
    let mut app = home.open(&[&repo]);
    app.wait("the reminder", |a| a.mentions(TITLE));
    app.sees("This branch already has merge commits");
    assert!(app.has(At::Middle, "Rebase anyway"));
    app.click_at(At::Middle, "Merge");
    app.done("Merge origin/main done");
    assert_eq!(repo.git(&["rev-list", "--count", "topic..origin/main"]), "0");

    let colleague = repo.colleague();
    repo.git(&["push", "-q"]);
    colleague.git(&["fetch", "-q"]);
    colleague.git(&["switch", "-q", "topic"]);
    colleague.commit("theirs.txt", "x\n", "Their part");
    colleague.git(&["push", "-q"]);
    more(10);
    repo.git(&["fetch", "-q"]);
    app.refresh();
    app.wait("the reminder", |a| a.mentions("Pull them first."));
    app.click_at(At::Middle, "Pull");
    app.done("Pull done");
    app.wait("the reminder", |a| a.mentions("Others have commits on this branch too: "));
    app.click("Cancel");

    repo.git(&["switch", "-qc", "fresh", "main~5"]);
    app.refresh();
    app.wait("the reminder", |a| a.mentions("no commits of its own yet"));
    app.click("Fast-forward");
    assert_eq!(repo.sha("fresh"), repo.sha("main"));
}

#[test]
fn merging_the_main_branch_asks_whether_to_rebase() {
    let home = Home::new();
    let repo = fallen_behind("merge-question", 2);
    let mut app = home.open(&[&repo]);
    app.menu_first(At::Sidebar, "main", &["Merge 'main' into 'topic'"]);
    app.sees("Rebase instead of merging?");
    app.click("Continue with merge");
    assert_eq!(repo.log("topic")[0], "Merge branch 'main' into topic");
    app.undo();
    app.menu_first(At::Sidebar, "main", &["Merge 'main' into 'topic'"]);
    app.click("Rebase");
    assert_eq!(repo.log("topic"), ["Topic work", "Main 1", "Main 0", "First"]);
}

#[test]
fn rebasing_a_shared_branch_names_the_others() {
    let home = Home::new();
    let repo = fallen_behind("shared", 2);
    let colleague = repo.colleague();
    colleague.git(&["switch", "-q", "topic"]);
    colleague.commit("theirs.txt", "x\n", "Their part");
    colleague.git(&["push", "-q"]);
    repo.git(&["pull", "-q"]);
    let mut app = home.open(&[&repo]);
    app.menu_first(At::Sidebar, "main", &["Rebase 'topic' onto 'main'"]);
    app.sees("Others work on 'topic' too");
    app.click("Copy");
    assert!(app.copied().contains("git reset --hard origin/topic"));
    app.click("Cancel");
    assert_eq!(repo.log("topic")[0], "Their part");
    assert_eq!(repo.sha("topic"), repo.sha("origin/topic"), "nothing was rewritten");
    app.menu_first(At::Sidebar, "main", &["Rebase 'topic' onto 'main'"]);
    app.click("Rebase anyway");
    assert_eq!(repo.log("topic")[..3], ["Their part", "Topic work", "Main 1"]);

    // So does dropping a pushed commit.
    repo.git(&["reset", "-q", "--hard", "origin/topic"]);
    app.refresh();
    app.menu(At::Middle, "Topic work", &["Drop commit…"]);
    app.wait("the dialog", |a| a.mentions("Commits to drop"));
    app.click("Drop");
    app.sees("Others work on 'topic' too");
    app.click("Cancel");
    assert_eq!(repo.sha("topic"), repo.sha("origin/topic"));

    // Changing an author rewrites the pushed commits as well.
    app.menu(At::Middle, "Topic work", &["Change author…"]);
    app.wait("the dialog", |a| a.mentions("New author"));
    app.fill(At::Middle, 0, "Someone");
    app.click("Change author");
    app.sees("Others work on 'topic' too");
    app.click("Cancel");
    assert_eq!(repo.sha("topic"), repo.sha("origin/topic"));
    app.menu(At::Middle, "Topic work", &["Change author…"]);
    app.wait("the dialog", |a| a.mentions("New author"));
    app.fill(At::Middle, 0, "Someone");
    app.click("Change author");
    app.click("Change anyway");
    assert_eq!(repo.git(&["log", "-1", "--format=%an", "topic~1"]), "Someone");

    // What the copied text says works for the colleague.
    app.click_at(At::Toolbar, "Push");
    app.click("Force push");
    colleague.commit("more.txt", "x\n", "Not pushed yet");
    colleague.git(&["pull", "-q", "--rebase"]);
    assert_eq!(colleague.log("topic")[..3], ["Not pushed yet", "Their part", "Topic work"]);
    assert_eq!(colleague.git(&["log", "-1", "--format=%an", "topic~2"]), "Someone");
}

#[test]
fn a_merge_can_be_previewed_and_then_done() {
    let home = Home::new();
    let repo = two_branches("merge-preview");
    let (main, login) = (repo.sha("main"), repo.sha("feature/login"));
    let mut app = home.open(&[&repo]);
    app.menu(At::Sidebar, "login", &["Preview merge into 'main'…"]);
    app.wait("the result", |a| a.mentions("No conflicts"));
    app.sees("The merge brings 1 commits and changes 1 files.");
    app.click("Cancel");
    assert_eq!((repo.sha("main"), repo.sha("feature/login"), repo.status()), (main, login.clone(), String::new()));

    // The preview follows the branch while it is open.
    app.menu(At::Sidebar, "login", &["Preview merge into 'main'…"]);
    app.wait("the result", |a| a.mentions("No conflicts"));
    repo.git(&["branch", "-f", "feature/login", "main"]);
    app.refresh();
    app.wait("the new result", |a| a.mentions("so there is nothing to merge"));
    assert!(!app.has(At::Middle, "Merge"));
    repo.git(&["branch", "-f", "feature/login", &login]);
    app.refresh();
    app.wait("the first result", |a| a.mentions("No conflicts"));
    app.click_at(At::Middle, "Merge");
    app.done("Merge feature/login done");
    assert_eq!(repo.log("main")[0], "Merge branch 'feature/login'");
}

#[test]
fn a_merge_preview_names_the_conflicts_and_what_is_in_the_way() {
    let home = Home::new();
    let repo = two_branches("merge-preview-conflict");
    repo.git(&["switch", "-q", "feature/login"]);
    repo.commit("a.txt", "theirs\n", "Their a");
    repo.git(&["rm", "-q", "a.txt"]);
    repo.write("docs/api/a.md", "theirs\n");
    repo.commit("b.txt", "theirs\n", "Their b");
    repo.git(&["switch", "-q", "main"]);
    repo.write("docs/api/a.md", "ours\n");
    repo.commit("a.txt", "ours\n", "Our a");
    repo.write("b.txt", "not committed\n");
    let mut app = home.open(&[&repo]);
    app.menu(At::Sidebar, "login", &["Preview merge into 'main'…"]);
    app.wait("the result", |a| a.mentions("Files that will conflict: 3"));
    assert!(app.has(At::Middle, "a.txt") && app.has(At::Middle, "a.md   docs/api"));
    app.sees("These uncommitted changes are in the way of the merge.");
    assert!(!app.item(At::Middle, "Merge").enabled);

    // The warning goes away with the changes, and the merge has the conflicts it showed.
    repo.git(&["checkout", "-q", "b.txt"]);
    app.refresh();
    app.sees_not("in the way of the merge");
    app.click_at(At::Middle, "Merge");
    app.sees("3 conflicts");
    assert_eq!(repo.status(), "UD a.txt\nAA b.txt\nAA docs/api/a.md\nA  login.txt");

    app.menu(At::Sidebar, "login", &["Preview merge into 'main'…"]);
    app.wait("the result", |a| a.mentions("Files that will conflict: 3"));
    app.sees("Resolve the conflicts or finish the operation in progress first.");
    assert!(!app.item(At::Middle, "Merge").enabled);
}

#[test]
fn a_merge_preview_warns_about_ignored_files_it_writes_over() {
    let home = Home::new();
    let repo = Repo::new("merge-preview-ignored");
    repo.commit(".gitignore", "*.env\n", "Ignore");
    repo.git(&["switch", "-qc", "side"]);
    repo.write("local.env", "theirs\n");
    repo.git(&["add", "-f", "local.env"]);
    repo.git(&["commit", "-q", "-m", "Track it"]);
    repo.git(&["switch", "-q", "main"]);
    repo.write("local.env", "mine\n");
    let mut app = home.open(&[&repo]);
    app.menu(At::Sidebar, "side", &["Preview merge into 'main'…"]);
    app.wait("the result", |a| a.mentions("No conflicts"));
    app.sees("The merge writes over these ignored files");
    assert!(app.has(At::Middle, "local.env"));
    app.click("Cancel");
    assert_eq!(repo.read("local.env"), "mine\n");

    // The plain merge asks as well, each time.
    for _ in 0..2 {
        app.menu(At::Sidebar, "side", &["Merge 'side' into 'main'"]);
        app.sees("Merge over ignored files?");
        assert!(app.has(At::Middle, "local.env"));
        app.click("Cancel");
        assert_eq!((repo.read("local.env"), repo.log("main").len()), ("mine\n".into(), 2));
    }
    app.menu(At::Sidebar, "side", &["Merge 'side' into 'main'"]);
    app.click("Merge anyway");
    app.done("Merge side done");
    assert_eq!(repo.read("local.env"), "theirs\n");

    // Agreed to in the preview: no second question.
    app.undo();
    repo.write("local.env", "mine\n");
    app.menu(At::Sidebar, "side", &["Preview merge into 'main'…"]);
    app.wait("the result", |a| a.mentions("The merge writes over these ignored files"));
    app.click_at(At::Middle, "Merge");
    app.done("Merge side done");
}

/// `topic`, checked out, with `Shared` and `Mine`; a colleague rebased `Shared` onto something newer and force pushed.
fn rewritten_by_a_colleague(name: &str) -> Repo {
    let repo = Repo::new(name).with_origin();
    repo.git(&["switch", "-qc", "topic"]);
    repo.commit("shared.txt", "shared\n", "Shared");
    repo.git(&["push", "-q", "-u", "origin", "topic"]);
    let colleague = repo.colleague();
    colleague.git(&["switch", "-q", "topic"]);
    colleague.git(&["reset", "-q", "--hard", "main"]);
    colleague.commit("theirs.txt", "theirs\n", "Theirs");
    colleague.commit("shared.txt", "shared\n", "Shared");
    colleague.git(&["push", "-qf"]);
    repo.commit("a.txt", "mine\n", "Mine");
    repo.git(&["fetch", "-q"]);
    repo
}

const RESET_TOPIC: &str = "Reset 'topic' to 'origin/topic'…";

#[test]
fn a_branch_goes_back_to_the_remote_version() {
    let home = Home::new();
    let repo = rewritten_by_a_colleague("reset-upstream");
    let (mine, theirs) = (repo.sha("topic"), repo.sha("origin/topic"));
    repo.write("new.txt", "not committed\n");
    let mut app = home.open(&[&repo]);
    app.menu_first(At::Sidebar, "topic", &[RESET_TOPIC]);
    app.wait("the dialog", |a| a.mentions("Commits that leave the branch: 2"));
    // `Shared` is there in a rebased version.
    app.sees("on no other branch or tag: 1. Undo brings them back.");
    app.sees("Your uncommitted changes are kept.");
    app.key(Modifiers::NONE, Key::Enter);
    app.sees("Commits that leave the branch");
    app.click("Cancel");
    app.sees_not("Commits that leave the branch");
    assert_eq!(repo.sha("topic"), mine);

    app.menu_first(At::Sidebar, "topic", &[RESET_TOPIC]);
    app.click("Reset branch");
    app.done("Reset topic to origin/topic done");
    assert_eq!((repo.sha("topic"), repo.head(), repo.status()), (theirs.clone(), "topic".into(), "?? new.txt".into()));
    app.undo();
    assert_eq!(repo.sha("topic"), mine);
    app.redo();
    assert_eq!(repo.sha("topic"), theirs);
}

#[test]
fn a_branch_that_is_not_checked_out_goes_back_to_the_remote_version() {
    let home = Home::new();
    let repo = rewritten_by_a_colleague("reset-upstream-other");
    repo.git(&["reset", "-q", "--hard", "HEAD~1"]);
    repo.git(&["switch", "-q", "main"]);
    let mut app = home.open(&[&repo]);
    app.menu_first(At::Sidebar, "topic", &[RESET_TOPIC]);
    app.wait("the dialog", |a| a.mentions("Nothing is lost"));
    app.click("Reset branch");
    assert_eq!((repo.sha("topic"), repo.head()), (repo.sha("origin/topic"), "main".into()));
    // Nothing to reset any more, and a branch that follows another name is never offered it.
    repo.git(&["switch", "-qc", "fresh", "--track", "origin/main"]);
    repo.commit("b.txt", "b\n", "Fresh work");
    app.refresh();
    for branch in ["topic", "fresh"] {
        app.menu_first(At::Sidebar, branch, &[]);
        app.sees("Rename…");
        app.sees_not("Reset '");
        app.key(Modifiers::NONE, Key::Escape);
    }
}

#[test]
fn a_reset_to_the_remote_version_is_refused_when_something_is_in_the_way() {
    let home = Home::new();
    let repo = rewritten_by_a_colleague("reset-upstream-refused");
    let mine = repo.sha("topic");
    repo.write("a.txt", "not committed\n");
    let mut app = home.open(&[&repo]);
    app.menu_first(At::Sidebar, "topic", &[RESET_TOPIC]);
    app.click("Reset branch");
    app.failed("your uncommitted changes in these files are in the way");
    assert_eq!((repo.sha("topic"), repo.read("a.txt")), (mine, "not committed\n".into()));

    // A commit made while the dialog is open.
    app.menu_first(At::Sidebar, "topic", &[RESET_TOPIC]);
    app.wait("the dialog", |a| a.mentions("Commits that leave the branch: 2"));
    repo.git(&["commit", "-qam", "Late"]);
    app.click("Reset branch");
    app.failed("The branch changed in the meantime");
    assert_eq!(repo.log("topic")[0], "Late");

    // Not during a merge.
    repo.try_git(&["merge", "-q", "--no-commit", "origin/topic"]).unwrap();
    app.refresh();
    app.menu_first(At::Sidebar, "topic", &[]);
    assert!(!app.item(At::Any, RESET_TOPIC).enabled);
}

#[test]
fn the_list_of_leaving_commits_scrolls_evenly() {
    let home = Home::new();
    let repo = rewritten_by_a_colleague("reset-upstream-long");
    for n in 1..=20 {
        repo.commit("mine.txt", &format!("{n}\n"), &format!("Step {n}"));
    }
    let fourth = format!("{}  Step 17", &repo.sha("topic~3")[..7]);
    let mut app = home.open(&[&repo]);
    app.menu_first(At::Sidebar, "topic", &[RESET_TOPIC]);
    let before = app.item(At::Middle, &fourth).rect;
    app.scroll(before.center(), 50.0);
    let moved = before.top() - app.item(At::Middle, &fourth).rect.top();
    assert!((moved - 50.0).abs() < 1.0, "moved by {moved}");
}

#[cfg(unix)]
#[test]
fn a_reset_can_be_undone_even_if_a_hook_failed_after_it() {
    use std::os::unix::fs::PermissionsExt;
    let home = Home::new();
    let repo = rewritten_by_a_colleague("reset-upstream-hook");
    let mine = repo.sha("topic");
    let hook = repo.dir.join(".git/hooks/post-checkout");
    repo.write(".git/hooks/post-checkout", "#!/bin/sh\nexit 1\n");
    std::fs::set_permissions(&hook, std::fs::Permissions::from_mode(0o755)).unwrap();
    let mut app = home.open(&[&repo]);
    app.menu_first(At::Sidebar, "topic", &[RESET_TOPIC]);
    app.click("Reset branch");
    app.failed("The branch was reset, but the post-checkout hook failed afterwards.");
    assert_eq!(repo.sha("topic"), repo.sha("origin/topic"));
    std::fs::remove_file(hook).unwrap();
    app.undo();
    assert_eq!(repo.sha("topic"), mine);
}
