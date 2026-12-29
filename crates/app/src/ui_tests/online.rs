//! Remotes, and GitHub and Bitbucket Cloud against the stand-in server: no account or network needed.

use eframe::egui::{Key, Modifiers};

use super::server::{Server, BITBUCKET_TOKEN, GITHUB_TOKEN, OAUTH_TOKENS};
use super::support::{At, App, Home, Repo};
use crate::system;

fn opened() -> Option<String> {
    system::state().opened.last().cloned()
}

fn saved(key: &str) -> Option<String> {
    system::state().keychain.get(key).cloned()
}

/// `main` pushed to `url`, and `feature/x` checked out with a commit that isn't.
fn hosted(name: &str, url: &str) -> Repo {
    let repo = Repo::new(name).hosted_at(url);
    repo.git(&["switch", "-qc", "feature/x"]);
    repo.commit("x.txt", "x\n", "Add x");
    repo
}

fn integrations(app: &mut App) {
    app.click_at(At::Toolbar, "Settings");
    app.click("Integrations");
}

#[test]
fn push_pull_and_force_push() {
    let home = Home::new();
    let repo = Repo::new("sync").with_origin();
    let colleague = repo.colleague();
    repo.commit("b.txt", "b\n", "Mine");
    let mut app = home.open(&[&repo]);
    app.click_at(At::Toolbar, "Push");
    app.done("Push done");
    colleague.git(&["pull", "-q"]);
    colleague.commit("c.txt", "c\n", "Theirs");
    colleague.git(&["push", "-q"]);
    app.click_at(At::Toolbar, "Pull");
    assert_eq!(repo.log("main"), ["Theirs", "Mine", "First"]);

    // Both sides moved: the push is refused and the app offers a way out.
    colleague.commit("d.txt", "d\n", "Theirs again");
    colleague.git(&["push", "-q"]);
    repo.commit("e.txt", "e\n", "Mine again");
    app.refresh();
    app.click_at(At::Toolbar, "Push");
    app.sees("Push rejected");
    app.click("Pull (rebase) first");
    assert_eq!(repo.log("main")[..2], ["Mine again", "Theirs again"]);
    app.click_at(At::Toolbar, "Push");
    assert_eq!(repo.sha("main"), repo.sha("origin/main"));

    // A rewritten commit needs a force push.
    repo.git(&["commit", "-q", "--amend", "-m", "Mine, reworded"]);
    app.refresh();
    app.click_at(At::Toolbar, "Push");
    app.click("Force push");
    assert_eq!(repo.git(&["ls-remote", "origin", "main"])[..40], repo.sha("main"));
}

#[test]
fn update_and_push_a_branch_without_checking_it_out() {
    let home = Home::new();
    let repo = Repo::new("other").with_origin();
    let colleague = repo.colleague();
    repo.git(&["switch", "-qc", "topic"]);
    repo.commit("t.txt", "t\n", "Topic");
    repo.git(&["branch", "second"]);
    colleague.commit("c.txt", "c\n", "Theirs");
    colleague.git(&["push", "-q"]);
    let mut app = home.open(&[&repo]);
    app.menu_first(At::Sidebar, "main", &["Pull 'main' (fast-forward)"]);
    assert_eq!(repo.log("main"), ["Theirs", "First"]);
    app.menu(At::Sidebar, "second", &["Push 'second'"]);
    assert_eq!(repo.sha("origin/second"), repo.sha("second"));
    assert_eq!(repo.head(), "topic");
}

