//! Start page, tabs, profiles, workspaces and settings.

use eframe::egui::{Key, Modifiers};

use super::support::{At, Home, Repo};
use crate::system;

#[test]
fn clone_from_the_start_page() {
    let home = Home::new();
    let origin = Repo::new("origin");
    let target = home.path().join("code");
    std::fs::create_dir_all(&target).unwrap();
    let mut app = home.open(&[]);
    app.sees("No repos opened yet.");
    app.click("Clone");
    app.fill(At::Any, 1, origin.dir.to_str().unwrap());
    app.fill(At::Any, 2, target.to_str().unwrap());
    app.click_nth(At::Any, "Clone", 1);
    assert!(target.join("origin/a.txt").exists());
    assert!(app.has(At::Toolbar, "origin") && app.has(At::Middle, "First"));
}

#[test]
fn create_and_open_repositories() {
    let home = Home::new();
    let (new, repo) = (home.path().join("brand-new"), Repo::new("existing"));
    std::fs::create_dir_all(&new).unwrap();
    system::state().picks.extend([new.clone(), repo.dir.clone()]);
    let mut app = home.open(&[]);
    app.click("Create");
    app.wait("the new repository", |a| a.has(At::Toolbar, "brand-new"));
    assert!(new.join(".git").exists());
    app.click_at(At::Toolbar, "New tab");
    app.click_nth(At::Any, "Open repo", 1);
    assert!(app.has(At::Toolbar, "existing"));

    // Tabs and the recent list survive a restart; a closed tab stays closed.
    app.click("Close: existing");
    let mut app = app.restart();
    assert!(app.has(At::Toolbar, "brand-new") && !app.has(At::Toolbar, "existing"));
    app.click_at(At::Toolbar, "New tab");
    app.fill(At::Any, 0, "exist");
    app.key(Modifiers::NONE, Key::Enter);
    assert!(app.has(At::Toolbar, "existing"));
}

#[test]
fn a_workspace_lists_the_repositories_in_its_folder() {
    let home = Home::new();
    let repo = Repo::new("web");
    let folder = repo.dir.parent().unwrap().to_owned();
    system::state().picks.push_back(folder);
    let mut app = home.open(&[]);
    app.click("New workspace");
    app.click_nth(At::Any, "Create", 1);
    app.click("web");
    assert!(app.has(At::Toolbar, "web") && app.has(At::Middle, "First"));
    app.click_at(At::Toolbar, "New tab");
    app.menu(At::Any, "repos", &["Remove workspace"]);
    app.done("Removed the 'repos' workspace");
    assert!(repo.dir.exists());
}

#[test]
fn profiles_keep_tabs_and_identities_apart() {
    let home = Home::new();
    let (work, private) = (Repo::new("work-repo"), Repo::new("private-repo"));
    let mut app = home.open(&[&work]);
    app.click_at(At::Toolbar, "Work");
    app.click("Manage profiles…");
    app.click_nth(At::Any, "Edit", 1);
    app.fill(At::Any, 1, "Night Owl");
    app.fill(At::Any, 2, "owl@example.com");
    app.sees("Commits in this profile are made as Night Owl <owl@example.com>.");
    app.click("Profiles");
    app.click("Make active");
    app.click("Exit settings");
    assert!(!app.has(At::Toolbar, "work-repo"));
    system::state().picks.push_back(private.dir.clone());
    app.click_at(At::Toolbar, "Open repo");
    private.write("a.txt", "mine\n");
    app.refresh();
    app.click_at(At::Middle, "// Changes");
    app.commit("At night", "Stage Changes to Commit");
    assert_eq!(private.git(&["log", "-1", "--format=%an <%ae>"]), "Night Owl <owl@example.com>");

    let mut app = app.restart();
    assert!(app.has(At::Toolbar, "private-repo"));
    app.click_at(At::Toolbar, "Personal");
    app.click("Work");
    assert!(app.has(At::Toolbar, "work-repo") && !app.has(At::Toolbar, "private-repo"));
}

#[test]
fn add_and_delete_a_profile() {
    let home = Home::new();
    let mut app = home.open(&[]);
    app.click_at(At::Toolbar, "Work");
    app.click("Manage profiles…");
    app.click("New profile");
    app.fill(At::Any, 0, "Client");
    app.click("Profiles");
    assert_eq!(app.state().config().profiles.len(), 3);
    app.click_nth(At::Any, "Delete profile", 1);
    app.click("Yes, delete");
    app.done("Deleted the 'Client' profile");
    assert_eq!(app.state().config().profiles.len(), 2);
}

#[test]
fn settings_apply_at_once_and_are_kept() {
    let home = Home::new();
    let repo = Repo::new("settings");
    let mut app = home.open(&[&repo]);
    app.click_at(At::Toolbar, "Settings");
    app.click("Classic");
    app.click("Night Sea");
    app.click("Off");
    app.click("Every 15 minutes");
    app.click("English");
    app.click("Türkçe");
    app.sees("Ayarlardan çık");
    let mut app = app.restart();
    let config = app.state().config();
    assert!(config.ui.classic_graph && config.auto_fetch_minutes == 15 && config.theme.as_deref() == Some("Night Sea"));
    app.click_at(At::Toolbar, "Ayarlar");
    app.click("Ayarlardan çık");
    assert!(app.has(At::Middle, "First"));
}

#[test]
fn collapsed_sections_are_remembered() {
    let home = Home::new();
    let repo = Repo::new("sections");
    let mut app = home.open(&[&repo]);
    assert!(app.has(At::Sidebar, "main"));
    app.click_at(At::Sidebar, "LOCAL");
    assert!(!app.has(At::Sidebar, "main"));
    let app = app.restart();
    assert!(!app.has(At::Sidebar, "main"));
}

#[test]
fn import_from_gitkraken() {
    let home = Home::new();
    let repo = Repo::new("imported");
    let dir = if cfg!(windows) { system::config_dir().unwrap() } else { home.path() }.join(".gitkraken/profiles/p1");
    std::fs::create_dir_all(&dir).unwrap();
    let path = repo.dir.to_str().unwrap();
    let profile = serde_json::json!({"profileName": "Work", "userName": "Old Name", "userEmail": "old@example.com",
        "tabInfo": {"selectedTabId": "t1", "permanentTabs": [], "tabs": [{"id": "t1", "type": "REPO", "repoPath": path}]}});
    std::fs::write(dir.join("profile"), profile.to_string()).unwrap();
    let mut app = home.open(&[]);
    app.click("Import from GitKraken");
    app.sees("→ Work");
    app.click("Import");
    app.done("Imported from GitKraken: Work");
    assert!(app.has(At::Toolbar, "imported"));
}
