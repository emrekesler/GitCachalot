//! Drives the whole app without a window: finds things on screen by their text, clicks and types like a
//! user, and checks the result in a real temporary repository.

use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{Mutex, MutexGuard};
use std::time::{Duration, Instant};

use eframe::App as _;
use eframe::egui::{self, accesskit::Role, pos2, vec2, Key, Modifiers, Pos2, Rect};
use egui_kittest::Harness;
use egui_kittest::kittest::{NodeT, Queryable};

use crate::app::GcApp;
use crate::system;

const SIZE: egui::Vec2 = vec2(1600.0, 950.0);
/// Time that passes with each frame. A double-click takes two; whatever follows a click is a new one.
const STEP: f32 = 0.1;
const TIMEOUT: Duration = Duration::from_secs(20);

/// The stand-ins for the system and the active theme are shared, so UI tests run one at a time.
static TURN: Mutex<()> = Mutex::new(());

/// Where on screen to look; the same text is often in several places (a branch is in the sidebar and the graph).
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum At {
    Any,
    Sidebar,
    /// Graph, diff or dialog.
    Middle,
    Panel,
    Toolbar,
}

impl At {
    fn contains(self, p: Pos2) -> bool {
        let below_toolbar = p.y > 82.0;
        match self {
            At::Any => true,
            At::Sidebar => p.x < 242.0 && below_toolbar,
            At::Middle => (242.0..1238.0).contains(&p.x) && below_toolbar,
            At::Panel => p.x > 1238.0 && below_toolbar,
            At::Toolbar => !below_toolbar,
        }
    }
}

/// A temporary repository; gone with the test.
pub struct Repo {
    pub dir: PathBuf,
}

impl Repo {
    /// A repository with one commit, `First`, of `a.txt`, on `main`.
    pub fn new(name: &str) -> Self {
        let repo = Self::empty(name);
        repo.commit("a.txt", "one\n", "First");
        repo
    }

    pub fn empty(name: &str) -> Self {
        let dir = system::state().home.join("repos").join(name);
        std::fs::create_dir_all(&dir).unwrap();
        let repo = Self { dir };
        repo.git(&["init", "-q", "-b", "main"]);
        repo.configure();
        repo
    }

    fn configure(&self) {
        for (key, value) in [("user.name", "Tester"), ("user.email", "tester@example.com"), ("core.autocrlf", "false"), ("commit.gpgsign", "false")] {
            self.git(&["config", key, value]);
        }
    }

    /// Adds a bare repository as `origin` and pushes `main` to it.
    pub fn with_origin(self) -> Self {
        let bare = self.bare();
        self.git(&["init", "-q", "--bare", "-b", "main", bare.to_str().unwrap()]);
        self.git(&["remote", "add", "origin", bare.to_str().unwrap()]);
        self.git(&["push", "-q", "-u", "origin", "main"]);
        self
    }

    /// Makes `origin` look like a repository on `url`, while pushes still go to the local one.
    pub fn hosted_at(self, url: &str) -> Self {
        let repo = self.with_origin();
        repo.git(&["remote", "set-url", "--push", "origin", repo.bare().to_str().unwrap()]);
        repo.git(&["remote", "set-url", "origin", url]);
        repo
    }

    pub fn bare(&self) -> PathBuf {
        self.dir.with_extension("git")
    }

    /// Someone else's clone of `origin`.
    pub fn colleague(&self) -> Repo {
        let dir = self.dir.with_extension("colleague");
        // Set while cloning: Git for Windows would already write the files with CRLF.
        self.git(&["clone", "-q", "-c", "core.autocrlf=false", self.bare().to_str().unwrap(), dir.to_str().unwrap()]);
        let repo = Repo { dir };
        repo.configure();
        repo.git(&["config", "user.name", "Colleague"]);
        repo.git(&["config", "user.email", "colleague@example.com"]);
        repo
    }