#[test]
fn update_all_other_branches() {
    let home = Home::new();
    let repo = Repo::new("all").with_origin();
    for name in ["dev", "release", "mine"] {
        repo.git(&["branch", name]);
        repo.git(&["push", "-q", "-u", "origin", name]);
    }
    let colleague = repo.colleague();
    let theirs = |name: &str| {
        colleague.git(&["switch", "-q", name]);
        colleague.commit(&format!("{name}.txt"), &colleague.sha("HEAD"), &format!("Theirs on {name}"));
        colleague.git(&["push", "-q"]);
    };
    theirs("dev");
    theirs("release");
    repo.write("a.txt", "changed\n");
    let before = repo.sha("dev");
    let mut app = home.open(&[&repo]);

    // Closing the menu without choosing changes nothing.
    app.menu(At::Sidebar, "LOCAL", &[]);
    app.sees("Update all other branches");
    app.key(Modifiers::NONE, Key::Escape);
    app.sees_not("Update all other branches");
    assert_eq!(repo.sha("dev"), before);

    app.menu(At::Sidebar, "LOCAL", &["Update all other branches"]);
    app.done("Branches updated: dev, release");
    assert_eq!(repo.log("dev"), ["Theirs on dev", "First"]);
    assert_eq!(repo.log("release"), ["Theirs on release", "First"]);
    assert_eq!((repo.head().as_str(), repo.read("a.txt").as_str()), ("main", "changed\n"));
    app.undo();
    assert_eq!((repo.sha("dev"), repo.sha("release")), (before.clone(), before.clone()));
    app.redo();
    assert_ne!(repo.sha("dev"), before);
    app.menu(At::Sidebar, "LOCAL", &["Update all other branches"]);
    app.done("There was nothing to update");

    // What it leaves alone is named: a branch with commits on both sides, and the one in use.
    repo.git(&["stash", "-q"]);
    repo.git(&["switch", "-q", "mine"]);
    repo.commit("m.txt", "m\n", "Mine");
    repo.git(&["switch", "-q", "main"]);
    let mine = repo.sha("mine");
    for name in ["main", "mine"] {
        theirs(name);
    }
    app.refresh();
    app.wait_out_notification();
    app.menu(At::Sidebar, "LOCAL", &["Update all other branches"]);
    app.sees("No branch was updated");
    app.sees("Behind but checked out, use Pull there: main");
    app.sees("Diverged from their upstream, check them out to merge or rebase: mine");
    assert_eq!((repo.sha("mine"), repo.log("main")), (mine, vec!["First".to_owned()]));

    // A remote that is down is reported, and the branches of the others still move.
    theirs("dev");
    repo.git(&["remote", "add", "broken", repo.dir.with_extension("nowhere").to_str().unwrap()]);
    app.refresh();
    app.menu(At::Sidebar, "LOCAL", &["Update all other branches"]);
    app.failed("Branches updated: dev");
    app.sees("Some remotes couldn't be fetched");
    assert_eq!(repo.sha("dev"), repo.sha("origin/dev"));
}

#[test]
fn updating_all_branches_is_only_offered_where_it_works() {
    let home = Home::new();
    let repo = Repo::new("offer").with_origin();
    repo.git(&["branch", "local-only"]);
    let mut app = home.open(&[&repo]);
    app.menu(At::Sidebar, "LOCAL", &[]);
    app.sees("Clean up branches…");
    app.sees_not("Update all other branches");
    app.key(Modifiers::NONE, Key::Escape);

    // During a merge it is shown but can't be used.
    repo.git(&["switch", "-qc", "topic"]);
    repo.commit("a.txt", "topic\n", "Topic");
    repo.git(&["switch", "-qc", "clash", "main"]);
    repo.commit("a.txt", "clash\n", "Clash");
    assert!(repo.try_git(&["merge", "topic"]).is_err());
    app.refresh();
    app.menu(At::Sidebar, "LOCAL", &[]);
    assert!(!app.item(At::Any, "Update all other branches").enabled);
}

