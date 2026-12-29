//! Start page, tabs, profiles, workspaces and settings.

use eframe::egui::{pos2, CursorIcon, Key, Modifiers, Rect};

use super::support::{At, App, Home, Repo};
use crate::i18n::Lang;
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

/// Starts a clone from a server that takes the connection but never answers. Keep the server for as long as the
/// clone should hang.
fn hanging_clone(home: Home) -> (App, std::net::TcpListener, std::path::PathBuf) {
    let server = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
    let target = home.path().join("code");
    std::fs::create_dir_all(&target).unwrap();
    let mut app = home.open(&[]);
    app.click("Clone");
    app.fill(At::Any, 1, &format!("git://{}/web.git", server.local_addr().unwrap()));
    app.fill(At::Any, 2, target.to_str().unwrap());
    app.click_nth_only(At::Any, "Clone", 1);
    let dest = target.join("web");
    app.wait("the clone to start", |a| a.has(At::Any, "Cloning web") && dest.exists());
    (app, server, dest)
}

#[test]
fn canceling_a_clone_stops_it_and_leaves_nothing_behind() {
    let (mut app, _server, dest) = hanging_clone(Home::new());
    // Not by accident.
    app.press_only(Key::Escape);
    app.steps(5);
    assert!(app.has(At::Any, "Cloning web") && !app.state().idle() && dest.exists());
    app.click_only("Cancel");
    app.settle();
    app.done("Clone canceled");
    assert!(!dest.exists());
    assert!(!app.has(At::Any, "Cloning web") && !app.has(At::Toolbar, "web"));
    app.sees("No repos opened yet.");
}

#[test]
fn quitting_during_a_clone_ends_it() {
    let (app, _server, dest) = hanging_clone(Home::new());
    let _home = app.quit();
    assert!(!dest.exists());
}

#[test]
fn a_failed_clone_can_be_corrected() {
    let home = Home::new();
    let origin = Repo::new("origin");
    let target = home.path().join("code");
    std::fs::create_dir_all(target.join("taken")).unwrap();
    let mut app = home.open(&[]);
    app.click("Clone");
    app.fill(At::Any, 2, target.to_str().unwrap());
    app.fill(At::Any, 1, "https://example.com/acme/taken.git");
    app.sees("already exists");
    app.key(Modifiers::NONE, Key::Enter);
    app.sees("Clone repo");
    app.fill(At::Any, 1, origin.dir.with_file_name("nowhere").to_str().unwrap());
    app.click_nth(At::Any, "Clone", 1);
    app.failed("nowhere");
    assert!(!target.join("nowhere").exists());
    // The form is back with the folder filled in.
    app.fill(At::Any, 1, origin.dir.to_str().unwrap());
    app.click_nth(At::Any, "Clone", 1);
    assert!(target.join("origin/a.txt").exists() && app.has(At::Toolbar, "origin"));
}

#[test]
fn the_start_page_buttons_keep_their_place_under_the_pointer() {
    let mut app = Home::new().open(&[]);
    let before = start_buttons(&app);
    for (b, rect) in START_BUTTONS.iter().zip(before) {
        app.point_at(rect.center());
        assert_eq!(start_buttons(&app), before, "{b}");
    }
}

const START_BUTTONS: [&str; 3] = ["Create", "Clone", "Open repo"];

/// Where the buttons at the top of the start page are. The tab bar has an "Open repo" too.
fn start_buttons(app: &App) -> [Rect; 3] {
    START_BUTTONS.map(|b| app.items().iter().rfind(|i| i.text == b && i.rect.top() > 82.0).unwrap().rect)
}

