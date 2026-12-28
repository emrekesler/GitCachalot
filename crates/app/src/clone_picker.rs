//! Choosing the repository to clone from the account connected to the profile: service, workspace, repository. The
//! choice only fills in the address, so one typed by hand works as before.

use std::sync::{Arc, Weak};

use eframe::egui::{self, vec2, Button, Key, Popup, PopupCloseBehavior, RichText, ScrollArea, TextEdit};

use crate::commit_search::fold;
use crate::hosting::Host;
use crate::i18n::t;
use crate::rows::{self, Row};
use crate::theme::{self, icons};
use crate::{bitbucket, github, tf};

const WIDTH: f32 = 400.0;
/// With its margins the open list is as wide as the box.
const LIST_WIDTH: f32 = WIDTH - 14.0;
const ROW_SIZE: f32 = 13.0;

/// A workspace or a repository: `id` is its part of the address.
#[derive(Clone, Debug, PartialEq)]
pub struct Choice {
    pub id: String,
    pub name: String,
}

#[derive(Debug, PartialEq)]
pub struct Workspace {
    choice: Choice,
    /// `None`: not asked for yet. GitHub gives them all at once, Bitbucket per workspace.
    repos: Option<Vec<Choice>>,
}

/// What the service answered.
pub enum Found {
    Workspaces(Vec<Workspace>),
    Repos(Vec<Choice>),
}

/// What the app has to do for the picker.
pub enum Ask {
    /// Go to Integrations; no account is connected.
    Connect,
    /// Get the workspaces, or the repositories of `workspace`.
    Load { host: Host, workspace: Option<String>, session: Weak<()> },
}

#[derive(Default)]
pub struct ClonePicker {
    host: Option<Host>,
    workspaces: Option<Vec<Workspace>>,
    /// Position in `workspaces`.
    workspace: Option<usize>,
    /// The request going on. Dropping it makes the request stop and its answer go unused.
    loading: Option<Arc<()>>,
    error: Option<String>,
    filter: String,
    focus: bool,
}

/// Asks the service; belongs on a background thread. `user` is the GitHub account, `email` the Atlassian one.
pub fn load(host: Host, token: &str, user: &str, email: &str, workspace: Option<&str>, session: &Weak<()>) -> Result<Found, String> {
    let wanted = || session.strong_count() > 0;
    Ok(match (host, workspace) {
        (Host::GitHub, _) => Found::Workspaces(by_owner(github::list_repos(token, wanted)?, user)),
        (Host::Bitbucket, None) => {
            let list = sorted(bitbucket::list_workspaces(email, token, wanted)?);
            Found::Workspaces(list.into_iter().map(|choice| Workspace { choice, repos: None }).collect())
        }
        (Host::Bitbucket, Some(w)) => Found::Repos(sorted(bitbucket::list_repos(email, token, w, wanted)?)),
    })
}

fn sorted(mut list: Vec<Choice>) -> Vec<Choice> {
    list.sort_by_cached_key(|c| (fold(&c.name), c.id.clone()));
    list
}

/// Groups `(owner, name)` pairs. The user's own account comes first, even without a repository.
fn by_owner(repos: Vec<(String, String)>, user: &str) -> Vec<Workspace> {
    let choice = |s: String| Choice { name: s.clone(), id: s };
    let mut groups = std::collections::BTreeMap::<String, Vec<Choice>>::new();
    if !user.is_empty() {
        groups.insert(user.to_owned(), Vec::new());
    }
    for (owner, name) in repos {
        groups.entry(owner).or_default().push(choice(name));
    }
    let mut out: Vec<_> = groups.into_iter().map(|(owner, repos)| Workspace { choice: choice(owner), repos: Some(sorted(repos)) }).collect();
    out.sort_by_cached_key(|w| (w.choice.id != user, fold(&w.choice.id)));
    out
}

fn address(host: Host, workspace: &str, repo: &str) -> String {
    let site = match host {
        Host::GitHub => "github.com",
        Host::Bitbucket => "bitbucket.org",
    };
    format!("https://{site}/{workspace}/{repo}.git")
}

/// The choices whose name or address contains `filter`.
fn matching<'a>(choices: &'a [Choice], filter: &str) -> Vec<(usize, &'a Choice)> {
    let filter = fold(filter.trim());
    choices.iter().enumerate().filter(|(_, c)| fold(&c.name).contains(&filter) || fold(&c.id).contains(&filter)).collect()
}

impl ClonePicker {
    #[cfg(test)]
    pub fn loading(&self) -> bool {
        self.loading.is_some()
    }