#[test]
fn choose_and_remove_an_upstream() {
    let home = Home::new();
    let repo = Repo::new("upstream").with_origin();
    repo.git(&["push", "-q", "origin", "main:dev", "main:topic"]);
    repo.git(&["switch", "-q", "--no-track", "-c", "topic", "origin/main"]);
    let upstream = |b: &str| repo.try_git(&["rev-parse", "--abbrev-ref", &format!("{b}@{{upstream}}")]).unwrap_or_default();
    let mut app = home.open(&[&repo]);
    app.menu_first(At::Sidebar, "topic", &["Set upstream…"]);
    app.sees("It has no upstream now.");
    assert!(!app.mentions("It will track"), "nothing else is chosen yet");
    assert!(app.items().iter().any(|i| i.text == "Set upstream" && !i.enabled));
    app.click_at(At::Middle, "origin/topic");
    app.sees("It will track origin/topic.");
    app.type_text("dev");
    app.steps(2);
    app.sees("This remote branch has another name");
    app.click_nth(At::Middle, "Set upstream", 1);
    assert_eq!(upstream("topic"), "origin/dev");

    app.menu_first(At::Sidebar, "topic", &["Set upstream…"]);
    app.click_at(At::Middle, "No upstream");
    app.click("Stop tracking");
    assert_eq!(upstream("topic"), "");

    // Undoing a rename must not bring back an upstream that was replaced since.
    repo.git(&["branch", "--set-upstream-to=origin/topic", "topic"]);
    app.refresh();
    app.menu_first(At::Sidebar, "topic", &["Rename…"]);
    app.fill(At::Middle, 0, "renamed");
    app.click("Rename");
    assert_eq!(upstream("renamed"), "");
    app.menu_first(At::Sidebar, "renamed", &["Set upstream…"]);
    app.type_text("dev");
    app.steps(2);
    app.click_nth(At::Middle, "Set upstream", 1);
    app.undo();
    assert_eq!(upstream("topic"), "origin/dev");
}

#[test]
fn manage_remotes() {
    let home = Home::new();
    let repo = Repo::new("remotes").with_origin();
    let colleague = repo.colleague();
    let mut app = home.open(&[&repo]);
    app.click_at(At::Sidebar, "Add remote…");
    app.fill(At::Middle, 0, "Origin");
    app.fill(At::Middle, 1, colleague.dir.to_str().unwrap());
    app.sees("A remote with this name already exists.");
    app.fill(At::Middle, 0, "fork");
    app.click("Add");
    assert_eq!(repo.sha("fork/main"), repo.sha("main"), "added and fetched");
    app.menu(At::Sidebar, "fork", &["Edit…"]);
    app.fill(At::Middle, 0, "colleague");
    app.click("Save");
    assert_eq!(repo.git(&["remote"]), "colleague\norigin");
    app.menu(At::Sidebar, "colleague", &["Remove…"]);
    app.click("Remove");
    assert_eq!(repo.git(&["remote"]), "origin");
}

#[test]
fn a_remote_that_cannot_be_fetched_says_why() {
    let home = Home::new();
    let repo = Repo::new("unreachable").with_origin();
    let bare = repo.bare();
    let away = bare.with_extension("away");
    std::fs::rename(&bare, &away).unwrap();
    // The background fetch fails: no error window, only a note at the remote.
    let mut app = home.open_with(&[&repo], "auto_fetch_minutes = 60");
    app.wait("the note", |a| a.mentions("There is no repository at this address, or your account has no access to it."));
    app.sees("Its branches may be out of date.");
    assert!(app.state().status().is_none());
    app.click_at(At::Sidebar, "Copy error");
    assert!(app.copied().contains("does not appear to be a git repository"));

    // Closed, the remote still shows it; a fetch that works takes it away.
    app.click_at(At::Sidebar, "origin");
    app.sees_not("Its branches may be out of date.");
    app.click_at(At::Sidebar, "origin");
    std::fs::rename(&away, &bare).unwrap();
    app.click_at(At::Sidebar, "Fetch again");
    app.done("Fetch origin done");
    app.sees_not("Its branches may be out of date.");
}

#[test]
fn check_out_and_delete_a_remote_branch() {
    let home = Home::new();
    let repo = Repo::new("remote-branch").with_origin();
    let colleague = repo.colleague();
    colleague.git(&["switch", "-qc", "theirs"]);
    colleague.commit("t.txt", "t\n", "Their work");
    colleague.git(&["push", "-q", "-u", "origin", "theirs"]);
    let mut app = home.open(&[&repo]);
    app.menu(At::Sidebar, "origin", &["Fetch origin"]);
    app.double_click(At::Sidebar, "theirs");
    assert_eq!(repo.git(&["rev-parse", "--abbrev-ref", "theirs@{upstream}"]), "origin/theirs");
    app.click_at(At::Sidebar, "LOCAL");
    app.menu(At::Sidebar, "theirs", &["Delete from 'origin'…"]);
    app.sees("Local branches are kept: theirs");
    app.click("Delete");
    assert!(!repo.git(&["ls-remote", "origin"]).contains("theirs"));
}