    pub fn try_git(&self, args: &[&str]) -> Result<String, String> {
        let mut cmd = Command::new("git");
        let out = cmd.current_dir(&self.dir).args(args).env("GIT_EDITOR", "true").output().unwrap();
        let text = |b: &[u8]| String::from_utf8_lossy(b).trim_end().replace("\r\n", "\n");
        if out.status.success() { Ok(text(&out.stdout)) } else { Err(text(&out.stderr)) }
    }

    pub fn git(&self, args: &[&str]) -> String {
        self.try_git(args).unwrap_or_else(|e| panic!("git {args:?}: {e}"))
    }

    pub fn write(&self, path: &str, text: &str) {
        let path = self.dir.join(path);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    }

    pub fn read(&self, path: &str) -> String {
        std::fs::read_to_string(self.dir.join(path)).unwrap()
    }

    pub fn commit(&self, path: &str, text: &str, message: &str) {
        self.write(path, text);
        self.git(&["add", "-A"]);
        self.git(&["commit", "-q", "-m", message]);
    }

    /// Commit summaries of a branch, newest first.
    pub fn log(&self, rev: &str) -> Vec<String> {
        self.git(&["log", "--format=%s", rev]).lines().map(str::to_owned).collect()
    }

    pub fn head(&self) -> String {
        self.git(&["rev-parse", "--abbrev-ref", "HEAD"])
    }

    pub fn sha(&self, rev: &str) -> String {
        self.git(&["rev-parse", rev])
    }

    pub fn branches(&self) -> Vec<String> {
        self.git(&["for-each-ref", "--format=%(refname:short)", "refs/heads"]).lines().map(str::to_owned).collect()
    }

    pub fn status(&self) -> String {
        self.git(&["status", "--porcelain"])
    }
}

/// Holds the turn and a clean home folder; make the repositories after it.
pub struct Home {
    _turn: MutexGuard<'static, ()>,
}