    /// Takes the answer to `session`'s request, unless something else was chosen since.
    pub fn receive(&mut self, session: &Weak<()>, result: Result<Found, String>) {
        if !self.loading.as_ref().is_some_and(|l| Weak::ptr_eq(&Arc::downgrade(l), session)) {
            return;
        }
        self.loading = None;
        match result {
            Ok(Found::Workspaces(list)) => {
                self.workspace = (list.len() == 1).then_some(0);
                self.workspaces = Some(list);
            }
            Ok(Found::Repos(repos)) => {
                if let Some(w) = self.current_mut() {
                    w.repos = Some(repos);
                }
            }
            Err(e) => self.error = Some(e),
        }
    }

    fn current(&self) -> Option<&Workspace> {
        self.workspaces.as_ref()?.get(self.workspace?)
    }

    fn current_mut(&mut self) -> Option<&mut Workspace> {
        self.workspaces.as_mut()?.get_mut(self.workspace?)
    }

    /// The repository of the chosen workspace that `url` is the address of.
    fn chosen(&self, url: &str) -> Option<&Choice> {
        let (host, w) = (self.host?, self.current()?);
        w.repos.as_ref()?.iter().find(|r| address(host, &w.choice.id, &r.id) == url.trim())
    }

    /// Forgets what depends on an earlier choice, also the address if it came from there.
    fn leave(&mut self, url: &mut String) {
        if self.chosen(url).is_some() {
            url.clear();
        }
        (self.workspace, self.loading, self.error) = (None, None, None);
    }

    fn pick_host(&mut self, host: Host, url: &mut String) {
        self.leave(url);
        (self.host, self.workspaces) = (Some(host), None);
    }

    /// The request that is needed for what is chosen now, if it isn't going on already.
    fn request(&mut self) -> Option<Ask> {
        let host = self.host?;
        if self.loading.is_some() || self.error.is_some() {
            return None;
        }
        let workspace = match (&self.workspaces, self.current()) {
            (None, _) => None,
            (Some(_), Some(w)) if w.repos.is_none() => Some(w.choice.id.clone()),
            _ => return None,
        };
        let session = Arc::new(());
        let weak = Arc::downgrade(&session);
        self.loading = Some(session);
        Some(Ask::Load { host, workspace, session: weak })
    }

    /// Three rows of the clone window's grid. `accounts`: the connected services with the account's name.
    pub fn rows(&mut self, ui: &mut egui::Ui, accounts: &[(Host, String)], url: &mut String) -> Option<Ask> {
        ui.label(t("Account"));
        if accounts.is_empty() {
            let mut ask = None;
            ui.horizontal(|ui| {
                ui.label(RichText::new(t("No GitHub or Bitbucket account")).color(theme::c().text_dim));
                if ui.button(t("Connect an account…")).on_hover_text(t("Then you can choose a repo from a list here.")).clicked() {
                    ask = Some(Ask::Connect);
                }
            });
            ui.end_row();
            return ask;
        }
        if self.host.is_none() && let [(only, _)] = accounts {
            self.host = Some(*only);
        }
        ui.horizontal(|ui| {
            for (host, name) in accounts {
                let on = self.host == Some(*host);
                if ui.add(Button::new(host.label()).selected(on)).on_hover_text(name).clicked() && !on {
                    self.pick_host(*host, url);
                }
            }
        });
        ui.end_row();

        ui.label(t("Workspace"));
        let list: Vec<Choice> = self.workspaces.iter().flatten().map(|w| w.choice.clone()).collect();
        let text = match (&self.workspaces, self.current()) {
            (_, Some(w)) => w.choice.name.clone(),
            (None, _) if self.loading.is_some() => t("Loading…").into(),
            (Some(l), _) if l.is_empty() => t("No workspaces found").into(),
            _ => t("Choose a workspace").into(),
        };
        // GitHub leaves out what an organization hasn't allowed, without saying so.
        let hint = (self.host == Some(Host::GitHub)).then_some(t("Is an organization missing? It may have to approve GitCachalot first."));
        if let Some(i) = self.select(ui, t("Workspace"), &text, &list, hint) && self.workspace != Some(i) {
            self.leave(url);
            self.workspace = Some(i);
        }
        ui.end_row();

        ui.label(t("Repo"));
        let list = self.current().and_then(|w| w.repos.clone()).unwrap_or_default();
        let text = match (self.chosen(url), self.current()) {
            (Some(r), _) => r.name.clone(),
            (_, Some(Workspace { repos: None, .. })) if self.loading.is_some() => t("Loading…").into(),
            (_, Some(Workspace { repos: Some(r), .. })) if r.is_empty() => t("No repos in this workspace").into(),
            _ => t("Choose a repo").into(),
        };
        if let Some(i) = self.select(ui, t("Repo"), &text, &list, None)
            && let (Some(host), Some(w)) = (self.host, self.current())
        {
            *url = address(host, &w.choice.id, &list[i].id);
        }
        ui.end_row();
        self.request()
    }