#[test]
fn a_commit_on_the_web() {
    let home = Home::new();
    let repo = hosted("web", "git@github.com:acme/web.git");
    let mut app = home.open(&[&repo]);
    app.menu(At::Middle, "First", &["Open commit on GitHub"]);
    assert_eq!(opened(), Some(format!("https://github.com/acme/web/commit/{}", repo.sha("main"))));
    app.menu(At::Middle, "First", &["Copy link to commit"]);
    assert_eq!(app.copied(), format!("https://github.com/acme/web/commit/{}", repo.sha("main")));
}

#[test]
fn github_with_a_token() {
    let home = Home::new();
    let server = Server::start();
    server.add_pr(3, "Speed things up", "main", "release");
    let repo = hosted("github", "https://github.com/acme/web.git");
    let mut app = home.open(&[&repo]);
    app.sees("Couldn't load pull requests: Can't access the repository; check the GitHub token in the profile settings");

    integrations(&mut app);
    app.click("Use a GitHub personal access token");
    app.fill(At::Any, 0, "wrong");
    app.click("Connect to GitHub");
    app.failed("The token is invalid or has expired");
    assert_eq!(saved("github:work"), None);
    app.fill(At::Any, 0, GITHUB_TOKEN);
    app.click("Connect to GitHub");
    app.done("GitHub connected: @octo → Work");
    app.sees("Octo Cat");
    app.sees("This email is not on the connected GitHub account (@octo)");
    assert_eq!(saved("github:work").as_deref(), Some(GITHUB_TOKEN));
    app.click("Exit settings");
    app.wait("the list", |a| a.has(At::Sidebar, "#3 Speed things up"));
    app.menu(At::Sidebar, "#3 Speed things up", &["Open in browser"]);
    assert_eq!(opened().as_deref(), Some("https://github.com/acme/web/pull/3"));

    // Push the branch, then open a pull request for it.
    app.click_at(At::Toolbar, "Push");
    app.menu_first(At::Sidebar, "x", &["Create pull request…"]);
    app.fill(At::Middle, 0, "Add the x file");
    app.fill(At::Middle, 1, "It was missing.");
    app.click("Create PR");
    app.done("Pull request opened: https://github.com/acme/web/pull/7");
    assert_eq!(server.online().created, [serde_json::json!({"title": "Add the x file", "body": "It was missing.", "head": "feature/x", "base": "main"})]);
    app.wait("the new one in the list", |a| a.has(At::Sidebar, "#7 Add the x file"));

    // The server's reason reaches the user and what was typed stays.
    app.menu_first(At::Sidebar, "x", &["Create pull request…"]);
    app.click("Create PR");
    app.failed("A pull request already exists for acme:feature/x.");
    app.sees("Create pull request");
    app.click("Cancel");

    integrations(&mut app);
    app.click("Disconnect");
    assert_eq!(saved("github:work"), None);
}

/// A repository that isn't public: the way in is the profile's own account, not a window of git's.
#[test]
fn a_clone_that_needs_an_account_leads_to_integrations_and_back() {
    const URL: &str = "https://github.com/acme/private.git";
    let home = Home::new();
    let _server = Server::start();
    let folder = home.path().to_str().unwrap().to_owned();
    let mut app = home.open(&[]);
    let refused = |app: &mut App| {
        app.state_mut().refuse_clone();
        app.wait("the settings", |a| a.mentions("To clone this repo, connect your GitHub account first."));
    };
    app.click("Clone");
    app.fill(At::Any, 1, URL);
    app.fill(At::Any, 2, &folder);
    refused(&mut app);
    app.sees_not("Clone repo");

    // Thought better of it: the clone window is back as it was.
    app.click("Exit settings");
    app.sees("Clone repo");
    assert!(app.has(At::Any, URL) && app.has(At::Any, &folder));

    // Connected: back without another click.
    refused(&mut app);
    app.click("Use a GitHub personal access token");
    app.fill(At::Any, 0, GITHUB_TOKEN);
    app.click("Connect to GitHub");
    app.done("GitHub connected: @octo → Work");
    app.sees("Clone repo");
    assert!(app.has(At::Any, URL) && app.items().iter().any(|i| i.text == "Clone" && i.enabled));

    // Going elsewhere from the settings drops it.
    refused(&mut app);
    app.click_at(At::Toolbar, "New tab");
    app.sees_not("Clone repo");
}