#[test]
fn the_start_page_button_under_the_pointer_stands_out() {
    // One with white text on the accent color and one with dark text.
    for theme in ["Studio Light", "Studio Dark"] {
        let mut app = Home::new().open_with(&[], &format!("theme = {theme:?}\n"));
        let rects = start_buttons(&app);
        // Beside the text, which is drawn over the fill.
        let fills = |app: &App| rects.map(|r| app.fill_at(pos2(r.left() + 5.0, r.center().y)));
        let empty = pos2(rects[0].left() - 60.0, rects[0].center().y);
        app.point_at(empty);
        let rest = fills(&app);
        assert_eq!(app.cursor(), CursorIcon::Default);
        for (i, rect) in rects.iter().enumerate() {
            app.point_at(rect.center());
            let hovered = fills(&app);
            for (j, name) in START_BUTTONS.iter().enumerate() {
                assert_eq!(hovered[j] != rest[j], i == j, "{theme}: {name} with the pointer on {}", START_BUTTONS[i]);
            }
            assert_eq!(app.cursor(), CursorIcon::PointingHand);
            app.hold(rect.center());
            let pressed = fills(&app)[i];
            assert!(pressed != rest[i] && pressed != hovered[i], "{theme}: {} looks pressed", START_BUTTONS[i]);
            // Letting go elsewhere changes nothing.
            app.release(empty);
            assert_eq!(fills(&app), rest);
            app.sees("No repos opened yet.");
            app.sees_not("Clone repo");
        }
        // The keyboard shows where it is, too: one step back from the search box.
        let search = app.fields(At::Any)[0];
        app.click_pos(search.center());
        app.key(Modifiers::SHIFT, Key::Tab);
        let focused = fills(&app);
        assert_eq!([0, 1, 2].map(|i| focused[i] != rest[i]), [true, false, false], "{theme}");
        // Behind a window they can't be clicked, so they don't light up.
        app.click("Clone");
        app.sees("Clone repo");
        app.point_at(empty);
        let behind = fills(&app);
        for rect in rects {
            app.point_at(rect.center());
            assert_eq!(fills(&app), behind);
        }
    }
}