impl Home {
    pub fn new() -> Self {
        let turn = TURN.lock().unwrap_or_else(|e| e.into_inner());
        let mut s = system::state();
        // A short, plain path (macOS: without the /var link), because the app shows and compares paths.
        let tmp = std::env::temp_dir().canonicalize().unwrap();
        let tmp = tmp.to_str().unwrap().trim_start_matches(r"\\?\");
        s.home = Path::new(tmp).join(format!("gc-ui-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&s.home);
        std::fs::create_dir_all(&s.home).unwrap();
        s.keychain.clear();
        s.opened.clear();
        s.restarts = 0;
        crate::graphics::set_running(None);
        s.picks.clear();
        s.server = "http://127.0.0.1:9".into();
        drop(s);
        Self { _turn: turn }
    }

    pub fn path(&self) -> PathBuf {
        system::state().home.clone()
    }

    /// Starts the app with these repositories open.
    pub fn open(self, repos: &[&Repo]) -> App {
        self.open_with(repos, "")
    }

    /// `settings`: extra lines for the top of the settings file.
    pub fn open_with(self, repos: &[&Repo], settings: &str) -> App {
        let dir = system::config_dir().unwrap().join("GitCachalot");
        std::fs::create_dir_all(&dir).unwrap();
        let paths: Vec<_> = repos.iter().map(|r| format!("{:?}", r.dir.to_str().unwrap())).collect();
        // Nothing happens in the background unless a test asks for it.
        let fetch = if settings.contains("auto_fetch_minutes") { "" } else { "auto_fetch_minutes = 0\n" };
        let text = format!(
            "active = 0\nlanguage = \"en\"\n{fetch}{settings}\n\
             [[profiles]]\nid = \"work\"\nname = \"Work\"\ngit_name = \"Tester\"\ngit_email = \"tester@example.com\"\nopen_repos = [{}]\n\
             [[profiles]]\nid = \"personal\"\nname = \"Personal\"\n",
            paths.join(", ")
        );
        std::fs::write(dir.join("config.toml"), text).unwrap();
        self.start()
    }

    /// Starts the app with the settings as they are; without any, as after the installation.
    pub fn start(self) -> App {
        crate::theme::reset();
        // Characters the built-in fonts lack come from the system's fonts in the real window.
        let h = Harness::builder().with_size(SIZE).with_step_dt(STEP).allow_missing_glyphs().build_eframe(|cc| GcApp::new(cc));
        let mut app = App { h, home: self, clipboard: None, status: None };
        app.settle();
        app
    }
}

pub struct App {
    h: Harness<'static, GcApp>,
    home: Home,
    clipboard: Option<String>,
    /// The last notification; a success leaves the screen after a few seconds.
    status: Option<(String, bool)>,
}

/// Something on screen.
#[derive(Clone, Debug)]
pub struct Item {
    pub text: String,
    pub rect: Rect,
    pub role: Role,
    pub enabled: bool,
}

/// Without the icon characters, which are in the font's private area.
fn plain(text: &str) -> String {
    text.chars().filter(|c| !('\u{e000}'..='\u{f8ff}').contains(c)).collect::<String>().trim().to_owned()
}

impl App {
    /// Closes the app and starts it again with what it saved.
    pub fn restart(self) -> App {
        self.restart_after(|| ())
    }

    /// As `restart`, with something done while the app is closed.
    pub fn restart_after(self, change: impl FnOnce()) -> App {
        let App { mut h, home, .. } = self;
        h.state_mut().on_exit();
        drop(h);
        change();
        home.start()
    }

    /// Clicks the window's close button. Returns whether the app lets it close.
    pub fn close_window(&mut self) -> bool {
        self.h.input_mut().viewports.entry(egui::ViewportId::ROOT).or_default().events.push(egui::ViewportEvent::Close);
        self.step();
        let stays = self.sent(&egui::ViewportCommand::CancelClose);
        self.settle();
        !stays
    }

    /// Whether the app asked this of its window in the last frame.
    pub fn sent(&self, command: &egui::ViewportCommand) -> bool {
        self.h.output().viewport_output[&egui::ViewportId::ROOT].commands.contains(command)
    }

    pub fn state(&self) -> &GcApp {
        self.h.state()
    }

    pub fn state_mut(&mut self) -> &mut GcApp {
        self.h.state_mut()
    }

    pub fn items(&self) -> Vec<Item> {
        let screen = Rect::from_min_size(Pos2::ZERO, SIZE);
        let all = self.h.query_all_by(|n| n.role() != Role::TextRun && (n.label().is_some() || n.value().is_some()));
        all.map(|n| {
            let node = n.accesskit_node();
            Item { text: plain(&node.label().or(node.value()).unwrap_or_default()), rect: n.rect(), role: node.role(), enabled: !node.is_disabled() }
        })
        .filter(|i| !i.text.is_empty() && screen.contains(i.rect.center()))
        .collect()
    }

    fn found(&self, at: At, text: &str) -> Vec<Item> {
        self.items().into_iter().filter(|i| i.text == text && at.contains(i.rect.center())).collect()
    }

    pub fn has(&self, at: At, text: &str) -> bool {
        !self.found(at, text).is_empty()
    }

    /// Whether any text on screen contains this.
    pub fn mentions(&self, part: &str) -> bool {
        self.items().iter().any(|i| i.text.contains(part))
    }

    /// Draws one frame for each event.
    fn step(&mut self) {
        self.h.step();
        if let Some(status) = self.h.state().status() {
            self.status = Some(status.clone());
        }
        for c in &self.h.output().platform_output.commands {
            if let egui::OutputCommand::CopyText(text) = c {
                self.clipboard = Some(text.clone());
            }
        }
    }

    pub fn steps(&mut self, n: usize) {
        for _ in 0..n {
            self.step();
        }
    }

    fn dump(&self) -> String {
        let lines: Vec<_> = self.items().iter().map(|i| format!("  {:?} {:?} at {:?}{}", i.role, i.text, i.rect.center(), if i.enabled { "" } else { " (disabled)" })).collect();
        format!("last status: {:?}\n{}", self.status, lines.join("\n"))
    }

    #[track_caller]
    pub fn wait(&mut self, what: &str, ok: impl Fn(&Self) -> bool) {
        let start = Instant::now();
        while !ok(self) {
            assert!(start.elapsed() < TIMEOUT, "timed out waiting for {what}; on screen:\n{}", self.dump());
            self.step();
            std::thread::sleep(Duration::from_millis(4));
        }
    }

    /// Runs until no operation, load or request is going on.
    #[track_caller]
    pub fn settle(&mut self) {
        self.steps(3);
        self.wait("the app to finish its work", |a| a.state().idle());
        self.steps(3);
        self.wait("the app to finish its work", |a| a.state().idle());
    }

    #[track_caller]
    pub fn item(&mut self, at: At, text: &str) -> Item {
        self.wait(&format!("{text:?} ({at:?})"), |a| a.has(at, text));
        self.steps(2);
        let mut found = self.found(at, text);
        // A label over its button, or a window over the list behind it: take what is clickable.
        if found.iter().any(|i| i.role != Role::Label) {
            found.retain(|i| i.role != Role::Label);
        }
        assert!(found.len() == 1, "{} times {text:?} ({at:?}); on screen:\n{}", found.len(), self.dump());
        found.remove(0)
    }

    fn button(&mut self, pos: Pos2, button: egui::PointerButton, modifiers: Modifiers) {
        self.h.event(egui::Event::PointerMoved(pos));
        self.step();
        self.press(pos, button, modifiers);
    }

    fn press(&mut self, pos: Pos2, button: egui::PointerButton, modifiers: Modifiers) {
        for pressed in [true, false] {
            let event = egui::Event::PointerButton { pos, button, pressed, modifiers };
            // Held keys come as events of their own, each with its own frame.
            if modifiers.is_none() { self.h.event(event) } else { self.h.event_modifiers(event, modifiers) }
            self.step();
        }
    }

    pub fn click_pos(&mut self, pos: Pos2) {
        self.button(pos, egui::PointerButton::Primary, Modifiers::NONE);
        self.settle();
    }

    /// Clicks without waiting for what it starts.
    #[track_caller]
    pub fn click_only(&mut self, text: &str) {
        let pos = self.item(At::Any, text).rect.center();
        self.button(pos, egui::PointerButton::Primary, Modifiers::NONE);
    }

    #[track_caller]
    pub fn click_at(&mut self, at: At, text: &str) {
        let item = self.item(at, text);
        assert!(item.enabled, "{text:?} is disabled; on screen:\n{}", self.dump());
        self.click_pos(item.rect.center());
    }

    #[track_caller]
    pub fn click(&mut self, text: &str) {
        self.click_at(At::Any, text);
    }

    /// The buttons also say what they undo.
    #[track_caller]
    fn click_starting(&mut self, start: &str) {
        let found = self.items().into_iter().find(|i| At::Toolbar.contains(i.rect.center()) && i.text.starts_with(start)).unwrap();
        assert!(found.enabled, "{start:?} is disabled");
        self.click_pos(found.rect.center());
    }

    #[track_caller]
    pub fn undo(&mut self) {
        self.click_starting("Undo");
    }

    #[track_caller]
    pub fn redo(&mut self) {
        self.click_starting("Redo");
    }

    /// The first of several, from the top.
    #[track_caller]
    pub fn click_nth(&mut self, at: At, text: &str, n: usize) {
        self.click_nth_only(at, text, n);
        self.settle();
    }

    /// As `click_nth`, without waiting for what it starts.
    #[track_caller]
    pub fn click_nth_only(&mut self, at: At, text: &str, n: usize) {
        self.wait(text, |a| a.found(at, text).len() > n);
        let mut found = self.found(at, text);
        found.sort_by(|a, b| a.rect.top().total_cmp(&b.rect.top()));
        self.button(found[n].rect.center(), egui::PointerButton::Primary, Modifiers::NONE);
    }

    #[track_caller]
    pub fn click_with(&mut self, at: At, text: &str, modifiers: Modifiers) {
        let item = self.item(at, text);
        self.button(item.rect.center(), egui::PointerButton::Primary, modifiers);
        self.settle();
    }

    #[track_caller]
    pub fn double_click(&mut self, at: At, text: &str) {
        let pos = self.item(at, text).rect.center();
        self.button(pos, egui::PointerButton::Primary, Modifiers::NONE);
        self.press(pos, egui::PointerButton::Primary, Modifiers::NONE);
        self.settle();
    }

    #[track_caller]
    pub fn middle_click(&mut self, at: At, text: &str) {
        let pos = self.item(at, text).rect.center();
        self.button(pos, egui::PointerButton::Middle, Modifiers::NONE);
        self.settle();
    }

    /// Opens the right-click menu of something and picks from it; more than one entry goes through submenus.
    #[track_caller]
    pub fn menu(&mut self, at: At, text: &str, entries: &[&str]) {
        let item = self.item(at, text);
        // Rows are wide; stay away from the buttons on their right.
        let pos = item.rect.left_center() + vec2((item.rect.width() * 0.5).min(60.0), 0.0);
        self.menu_pos(if at == At::Middle { item.rect.center() } else { pos }, entries);
    }

    /// As `menu`, for the first of several from the top: a pushed branch is under LOCAL and under its remote.
    #[track_caller]
    pub fn menu_first(&mut self, at: At, text: &str, entries: &[&str]) {
        self.wait(text, |a| a.has(at, text));
        let found = self.found(at, text);
        let top = found.iter().min_by(|a, b| a.rect.top().total_cmp(&b.rect.top())).unwrap();
        self.menu_pos(top.rect.left_center() + vec2(60.0, 0.0), entries);
    }

    #[track_caller]
    pub fn menu_pos(&mut self, pos: Pos2, entries: &[&str]) {
        self.button(pos, egui::PointerButton::Secondary, Modifiers::NONE);
        self.settle();
        for entry in entries {
            let item = self.item(At::Any, entry);
            assert!(item.enabled, "{entry:?} is disabled");
            self.click_pos(item.rect.center());
        }
    }

    #[track_caller]
    pub fn hover(&mut self, at: At, text: &str) {
        let pos = self.item(at, text).rect.center();
        self.point_at(pos);
    }

    /// Scrolls whatever is at `pos` down by this much.
    pub fn scroll(&mut self, pos: Pos2, down: f32) {
        self.point_at(pos);
        self.h.event(egui::Event::MouseWheel {
            unit: egui::MouseWheelUnit::Point,
            delta: vec2(0.0, -down),
            phase: egui::TouchPhase::Move,
            source: egui::MouseWheelSource::Wheel,
            modifiers: Modifiers::NONE,
        });
        self.steps(20);
    }

    pub fn point_at(&mut self, pos: Pos2) {
        self.h.event(egui::Event::PointerMoved(pos));
        self.steps(5);
    }

    /// The fill of the smallest box drawn around this point, such as the button there.
    pub fn fill_at(&self, pos: Pos2) -> egui::Color32 {
        let boxes = self.h.output().shapes.iter().filter_map(|s| match &s.shape {
            egui::Shape::Rect(r) if r.rect.contains(pos) && r.fill != egui::Color32::TRANSPARENT => Some(r),
            _ => None,
        });
        boxes.min_by(|a, b| a.rect.area().total_cmp(&b.rect.area())).expect("nothing is drawn there").fill
    }

    pub fn cursor(&self) -> egui::CursorIcon {
        self.h.output().platform_output.cursor_icon
    }

    /// Presses the mouse button here and keeps it down.
    pub fn hold(&mut self, pos: Pos2) {
        self.point_at(pos);
        self.h.event(egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed: true, modifiers: Modifiers::NONE });
        self.steps(2);
    }

    /// Lets go of the mouse button after moving here.
    pub fn release(&mut self, pos: Pos2) {
        self.point_at(pos);
        self.h.event(egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed: false, modifiers: Modifiers::NONE });
        self.settle();
    }

    #[track_caller]
    pub fn drag(&mut self, from: Pos2, to: Pos2) {
        let press = |pos, pressed| egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed, modifiers: Modifiers::NONE };
        self.h.event(egui::Event::PointerMoved(from));
        self.step();
        self.h.event(press(from, true));
        self.step();
        for i in 1..=8 {
            self.h.event(egui::Event::PointerMoved(from + (to - from) * (i as f32 / 8.0)));
            self.step();
        }
        self.h.event(press(to, false));
        self.settle();
    }