    /// Why the list couldn't be loaded; below the grid, where a long text can wrap.
    pub fn problem(&mut self, ui: &mut egui::Ui) {
        let Some(error) = &self.error else { return };
        ui.add_space(4.0);
        let text = tf!("Couldn't load the list: {e}", e = error);
        ui.add(egui::Label::new(RichText::new(text).color(theme::c().red)).wrap());
        if ui.button(t("Try again")).clicked() {
            self.error = None;
        }
    }

    /// A box that opens a list with a search. Returns the position of what was picked.
    fn select(&mut self, ui: &mut egui::Ui, label: &str, text: &str, choices: &[Choice], hint: Option<&str>) -> Option<usize> {
        let button = Button::new(text).right_text(icons::CARET_DOWN).truncate().min_size(vec2(WIDTH, 0.0));
        let size = vec2(WIDTH, ui.spacing().interact_size.y);
        let r = ui.add_enabled_ui(!choices.is_empty(), |ui| ui.add_sized(size, button)).inner;
        rows::name(&r, &format!("{label}: {text}"));
        if r.clicked() {
            self.filter.clear();
            self.focus = true;
        }
        let window = ui.layer_id();
        let mut picked = None;
        Popup::menu(&r).close_behavior(PopupCloseBehavior::CloseOnClickOutside).width(LIST_WIDTH).show(|ui| {
            // A quick click raises the window too, which would then cover the list.
            ui.ctx().set_sublayer(window, ui.layer_id());
            ui.set_width(LIST_WIDTH);
            // Always the same height: a popup that shrinks with the filter jumps to the other side of the button.
            ui.set_height(290.0);
            picked = self.list(ui, choices, hint);
            if picked.is_some() {
                ui.close();
            }
        });
        picked
    }