/// The start page's search is the first text box, the address the second.
const ADDRESS: usize = 1;

fn connect_github(app: &mut App) {
    app.click("Use a GitHub personal access token");
    app.fill(At::Any, 0, GITHUB_TOKEN);
    app.click("Connect to GitHub");
}

fn connect_bitbucket(app: &mut App) {
    app.click("Use a Bitbucket API token");
    app.fill(At::Any, 0, "me@example.com");
    app.fill(At::Any, 1, BITBUCKET_TOKEN);
    app.click("Connect to Bitbucket");
}

#[test]
fn choose_the_repo_to_clone_from_github() {
    let home = Home::new();
    let server = Server::start();
    server.online().repos = ["acme/api", "acme/web", "octo/dotfiles", "acme/website", "zeta/x"].map(str::to_owned).to_vec();
    let mut app = home.open(&[]);
    app.click("Clone");
    app.sees("No GitHub or Bitbucket account");
    app.fill(At::Any, ADDRESS, "git@example.com:mine/typed.git");

    // Not connected: to Integrations, and back with what was typed.
    app.click("Connect an account…");
    app.sees("To choose a repo from a list, connect a GitHub or Bitbucket account.");
    app.click("Exit settings");
    assert!(app.has(At::Any, "git@example.com:mine/typed.git"));
    app.click("Connect an account…");
    connect_github(&mut app);
    app.done("GitHub connected: @octo → Work");
    app.sees("Clone repo");
    assert!(app.has(At::Any, "GitHub") && !app.has(At::Any, "Bitbucket"), "only what is connected");
    assert!(app.has(At::Any, "git@example.com:mine/typed.git"));
    assert!(!app.item(At::Any, "Repo: Choose a repo").enabled, "first the workspace");

    // The own account is first; the search finds an organization, and Enter takes it without starting the clone.
    app.click("Workspace: Choose a workspace");
    app.sees("It may have to approve GitCachalot first.");
    let top = |app: &mut App, text: &str| app.item(At::Any, text).rect.top();
    assert!(top(&mut app, "octo") < top(&mut app, "acme"));
    app.key(Modifiers::NONE, Key::Enter);
    assert!(app.has(At::Any, "zeta"), "nothing was typed, so nothing is chosen");
    app.type_text("ACM");
    app.steps(2);
    assert!(!app.has(At::Any, "zeta"));
    app.key(Modifiers::NONE, Key::Enter);
    app.sees("Workspace: acme");
    app.click("Repo: Choose a repo");
    assert!(app.has(At::Any, "api") && !app.has(At::Any, "dotfiles"));
    app.type_text("nothing like it");
    app.steps(2);
    app.sees("No matches");

    // Esc and a click outside close the list, not the window.
    app.key(Modifiers::NONE, Key::Escape);
    app.sees_not("No matches");
    app.click("Repo: Choose a repo");
    app.click_pos(eframe::egui::pos2(30.0, 900.0));
    assert!(!app.has(At::Any, "api"));
    app.sees("Clone repo");

    app.click("Repo: Choose a repo");
    app.click("website");
    app.sees("Repo: website");
    assert!(app.has(At::Any, "https://github.com/acme/website.git"));
    app.sees("Target: ");
    assert!(app.items().iter().any(|i| i.text == "Clone" && i.enabled));

    // Another workspace: the address chosen before doesn't stay behind.
    app.click("Workspace: acme");
    app.click("octo");
    app.sees_not("acme/website.git");
    app.click("Repo: Choose a repo");
    app.type_text("dot");
    app.steps(2);
    app.key(Modifiers::NONE, Key::Enter);
    assert!(app.has(At::Any, "https://github.com/octo/dotfiles.git"));
    // A changed address is no longer that repository.
    app.fill(At::Any, ADDRESS, "https://github.com/octo/other.git");
    app.sees("Repo: Choose a repo");
    app.click("Cancel");
    app.sees_not("Clone repo");
    assert!(server.online().requests.contains(&"GET /github/user/repos?per_page=100&page=3".into()));
}