    pub fn key(&mut self, modifiers: Modifiers, key: Key) {
        self.h.key_press_modifiers(modifiers, key);
        self.settle();
    }

    /// Presses a key without waiting for what it starts.
    pub fn press_only(&mut self, key: Key) {
        self.h.key_press_modifiers(Modifiers::NONE, key);
        self.step();
    }

    /// Text boxes, from the top.
    pub fn fields(&self, at: At) -> Vec<Rect> {
        let inputs = self.h.query_all_by(|n| matches!(n.role(), Role::TextInput | Role::MultilineTextInput | Role::PasswordInput));
        let mut rects: Vec<Rect> = inputs.map(|n| n.rect()).filter(|r| at.contains(r.center()) && r.center().y > 0.0).collect();
        rects.sort_by(|a, b| a.top().total_cmp(&b.top()));
        rects
    }

    /// Replaces the text of the `n`-th text box.
    #[track_caller]
    pub fn fill(&mut self, at: At, n: usize, text: &str) {
        let what = format!("text box {n} ({at:?})");
        self.wait(&what, |a| a.fields(at).len() > n);
        // A window that just opened still moves to the middle.
        self.settle();
        let r = self.fields(at)[n];
        self.click_pos(pos2(r.left() + 6.0, r.top() + 10.0));
        self.h.key_press_modifiers(Modifiers::COMMAND, Key::A);
        self.step();
        self.type_text(text);
    }