    fn list(&mut self, ui: &mut egui::Ui, choices: &[Choice], hint: Option<&str>) -> Option<usize> {
        let search = ui.add(TextEdit::singleline(&mut self.filter).hint_text(t("Search")).margin(vec2(8.0, 6.0)).desired_width(f32::INFINITY));
        if std::mem::take(&mut self.focus) {
            search.request_focus();
        }
        if let Some(hint) = hint {
            // A menu stretches its lines to the full width.
            ui.allocate_ui_with_layout(vec2(ui.available_width(), 0.0), egui::Layout::top_down(egui::Align::LEFT), |ui| {
                ui.add(egui::Label::new(RichText::new(hint).small().color(theme::c().text_dim)).wrap());
            });
        }
        ui.add_space(4.0);
        let shown = matching(choices, &self.filter);
        let mut picked = None;
        if search.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter)) {
            // Without a search the first one would be picked by accident.
            picked = shown.first().filter(|_| !self.filter.trim().is_empty()).map(|(i, _)| *i);
            if picked.is_none() {
                search.request_focus();
            }
        }
        if shown.is_empty() {
            ui.label(RichText::new(t("No matches")).color(theme::c().text_dim));
        }
        ui.spacing_mut().item_spacing.y = 0.0;
        let mut scroll = ScrollArea::vertical().auto_shrink([false, true]);
        if search.changed() {
            scroll = scroll.vertical_scroll_offset(0.0);
        }
        scroll.show_rows(ui, ROW_SIZE + 10.0, shown.len(), |ui, range| {
            for (i, c) in &shown[range] {
                let mut row = Row::new(&c.name, ROW_SIZE);
                if fold(&c.name) != fold(&c.id) {
                    row.right.push((c.id.clone(), theme::c().text_dim));
                }
                if row.show(ui).clicked() {
                    picked = Some(*i);
                }
            }
        });
        picked
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn choice(id: &str, name: &str) -> Choice {
        Choice { id: id.into(), name: name.into() }
    }

    fn ask(p: &mut ClonePicker) -> (Option<String>, Weak<()>) {
        match p.request() {
            Some(Ask::Load { workspace, session, .. }) => (workspace, session),
            _ => panic!("nothing was asked for"),
        }
    }

    #[test]
    fn repositories_are_grouped_with_the_own_account_first() {
        let repos = [("acme", "web"), ("Zeta", "a"), ("acme", "Api")].map(|(o, r)| (o.to_owned(), r.to_owned())).to_vec();
        let list = by_owner(repos, "octo");
        let names: Vec<_> = list.iter().map(|w| (w.choice.id.as_str(), w.repos.iter().flatten().map(|r| r.id.as_str()).collect::<Vec<_>>())).collect();
        assert_eq!(names, [("octo", vec![]), ("acme", vec!["Api", "web"]), ("Zeta", vec!["a"])]);
        assert!(by_owner(Vec::new(), "").is_empty());
    }

    #[test]
    fn search_finds_names_and_addresses() {
        let choices = [choice("isik-app", "Işık Uygulaması"), choice("web", "Website")];
        let found = |f: &str| matching(&choices, f).into_iter().map(|(i, _)| i).collect::<Vec<_>>();
        assert_eq!((found(" ISIK "), found("-app"), found("SITE"), found(""), found("x")), (vec![0], vec![0], vec![1], vec![0, 1], vec![]));
    }

    /// Press and release may arrive in the same frame, also when the list was open before.
    #[test]
    fn the_open_list_is_above_the_window() {
        let ctx = egui::Context::default();
        let repos = Some((0..9).map(|i| choice(&format!("r{i}"), &format!("r{i}"))).collect());
        let mut p = ClonePicker { workspaces: Some(vec![Workspace { choice: choice("acme", "acme"), repos }]), workspace: Some(0), ..Default::default() };
        let accounts = [(Host::GitHub, String::new())];
        let mut frame = |events: Vec<egui::Event>| {
            let mut window = None;
            let mut row = egui::Rect::NOTHING;
            let input = egui::RawInput { screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, vec2(900.0, 700.0))), events, ..Default::default() };
            ctx.run_ui(input, |ui| {
                egui::Modal::new(egui::Id::unique("window")).show(ui.ctx(), |ui| {
                    window = Some(ui.layer_id());
                    ui.set_width(520.0);
                    row = egui::Grid::new("grid").show(ui, |ui| p.rows(ui, &accounts, &mut String::new())).response.rect;
                });
            })
            .drop_without_applying_deltas();
            (window, row)
        };
        for _ in 0..3 {
            frame(Vec::new());
        }
        let rows = frame(Vec::new()).1;
        // The middle one of the three rows is the workspace, the last one the repository.
        for y in [rows.center().y, rows.bottom() - 10.0, rows.center().y] {
            let at = egui::pos2(rows.center().x, y);
            let press = |pressed| egui::Event::PointerButton { pos: at, button: egui::PointerButton::Primary, pressed, modifiers: Default::default() };
            frame(vec![egui::Event::PointerMoved(at), press(true), press(false)]);
            frame(Vec::new());
            let (window, _) = frame(Vec::new());
            assert!(Popup::is_any_open(&ctx));
            assert_ne!(ctx.layer_id_at(at + vec2(0.0, 40.0)), window, "the window covers the list");
            let esc = |pressed| egui::Event::Key { key: Key::Escape, physical_key: None, pressed, repeat: false, modifiers: Default::default() };
            frame(vec![esc(true), esc(false)]);
            frame(Vec::new());
            assert!(!Popup::is_any_open(&ctx));
        }
    }

    #[test]
    fn an_answer_to_an_earlier_choice_is_dropped() {
        let mut p = ClonePicker::default();
        let mut url = String::new();
        p.pick_host(Host::GitHub, &mut url);
        let (_, first) = ask(&mut p);
        assert!(p.request().is_none(), "asked once");
        p.pick_host(Host::Bitbucket, &mut url);
        assert_eq!(first.strong_count(), 0, "the request stops");
        let (_, second) = ask(&mut p);
        p.receive(&first, Ok(Found::Workspaces(by_owner(Vec::new(), "octo"))));
        assert!(p.workspaces.is_none());

        // The only workspace is chosen by itself, and its repositories are asked for.
        p.receive(&second, Ok(Found::Workspaces(vec![Workspace { choice: choice("acme", "Acme"), repos: None }])));
        let (workspace, third) = ask(&mut p);
        assert_eq!(workspace.as_deref(), Some("acme"));
        p.receive(&third, Err("down".into()));
        assert!(p.request().is_none(), "a failure waits for the user");
        p.error = None;
        let (_, fourth) = ask(&mut p);
        p.receive(&fourth, Ok(Found::Repos(vec![choice("web", "Web")])));

        // An address typed by hand stays when the choice changes; one from the list goes with it.
        url = "https://bitbucket.org/acme/web.git".into();
        assert_eq!(p.chosen(&url).unwrap().id, "web");
        p.pick_host(Host::GitHub, &mut url);
        assert_eq!(url, "");
        url = "git@example.com:a/b.git".into();
        p.pick_host(Host::Bitbucket, &mut url);
        assert_eq!(url, "git@example.com:a/b.git");
    }
}