#[test]
fn choose_the_repo_to_clone_from_bitbucket() {
    let home = Home::new();
    let server = Server::start();
    server.online().repos = ["acme/web-app", "acme/api", "acme/last-one"].map(str::to_owned).to_vec();
    let mut app = home.open(&[]);
    app.click("Clone");
    app.click("Connect an account…");
    connect_bitbucket(&mut app);
    app.sees("Clone repo");
    // The only workspace is chosen by itself.
    app.sees("Workspace: acme");
    app.click("Repo: Choose a repo");
    app.type_text("web-a");
    app.steps(2);
    app.click("web app");
    app.sees("Repo: web app");
    assert!(app.has(At::Any, "https://bitbucket.org/acme/web-app.git"));
    app.click("Repo: web app");
    app.click("last one");
    assert!(app.has(At::Any, "https://bitbucket.org/acme/last-one.git"));
    app.click("Cancel");

    // With both connected nothing is chosen in advance.
    integrations(&mut app);
    connect_github(&mut app);
    app.click("Exit settings");
    app.click("Clone");
    app.sees("Workspace: Choose a workspace");
    app.click("GitHub");
    app.click("Workspace: Choose a workspace");
    app.click("acme");
    app.click("Bitbucket");
    app.sees("Workspace: acme");
    assert!(app.item(At::Any, "Repo: Choose a repo").enabled);
}

#[test]
fn a_repo_list_that_cannot_be_loaded_says_why() {
    let home = Home::new();
    let server = Server::start();
    system::state().keychain.insert("github:work".into(), GITHUB_TOKEN.into());
    server.online().repos = vec!["acme/web".into()];
    server.online().outage = Some(503);
    let mut app = home.open(&[]);
    app.click("Clone");
    app.sees("Couldn't load the list: GitHub 503: Down for maintenance");
    // An address typed by hand still works.
    app.fill(At::Any, ADDRESS, "https://github.com/acme/web.git");
    assert!(app.items().iter().any(|i| i.text == "Clone" && i.enabled));
    server.online().outage = None;
    app.click("Try again");
    app.sees_not("Couldn't load the list");
    app.sees("Workspace: acme");
    app.sees("Repo: web");
}

#[test]
fn github_in_the_browser() {
    let home = Home::new();
    let server = Server::start();
    let repo = hosted("github-oauth", "https://github.com/acme/web.git");
    let mut app = home.open(&[&repo]);
    integrations(&mut app);
    app.click_only("Sign in with GitHub");
    app.wait("the sign-in page", |_| opened().is_some());
    let page = std::thread::scope(|s| {
        let browser = s.spawn(|| server.approve_in_browser(false));
        app.settle();
        browser.join().unwrap()
    });
    assert!(page.contains("result denied"));
    app.sees("Sign-in cancelled.");
    assert_eq!(saved("github:work"), None);

    app.click_only("Sign in with GitHub");
    app.wait("the sign-in page", |_| opened().is_some());
    let page = std::thread::scope(|s| {
        let browser = s.spawn(|| server.approve_in_browser(true));
        app.settle();
        browser.join().unwrap()
    });
    assert!(page.contains("result ok"));
    app.done("GitHub connected: @octo → Work");
    app.sees("@octo · OAuth");
    let grant = saved("github:work").unwrap();
    assert!(grant.contains(OAUTH_TOKENS[0]));

    // An expired sign-in renews itself on the next request.
    let old = serde_json::json!({"access_token": "expired", "refresh_token": "refresh-1", "expires_at": 1});
    system::state().keychain.insert("github:work".into(), format!("{}{old}", crate::oauth::PREFIX));
    server.add_pr(4, "After the renewal", "main", "release");
    let mut app = app.restart();
    app.wait("the list", |a| a.has(At::Sidebar, "#4 After the renewal"));
    assert!(saved("github:work").unwrap().contains(OAUTH_TOKENS[1]));
}