#[test]
fn the_first_start_asks_for_the_language_and_theme() {
    let mut app = Home::new().start();
    app.sees("Welcome to GitCachalot");
    let config = app.state().config();
    assert_eq!((config.language, config.theme.as_deref()), (Some(Lang::En), Some("Studio Dark")));
    assert!(crate::theme::c().dark);
    assert!(!app.has(At::Any, "Clone") && !app.has(At::Any, "Settings"), "nothing else yet");

    // Both apply at once.
    app.click("Türkçe");
    app.sees("GitCachalot'a hoş geldin");
    app.click("Gece Denizi");
    assert_eq!(*crate::theme::c(), crate::theme::NIGHT_SEA);
    app.click("Başla");
    assert!(app.has(At::Any, "Repo aç"));

    let app = app.restart();
    app.sees_not("GitCachalot'a hoş geldin");
    let config = app.state().config();
    assert_eq!((config.language, config.theme.as_deref()), (Some(Lang::Tr), Some("Night Sea")));
    assert_eq!(config.profiles.iter().map(|p| p.name.as_str()).collect::<Vec<_>>(), ["İş", "Kişisel"]);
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
fn the_middle_button_closes_a_repository_tab() {
    let home = Home::new();
    let (web, api, docs) = (Repo::new("web"), Repo::new("api"), Repo::new("docs"));
    api.commit("a.txt", "two\n", "Only in api");
    let mut app = home.open(&[&web, &api, &docs]);
    app.click_at(At::Toolbar, "api");
    // One behind the active tab: what is open stays open.
    app.middle_click(At::Toolbar, "web");
    assert!(!app.has(At::Toolbar, "web") && app.has(At::Toolbar, "docs"));
    assert!(app.has(At::Middle, "Only in api"));
    // The active one, on its ×.
    app.hover(At::Toolbar, "api");
    app.middle_click(At::Toolbar, "Close: api");
    assert!(!app.has(At::Toolbar, "api") && !app.has(At::Middle, "Only in api"));
    assert!(app.has(At::Toolbar, "docs") && app.has(At::Middle, "First"));

    let mut app = app.restart();
    assert!(app.has(At::Toolbar, "docs") && !app.has(At::Toolbar, "web") && !app.has(At::Toolbar, "api"));
    app.middle_click(At::Toolbar, "docs");
    assert!(!app.has(At::Toolbar, "docs") && app.has(At::Toolbar, "New Tab"));
    app.sees("Workspaces");
    assert!([&web, &api, &docs].iter().all(|r| r.dir.join("a.txt").exists()));
}

#[test]
fn the_middle_button_closes_the_new_tab() {
    let home = Home::new();
    let repo = Repo::new("web");
    let mut app = home.open(&[&repo]);
    app.click_at(At::Toolbar, "New tab");
    assert!(!app.has(At::Middle, "First"));
    app.middle_click(At::Toolbar, "New Tab");
    assert!(!app.has(At::Toolbar, "New Tab") && app.has(At::Toolbar, "web") && app.has(At::Middle, "First"));

    // From behind the repository, and on its ×.
    app.click_at(At::Toolbar, "New tab");
    app.click_at(At::Toolbar, "web");
    app.hover(At::Toolbar, "New Tab");
    app.middle_click(At::Toolbar, "Close: New Tab");
    assert!(!app.has(At::Toolbar, "New Tab") && app.has(At::Middle, "First"));
}

#[test]
fn the_middle_button_leaves_the_only_tab() {
    let mut app = Home::new().open(&[]);
    app.middle_click(At::Toolbar, "New Tab");
    assert!(app.has(At::Toolbar, "New Tab"));
    app.sees("No repos opened yet.");
}

#[test]
fn closing_a_tab_shows_what_changed_behind_it() {
    let home = Home::new();
    let (web, api) = (Repo::new("web"), Repo::new("api"));
    let mut app = home.open(&[&web, &api]);
    app.click_at(At::Toolbar, "New tab");
    web.commit("a.txt", "two\n", "Behind New Tab");
    app.wait("the change to be noticed", |a| a.state().changed_behind("web"));
    app.middle_click(At::Toolbar, "New Tab");
    app.wait("the refresh", |a| a.has(At::Middle, "Behind New Tab"));

    app.click_at(At::Toolbar, "api");
    web.commit("a.txt", "three\n", "Behind api");
    app.wait("the change to be noticed", |a| a.state().changed_behind("web"));
    app.middle_click(At::Toolbar, "api");
    app.wait("the refresh", |a| a.has(At::Middle, "Behind api"));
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

#[test]
fn reorder_the_sidebar_sections() {
    let home = Home::new();
    let repo = Repo::new("order");
    let mut app = home.open(&[&repo]);
    let order = |app: &super::support::App| {
        let mut titles: Vec<_> = app.items().into_iter().filter(|i| ["LOCAL", "REMOTE", "STASHES", "PULL REQUESTS", "TAGS"].contains(&i.text.as_str())).collect();
        titles.sort_by(|a, b| a.rect.top().total_cmp(&b.rect.top()));
        titles.into_iter().map(|i| i.text).collect::<Vec<_>>()
    };
    assert_eq!(order(&app), ["LOCAL", "REMOTE", "STASHES", "PULL REQUESTS", "TAGS"]);
    let (tags, prs) = (app.item(At::Sidebar, "TAGS").rect.center(), app.item(At::Sidebar, "PULL REQUESTS").rect);
    app.drag(tags, prs.center_top() + eframe::egui::vec2(0.0, 3.0));
    let moved = ["LOCAL", "REMOTE", "STASHES", "TAGS", "PULL REQUESTS"];
    assert_eq!(order(&app), moved);

    // A commit and a restart leave it as it is; a click still folds the section.
    repo.write("a.txt", "two\n");
    app.refresh();
    app.click_at(At::Middle, "// Changes");
    app.commit("Second", "Stage Changes to Commit");
    assert_eq!(order(&app), moved);
    let mut app = app.restart();
    assert_eq!(order(&app), moved);
    app.click_at(At::Sidebar, "LOCAL");
    assert!(!app.has(At::Sidebar, "main"));
}

#[test]
fn a_repository_that_cannot_be_opened() {
    let home = Home::new();
    let repo = Repo::new("gone");
    let away = repo.dir.with_extension("away");
    std::fs::rename(&repo.dir, &away).unwrap();
    let mut app = home.open(&[&repo]);
    app.sees("Couldn't open the repo");
    std::fs::rename(&away, &repo.dir).unwrap();
    app.click("Try again");
    assert!(app.has(At::Middle, "First"));

    // It disappears while it is open: the old state stays, with a warning. Windows doesn't let go of an open folder.
    if cfg!(windows) {
        return;
    }
    std::fs::rename(&repo.dir, &away).unwrap();
    app.refresh();
    app.failed("Couldn't refresh the repo; what you see may be out of date.");
    std::fs::rename(&away, &repo.dir).unwrap();
}

#[test]
fn the_filter_shortcut() {
    let home = Home::new();
    let repo = Repo::new("shortcut");
    repo.git(&["branch", "topic"]);
    let mut app = home.open(&[&repo]);
    app.key(Modifiers::COMMAND | Modifiers::ALT, Key::F);
    app.type_text("top");
    app.sees("Filtering 1/2");
    assert!(app.has(At::Sidebar, "topic") && !app.has(At::Sidebar, "main"));
}

#[test]
fn a_commit_message_is_kept_until_the_repository_opens_again() {
    let home = Home::new();
    let (repo, other) = (Repo::new("draft"), Repo::new("other"));
    for r in [&repo, &other] {
        r.write("a.txt", "two\n");
    }
    let mut app = home.open(&[&repo, &other]);
    app.fill(At::Panel, 0, "Half a thought");
    app.fill(At::Panel, 1, "because");

    app.click("Close: draft");
    app.done("Your commit message is kept");
    app.sees_not("Half a thought");
    system::state().picks.push_back(repo.dir.clone());
    app.click_at(At::Toolbar, "Open repo");
    assert!(app.has(At::Panel, "Half a thought") && app.has(At::Panel, "because"));

    // The profile that is already active leaves everything as it is.
    app.click_at(At::Toolbar, "Work");
    app.click_nth(At::Any, "Work", 1);
    assert!(app.has(At::Panel, "Half a thought"));
    app.click_at(At::Toolbar, "Work");
    app.click("Personal");
    app.sees_not("Half a thought");
    app.click_at(At::Toolbar, "Personal");
    app.click("Work");
    assert!(app.has(At::Panel, "Half a thought"));

    let mut app = app.restart();
    assert!(app.has(At::Panel, "Half a thought") && app.has(At::Panel, "because"));
    // The other tab was not even opened; a tab without a message says nothing.
    app.hover(At::Toolbar, "other");
    app.click("Close: other");
    app.sees_not("Your commit message is kept");

    app.click_at(At::Panel, "Stage Changes to Commit");
    assert_eq!(repo.git(&["log", "-1", "--format=%B"]), "Half a thought\n\nbecause");
    repo.write("a.txt", "three\n");
    let app = app.restart();
    assert!(app.has(At::Panel, "Stage Changes to Commit"));
    assert!(!app.has(At::Panel, "Half a thought"), "only the commit has it now");
}

/// A laptop with two cards, drawn by the processor or by what the settings say.
fn two_cards(choice: crate::graphics::Choice, fallback: Option<crate::graphics::Fallback>) -> crate::graphics::Running {
    use crate::graphics::{Card, Kind, Running};
    let card = |name: &str| Card { name: name.into(), ..Default::default() };
    Running { cards: vec![(card("NVIDIA RTX"), Kind::Dedicated), (card("Intel Iris"), Kind::Integrated)], software: true, choice, fallback }
}

#[test]
fn the_graphics_card_can_be_chosen_or_turned_off() {
    let home = Home::new();
    crate::graphics::set_running(Some(two_cards(Default::default(), None)));
    let mut app = home.open(&[]);
    app.click("Settings");
    let place = |app: &App| ["Hardware acceleration", "Hardware to use", "Restart", "Check for updates"].map(|t| app.items().into_iter().find(|i| i.text.starts_with(t)).unwrap().rect);
    let before = place(&app);
    // The built-in card draws until the user picks another; that isn't written down as a choice.
    assert!(app.item(At::Any, "Hardware to use: Intel Iris  ·  integrated").enabled);
    assert!(!app.item(At::Any, "Restart").enabled);
    assert_eq!(app.state().config().graphics, crate::graphics::Choice::default());

    app.click("Hardware to use: Intel Iris  ·  integrated");
    app.click("NVIDIA RTX  ·  dedicated");
    assert_eq!(app.state().config().graphics.card.as_ref().unwrap().name, "NVIDIA RTX");
    app.click("Restart");
    assert_eq!(system::state().restarts, 1);

    // Off: nothing is chosen and nothing can be.
    app.click("Hardware acceleration");
    assert!(!app.item(At::Any, "Hardware to use:").enabled && app.item(At::Any, "Restart").enabled);
    assert_eq!(place(&app), before, "nothing moves");
    // On again brings the card back; the one in use needs no restart.
    app.click("Hardware acceleration");
    app.click("Hardware to use: NVIDIA RTX  ·  dedicated");
    app.click("Intel Iris  ·  integrated");
    assert!(!app.item(At::Any, "Restart").enabled);
}

#[test]
fn without_a_graphics_card_the_setting_is_grayed_out() {
    let home = Home::new();
    let off = crate::graphics::Choice { hardware: false, card: None };
    crate::graphics::set_running(Some(crate::graphics::Running { cards: Vec::new(), ..two_cards(off, None) }));
    let mut app = home.open(&[]);
    app.sees_not("Hardware acceleration was turned off");
    app.click("Settings");
    app.sees("No graphics card was found.");
    for text in ["Hardware to use:", "Restart"] {
        assert!(!app.item(At::Any, text).enabled, "{text}");
    }
}

#[test]
fn a_missing_card_is_reported_and_forgotten() {
    use crate::graphics::Fallback;
    let home = Home::new();
    crate::graphics::set_running(Some(two_cards(Default::default(), Some(Fallback::Gone("Radeon".into())))));
    let mut app = home.open_with(&[], "[graphics]\nhardware = true\n");
    app.sees("Hardware acceleration was turned off");
    app.sees("Radeon was not found.");
    assert!(!app.state().config().graphics.hardware);
    // It goes away by itself.
    app.wait("the warning to close", |a| !a.mentions("Hardware acceleration was turned off"));
}

#[test]
fn the_settings_show_the_card_in_use() {
    use crate::graphics::{Card, Choice};
    let home = Home::new();
    let mut running = two_cards(Default::default(), None);
    // Found again in another slot than the one that was saved.
    running.cards[0].0.slot = "0000:09:00.0".into();
    running.choice = Choice { hardware: true, card: Some(running.cards[0].0.clone()) };
    crate::graphics::set_running(Some(running));
    let mut app = home.open_with(&[], "[graphics]\nhardware = true\ncard = { name = \"NVIDIA RTX\", slot = \"0000:01:00.0\" }\n");
    let card: &Card = app.state().config().graphics.card.as_ref().unwrap();
    assert_eq!(card.slot, "0000:09:00.0");
    app.sees_not("Hardware acceleration was turned off");
    app.click("Settings");
    app.item(At::Any, "Hardware to use: NVIDIA RTX  ·  dedicated");
    assert!(!app.item(At::Any, "Restart").enabled);
}

/// macOS, and Linux without a software driver.
#[test]
fn without_a_choice_there_is_no_setting() {
    let mut app = Home::new().open(&[]);
    app.click("Settings");
    app.sees("Auto fetch");
    app.sees_not("Hardware acceleration");
}