    /// Types where the cursor is.
    pub fn type_text(&mut self, text: &str) {
        self.h.event(egui::Event::Text(text.to_owned()));
        self.steps(2);
    }

    /// Fills in the commit box and commits.
    #[track_caller]
    pub fn commit(&mut self, summary: &str, button: &str) {
        let first = self.fields(At::Panel).len() - 2;
        self.fill(At::Panel, first, summary);
        self.click_at(At::Panel, button);
    }

    /// The notification covers the bottom of the sidebar until it closes by itself.
    pub fn wait_out_notification(&mut self) {
        self.steps(50);
    }

    /// Closes the app; what it still had to end is done afterwards.
    pub fn quit(self) -> Home {
        let App { h, home, .. } = self;
        drop(h);
        home
    }

    /// The last thing the app reported, which must have worked.
    #[track_caller]
    pub fn done(&mut self, text: &str) {
        match self.status.take() {
            Some((t, false)) if t.contains(text) => {}
            other => panic!("expected {text:?} to be reported, got {other:?}; on screen:\n{}", self.dump()),
        }
    }

    #[track_caller]
    pub fn failed(&mut self, text: &str) {
        match self.status.take() {
            Some((t, true)) if t.contains(text) => {}
            other => panic!("expected the error {text:?}, got {other:?}; on screen:\n{}", self.dump()),
        }
    }

    #[track_caller]
    pub fn sees(&self, text: &str) {
        assert!(self.mentions(text), "{text:?} is not on screen:\n{}", self.dump());
    }

    #[track_caller]
    pub fn sees_not(&self, text: &str) {
        assert!(!self.mentions(text), "{text:?} is still on screen:\n{}", self.dump());
    }

    /// The system's copy shortcut; the window gets it as an event of its own, not as a key.
    pub fn copy_shortcut(&mut self) {
        self.h.event(egui::Event::Copy);
        self.steps(2);
    }

    pub fn copied_nothing(&self) -> bool {
        self.clipboard.is_none()
    }

    /// What was copied last.
    #[track_caller]
    pub fn copied(&mut self) -> String {
        self.clipboard.take().expect("nothing was copied")
    }

    /// Rereads the repository after a change made outside the app.
    pub fn refresh(&mut self) {
        self.key(Modifiers::NONE, Key::F5);
    }
}

impl Drop for Home {
    fn drop(&mut self) {
        let dir = system::state().home.clone();
        let _ = std::fs::remove_dir_all(dir);
    }
}