#[test]
fn bitbucket() {
    let home = Home::new();
    let server = Server::start();
    server.add_pr(5, "Fix the pipeline", "main", "release");
    let repo = hosted("bitbucket", "https://bitbucket.org/acme/web.git");
    let mut app = home.open(&[&repo]);
    integrations(&mut app);
    app.click("Use a Bitbucket API token");
    app.fill(At::Any, 0, "me@example.com");
    app.fill(At::Any, 1, "wrong");
    app.click("Connect to Bitbucket");
    app.sees("Bitbucket 401");
    app.fill(At::Any, 1, BITBUCKET_TOKEN);
    app.click("Connect to Bitbucket");
    app.sees("Bucket Bob");
    app.click("Exit settings");
    app.wait("the list", |a| a.has(At::Sidebar, "#5 Fix the pipeline"));

    app.click_at(At::Toolbar, "Push");
    app.menu_first(At::Sidebar, "x", &["Create pull request…"]);
    app.click("Create PR");
    app.done("Pull request opened: https://bitbucket.org/acme/web/pull-requests/7");
    assert_eq!(server.online().created[0]["source"]["branch"]["name"], "feature/x");

    integrations(&mut app);
    app.click_only("Sign in with Bitbucket");
    app.wait("the sign-in page", |_| opened().is_some_and(|url| url.contains("/auth/bitbucket?")));
    std::thread::scope(|s| {
        let browser = s.spawn(|| server.approve_in_browser(true));
        app.settle();
        browser.join().unwrap()
    });
    app.sees("OAuth");
    assert!(saved("bitbucket:work").unwrap().contains(OAUTH_TOKENS[0]));
}

#[test]
fn a_service_that_is_down_is_reported() {
    let home = Home::new();
    let server = Server::start();
    server.online().outage = Some(503);
    let repo = hosted("outage", "https://github.com/acme/web.git");
    let mut app = home.open(&[&repo]);
    app.wait("the reason", |a| a.mentions("GitHub 503: Down for maintenance"));
    // The app works on without it.
    app.click_at(At::Toolbar, "Push");
    app.done("Push done");
}

#[test]
fn check_out_pull_requests() {
    let home = Home::new();
    let server = Server::start();
    let repo = Repo::new("pull-requests").hosted_at("git@github.com-work:acme/web.git");
    // Whatever git asks of this SSH alias is answered by the local repository.
    let bare = repo.bare().to_str().unwrap().replace('\\', "/");
    repo.git(&["config", "ssh.variant", "simple"]);
    repo.git(&["config", "core.sshCommand", &format!("sh -c 'git upload-pack \"{bare}\"' --")]);
    let colleague = repo.colleague();
    colleague.git(&["switch", "-qc", "speedup"]);
    colleague.commit("s.txt", "s\n", "Speed up");
    colleague.git(&["push", "-q", "origin", "speedup"]);
    colleague.git(&["switch", "-q", "main"]);
    let publish = || colleague.git(&["push", "-q", "-f", "origin", "HEAD:refs/pull/8/head"]);
    colleague.commit("f.txt", "f\n", "From a fork");
    publish();
    server.add_pr(3, "Speed things up", "speedup", "main");
    server.add_fork_pr(8, "Fix a typo", "octo/web", "main", "main");
    server.add_fork_pr(9, "Lost", "", "gone", "main");
    system::state().keychain.insert("github:work".into(), GITHUB_TOKEN.into());

    let mut app = home.open(&[&repo]);
    app.wait("the list", |a| a.has(At::Sidebar, "#8 Fix a typo"));
    // A branch of this repository that wasn't fetched yet keeps its name and is tracked.
    app.menu(At::Sidebar, "#3 Speed things up", &["Checkout speedup"]);
    app.done("Checkout speedup done");
    assert_eq!(repo.git(&["rev-parse", "--abbrev-ref", "speedup@{upstream}"]), "origin/speedup");
    app.undo();
    assert_eq!((repo.head(), repo.branches()), ("main".into(), vec!["main".into()]));

    app.menu(At::Sidebar, "#8 Fix a typo", &["Checkout pr/8"]);
    app.done("Checkout pr/8 done");
    assert_eq!((repo.head(), repo.log("HEAD")), ("pr/8".into(), vec!["From a fork".into(), "First".into()]));
    // On the branch there is nothing to check out any more; Pull brings what is new.
    app.menu(At::Sidebar, "#8 Fix a typo", &[]);
    assert!(!app.has(At::Any, "Checkout pr/8"));
    app.key(Modifiers::NONE, Key::Escape);
    colleague.commit("f.txt", "g\n", "Follow-up");
    publish();
    app.click_at(At::Toolbar, "Pull");
    app.done("Pull done");
    assert_eq!(repo.log("HEAD")[0], "Follow-up");
    app.click_at(At::Toolbar, "Push");
    app.failed("This branch follows a pull request from another repository");
    assert!(!repo.git(&["ls-remote", repo.bare().to_str().unwrap()]).contains("refs/heads/pr/8"));

    // Rewritten meanwhile: refused, and the branch stays.
    repo.git(&["switch", "-q", "main"]);
    app.refresh();
    let mine = repo.sha("pr/8");
    colleague.git(&["commit", "-q", "--amend", "-m", "Reworded"]);
    publish();
    app.menu(At::Sidebar, "#8 Fix a typo", &["Checkout pr/8"]);
    app.failed("Nothing was changed: your branch for this pull request has commits of its own");
    assert_eq!((repo.head(), repo.sha("pr/8")), ("main".into(), mine));

    // GitHub no longer has this one.
    app.menu(At::Sidebar, "#9 Lost", &["Checkout pr/9"]);
    app.failed("Checkout pr/9 failed");
    assert_eq!(repo.head(), "main");
}

#[test]
fn a_bitbucket_pull_request_from_a_deleted_fork() {
    let home = Home::new();
    let server = Server::start();
    server.add_fork_pr(4, "Lost", "", "fix", "main");
    let repo = Repo::new("deleted-fork").hosted_at("https://bitbucket.org/acme/web.git");
    let mut app = home.open(&[&repo]);
    integrations(&mut app);
    app.click("Use a Bitbucket API token");
    app.fill(At::Any, 0, "me@example.com");
    app.fill(At::Any, 1, BITBUCKET_TOKEN);
    app.click("Connect to Bitbucket");
    app.click("Exit settings");
    app.wait("the list", |a| a.has(At::Sidebar, "#4 Lost"));
    app.menu(At::Sidebar, "#4 Lost", &[]);
    assert!(!app.item(At::Any, "Checkout pr/4").enabled);
}

#[test]
fn push_a_branch_only_up_to_a_commit() {
    let home = Home::new();
    let repo = Repo::new("upto").with_origin();
    let colleague = repo.colleague();
    repo.commit("b.txt", "b\n", "Finished");
    repo.commit("c.txt", "c\n", "Half done");
    repo.commit("d.txt", "d\n", "Just started");
    let on_server = || repo.git(&["ls-remote", "origin", "main"])[..40].to_owned();
    let mut app = home.open(&[&repo]);

    // Already pushed, and the tip of the branch: nothing to offer.
    for commit in ["First", "Just started"] {
        app.menu(At::Middle, commit, &["More"]);
        app.sees("Which branches and tags have it?");
        app.sees_not("Push up to this commit");
        app.key(Modifiers::NONE, Key::Escape);
    }

    // Leaving the menu pushes nothing.
    app.menu(At::Middle, "Finished", &["More"]);
    app.hover(At::Any, "Push up to this commit");
    app.wait("the hint", |a| a.mentions("Commits that go to origin/main: 1."));
    app.key(Modifiers::NONE, Key::Escape);
    assert_eq!(on_server(), repo.sha("main~3"));

    app.menu(At::Middle, "Finished", &["More", "Push up to this commit"]);
    app.done("Push up to");
    assert_eq!(on_server(), repo.sha("main~2"));
    assert_eq!(repo.log("main"), ["Just started", "Half done", "Finished", "First"]);

    // Someone else pushed: refused, first by the server and after a fetch already in the menu.
    colleague.git(&["pull", "-q"]);
    colleague.commit("e.txt", "e\n", "Theirs");
    colleague.git(&["push", "-q"]);
    app.menu(At::Middle, "Half done", &["More", "Push up to this commit"]);
    app.failed("aren't in this commit's history");
    app.sees_not("Push rejected");
    repo.git(&["fetch", "-q"]);
    app.refresh();
    app.menu(At::Middle, "Half done", &["More"]);
    assert!(!app.item(At::Any, "Push up to this commit").enabled);
    app.hover(At::Any, "Push up to this commit");
    app.wait("the reason", |a| a.mentions("Pull first, or pick a later commit."));
    assert_eq!(on_server(), colleague.sha("main"));
}
