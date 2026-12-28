//! Application and profile settings.
//! The fields are written directly to `Config` and saved on every change.

use eframe::egui::{self, pos2, vec2, Align2, Rect, Stroke, Frame, Margin, RichText, Sense, TextEdit};

use crate::github;
use crate::graphics::{self, Kind};
use crate::hosting::Host;
use std::sync::{Arc, Weak};
use crate::i18n::{self, t, Lang};
use crate::profile::{Config, KEYSTORE};
use crate::tf;
use crate::theme::{self, icons};

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Section {
    General,
    Profile,
    Profiles,
    Integrations,
}

impl Section {
    const ALL: [Section; 4] = [Section::General, Section::Profile, Section::Profiles, Section::Integrations];

    fn label(self) -> (&'static str, &'static str) {
        match self {
            Section::General => (icons::GEAR, t("General")),
            Section::Profile => (icons::USER, t("Profile")),
            Section::Profiles => (icons::USERS, t("Profiles")),
            Section::Integrations => (icons::PLUGS, t("Integrations")),
        }
    }
}

pub struct SettingsPage {
    pub section: Section,
    /// Index of the profile being edited (not necessarily the active one).
    pub profile: usize,
    /// The token entered when connecting to GitHub.
    pub token: String,
    pub connecting: bool,
    browser: Option<(Host, Arc<()>)>,
    pub oauth_error: Option<String>,
    /// Why the user was sent to Integrations.
    pub reason: Option<String>,
    bb_email: String,
    bb_token: String,
    pub bb_connecting: bool,
    pub bb_error: Option<String>,
    /// The profile waiting for its deletion to be confirmed.
    pub confirm_delete: Option<usize>,
}

impl SettingsPage {
    pub fn new(profile: usize, section: Section) -> Self {
        Self { section, profile, browser: None, oauth_error: None, reason: None, token: String::new(), connecting: false, bb_token: String::new(), bb_email: String::new(), bb_connecting: false, bb_error: None, confirm_delete: None }
    }

    pub fn clear_credentials(&mut self) {
        self.browser = None;
        self.oauth_error = None;
        self.token.clear();
        self.bb_email.clear();
        self.bb_token.clear();
        self.bb_connecting = false;
        self.bb_error = None;
        self.connecting = false;
    }
}

#[cfg(test)]
impl SettingsPage {
    /// Waiting for an online service.
    pub fn waiting(&self) -> bool {
        self.browser.is_some() || self.connecting || self.bb_connecting
    }
}

pub enum SettingsAction {
    Browser { host: Host, id: String, session: Weak<()> },
    Exit,
    /// The config changed and must be saved.
    Changed,
    /// Verify the token and link it to the profile if it is valid. `None`: verify the one in the credential store.
    Connect { profile_id: String, token: Option<String> },
    Disconnect(String),
    ConnectBitbucket { id: String, email: String, token: String },
    DisconnectBitbucket(String),
    AddProfile,
    DeleteProfile(usize),
    Activate(usize),
    OpenUrl(String),
    CheckUpdates,
    /// Start the app again, for the settings that need it.
    Restart,
    OpenThemesFolder,
    /// A message to show the user as an error.
    Failed(String),
}

/// `has_token`: whether the profile being edited has a token in the credential store.
pub fn show(ui: &mut egui::Ui, page: &mut SettingsPage, config: &mut Config, has_token: bool) -> Vec<SettingsAction> {
    let mut out = Vec::new();
    page.profile = page.profile.min(config.profiles.len() - 1);
    if !egui::Popup::is_any_open(ui.ctx()) && ui.memory(|m| m.focused().is_none() && m.top_modal_layer().is_none()) && ui.input(|i| i.key_pressed(egui::Key::Escape)) {
        out.push(SettingsAction::Exit);
    }
    let rail = (ui.available_width() * 0.23).clamp(198.0, 246.0);
    egui::Panel::left("settings_nav")
        .resizable(false)
        .default_size(rail)
        .size_range(rail..=rail)
        .frame(Frame::NONE.fill(theme::c().panel).inner_margin(Margin::symmetric(14, 22)))
        .show(ui, |ui| nav(ui, page, config, &mut out));
    let pad = ((ui.available_width() - 860.0) * 0.5).clamp(24.0, 112.0) as i8;
    egui::CentralPanel::default().frame(Frame::NONE.fill(theme::c().bg).inner_margin(Margin::symmetric(pad, 22))).show(ui, |ui| {
        let spacing = ui.spacing_mut();
        spacing.button_padding = vec2(12.0, 7.0);
        spacing.item_spacing = vec2(10.0, 7.0);
        spacing.interact_size.y = 30.0;
        egui::ScrollArea::vertical().id_salt(page.section as u8).auto_shrink([false, false]).show(ui, |ui| {
            ui.set_width(ui.available_width().min(860.0));
            match page.section {
                Section::General => general_section(ui, config, &mut out),
                Section::Profile => profile_section(ui, page, config, &mut out),
                Section::Profiles => profiles_section(ui, page, config, &mut out),
                Section::Integrations => integrations_section(ui, page, config, has_token, &mut out),
            }
        });
    });
    out
}

fn nav(ui: &mut egui::Ui, page: &mut SettingsPage, config: &Config, out: &mut Vec<SettingsAction>) {
    ui.spacing_mut().button_padding = vec2(9.0, 7.0);
    if ui.button(format!("{}   {}", icons::ARROW_LEFT, t("Exit settings"))).clicked() {
        out.push(SettingsAction::Exit);
    }
    ui.add_space(24.0);
    ui.label(RichText::new(t("Settings")).font(theme::semibold(21.0)).color(theme::c().text_strong));
    ui.add_space(12.0);
    for s in Section::ALL {
        let (icon, label) = s.label();
        if nav_item(ui, icon, label, page.section == s) {
            page.section = s;
            page.confirm_delete = None;
        }
    }
    ui.add_space(16.0);
    ui.separator();
    ui.add_space(14.0);
    ui.label(RichText::new(t("Editing profile")).color(theme::c().text_dim));
    ui.add_space(4.0);
    let current = &config.profiles[page.profile];
    let active = |i: usize| if i == config.active { format!("  ({})", t("active")) } else { String::new() };
    egui::ComboBox::from_id_salt("settings_profile")
        .width(ui.available_width()).truncate()
        .selected_text(RichText::new(format!("{}  {}{}", icons::USER_CIRCLE, current.name, active(page.profile))).size(15.0))
        .show_ui(ui, |ui| {
            for (i, p) in config.profiles.iter().enumerate() {
                if ui.selectable_label(i == page.profile, format!("{}{}", p.name, active(i))).clicked() {
                    page.profile = i;
                    page.clear_credentials();
                    page.confirm_delete = None;
                }
            }
        });
}

fn nav_item(ui: &mut egui::Ui, icon: &str, label: &str, selected: bool) -> bool {
    let (rect, resp) = ui.allocate_exact_size(vec2(ui.available_width(), 39.0), Sense::click());
    let p = ui.painter();
    if selected {
        p.rect_filled(rect, 7.0, theme::c().row_selected);
        p.vline(rect.left()+1.5, rect.top()+10.0..=rect.bottom()-10.0, Stroke::new(3.0,theme::c().accent));
    } else if resp.hovered() {
        p.rect_filled(rect, 7.0, theme::c().panel_hi);
    }
    crate::rows::name(&resp, label);
    let color = if selected { theme::c().selected_text } else { theme::c().text };
    p.text(rect.left_center() + vec2(22.0, 0.0), egui::Align2::CENTER_CENTER, icon, egui::FontId::proportional(19.0), color);
    p.text(rect.left_center() + vec2(48.0, 0.0), egui::Align2::LEFT_CENTER, label, if selected { theme::semibold(15.0) } else { egui::FontId::proportional(15.0) }, color);
    resp.on_hover_cursor(egui::CursorIcon::PointingHand).clicked()
}

fn title(ui: &mut egui::Ui, text: &str, sub: &str) {
    ui.label(RichText::new(text).font(theme::semibold(26.0)).color(theme::c().text_strong));
    ui.add_space(2.0);
    ui.label(RichText::new(sub).color(theme::c().text_dim));
    ui.add_space(14.0);
}

fn card(ui: &mut egui::Ui, add: impl FnOnce(&mut egui::Ui)) {
    Frame::NONE
        .fill(theme::c().panel)
        .stroke(egui::Stroke::new(1.0, theme::c().border))
        .corner_radius(9)
        .inner_margin(Margin::same(16))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            add(ui);
        });
}

pub fn option(ui: &mut egui::Ui, width: f32, label: &str, selected: bool, draw: impl FnOnce(&egui::Painter, Rect)) -> bool {
    let c = theme::c();
    let (rect, resp) = ui.allocate_exact_size(vec2(width, 108.0), Sense::click());
    let p = ui.painter_at(rect);
    let fill = if selected { c.row_selected } else if resp.hovered() { c.row_hover } else { c.panel };
    p.rect_filled(rect, 8.0, fill);
    let preview = Rect::from_min_max(rect.min + vec2(6.0, 6.0), rect.max - vec2(6.0, 34.0));
    draw(&p.with_clip_rect(preview), preview);
    let y = rect.bottom() - 17.0;
    let mark = pos2(rect.right() - 18.0, y);
    p.text(pos2(rect.left() + 12.0, y), Align2::LEFT_CENTER, label, theme::semibold(14.0), if selected { c.selected_text } else { c.text });
    p.circle_stroke(mark, 6.0, Stroke::new(1.4, if selected { c.accent } else { c.text_disabled }));
    if selected { p.circle_filled(mark, 3.4, c.accent); }
    let stroke = if selected || resp.has_focus() { Stroke::new(1.6, c.accent) } else { Stroke::new(1.0, c.border) };
    p.rect_stroke(rect, 8.0, stroke, egui::StrokeKind::Inside);
    resp.widget_info(|| egui::WidgetInfo::selected(egui::Role::RadioButton, ui.is_enabled(), selected, label));
    resp.on_hover_cursor(egui::CursorIcon::PointingHand).clicked() && !selected
}

pub fn theme_preview(p: &egui::Painter, r: Rect, c: &theme::Palette) {
    p.rect_filled(r, 5.0, c.bg);
    let x = r.left() + r.width() * 0.32;
    p.rect_filled(Rect::from_min_max(r.min, pos2(x, r.bottom())), 4.0, c.panel);
    p.vline(x, r.y_range(), Stroke::new(1.0, c.border));
    for i in 0..4 {
        let y = r.top() + 13.0 + 14.0 * i as f32;
        let bar = |start, w, color| { p.rect_filled(Rect::from_min_size(pos2(start, y - 2.0), vec2(w, 4.0)), 2.0, color); };
        bar(r.left() + 7.0, x - r.left() - 14.0, if i == 1 { c.accent } else { c.text_dim.gamma_multiply(0.3) });
        if i == 1 { p.rect_filled(Rect::from_min_max(pos2(x+1.0,y-7.0),pos2(r.right(),y+7.0)),0.0,c.row_selected); }
        p.circle_filled(pos2(x+12.0, y), 3.0, c.lanes[i]);
        bar(x + 22.0, (r.right() - x - 30.0) * [0.67, 0.95, 0.51, 0.78][i], c.text.gamma_multiply(0.56));
    }
}

fn graph_preview(p: &egui::Painter, r: Rect, classic: bool) {
    let c = theme::c();
    let a = theme::lane(0);
    let b = theme::lane(1);
    let x = r.left() + r.width() * 0.28;
    let y = r.center().y;
    p.rect_filled(r, 5.0, c.bg);
    p.vline(x, r.y_range(), Stroke::new(2.0, a));
    for dy in [-22.0, 22.0] {
        p.add(egui::Shape::line(crate::graph_view::elbow(pos2(x,y+dy), pos2(x+28.0,y)), Stroke::new(2.0, b)));
    }
    for (i, (dx, dy, color)) in [(0.0,-22.0,a),(28.0,0.0,b),(0.0,22.0,a)].into_iter().enumerate() {
        let node = pos2(x + dx, y + dy);
        let msg = x + 54.0;
        if classic {
            p.rect_filled(Rect::from_min_max(node-vec2(0.0,9.0),pos2(msg-10.0,node.y+9.0)),0.0,color.gamma_multiply(0.24));
        }
        if i != 2 {
            let tag = Rect::from_min_max(pos2(r.left()+9.0,node.y-6.0),pos2(x-17.0,node.y+6.0));
            p.rect_filled(tag, 3.0, color.gamma_multiply(if classic { 0.58 } else { 0.2 }));
            p.hline(tag.right()..=node.x-5.0, node.y, Stroke::new(1.0, color.gamma_multiply(0.6)));
        }
        p.circle_filled(node, if classic { 8.0 } else { 5.0 }, color);
        if classic {
            p.text(node, Align2::CENTER_CENTER, ["A","B","A"][i], theme::semibold(10.0), theme::lane_ink(color));
        } else if i != 1 {
            p.circle_filled(node, 2.4, c.bg);
        }
        let len = (r.right()-msg-14.0)*[0.95,0.68,0.81][i];
        p.rect_filled(Rect::from_min_size(pos2(msg,node.y-2.5),vec2(len,5.0)), 2.5, c.text_dim.gamma_multiply(0.42));
    }
}

pub fn heading(ui: &mut egui::Ui, text: &str) {
    ui.label(RichText::new(text).font(theme::semibold(16.0)).color(theme::c().text_strong));
    ui.add_space(3.0);
}

fn general_section(ui: &mut egui::Ui, config: &mut Config, out: &mut Vec<SettingsAction>) {
    title(ui, t("General"), t("Settings that apply to the whole app."));
    heading(ui, t("Graph"));
    ui.horizontal(|ui| {
        let width = (ui.available_width() - ui.spacing().item_spacing.x) * 0.5;
        for (classic,label) in [(true,t("Classic")), (false,t("New"))] {
            if option(ui, width, label, config.ui.classic_graph == classic, |p, r| graph_preview(p, r, classic)) {
                config.ui.classic_graph = classic;
                out.push(SettingsAction::Changed);
            }
        }
    });
    ui.add_space(14.0);
    heading(ui, t("Theme"));
    let current = config.theme.clone().unwrap_or_else(|| theme::BUILT_IN[0].0.to_owned());
    // Five themes: a single row if there is room, otherwise 3 + 2.
    let n = if ui.available_width() < 700.0 { 3 } else { theme::BUILT_IN.len() };
    for row in theme::BUILT_IN.chunks(n) {
        ui.horizontal(|ui| {
            let width = (ui.available_width() - (n-1) as f32 * ui.spacing().item_spacing.x) / n as f32;
            for &(name, palette) in row {
                if option(ui, width, t(name), current == name, |p,r| theme_preview(p, r, palette)) {
                    theme::set(ui.ctx(), *palette);
                    config.theme = Some(name.to_owned());
                    out.push(SettingsAction::Changed);
                }
            }
        });
    }
    ui.horizontal_wrapped(|ui| {
        let builtin = theme::BUILT_IN.iter().any(|(name, _)| *name == current);
        let label = if builtin { t("Custom themes") } else { current.as_str() };
        egui::ComboBox::from_id_salt("theme").width(240.0).truncate().selected_text(label).show_ui(ui, |ui| {
            let files = theme::names();
            if files.len() == theme::BUILT_IN.len() {
                ui.label(t("No custom themes found."));
            }
            for name in files.into_iter().skip(theme::BUILT_IN.len()) {
                if ui.selectable_label(name == current, &name).clicked() {
                    match theme::load(&name) {
                        Ok(p) => {
                            theme::set(ui.ctx(), p);
                            config.theme = Some(name);
                            out.push(SettingsAction::Changed);
                        }
                        Err(e) => out.push(SettingsAction::Failed(tf!("Couldn't load the '{name}' theme: {e}", name, e))),
                    }
                }
            }
        });
        if ui.button(format!("{}  {}", icons::FOLDER_OPEN, t("Themes folder"))).on_hover_text(t("Add your own theme as a .toml file here; see the README for the format.")).clicked() {
            out.push(SettingsAction::OpenThemesFolder);
        }
    });
    ui.add_space(14.0);
    card(ui, |ui| {
        ui.horizontal(|ui| {
            ui.label(RichText::new(t("Language")).font(theme::semibold(14.0)));
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let system = Lang::system();
                let label = |l: Option<Lang>| match l {
                    None => tf!("System ({lang})", lang = system.name()),
                    Some(l) => l.name().to_owned(),
                };
                egui::ComboBox::from_id_salt("language").width(240.0).selected_text(label(config.language)).show_ui(ui, |ui| {
                    for choice in std::iter::once(None).chain(Lang::ALL.map(Some)) {
                        if ui.selectable_label(config.language == choice, label(choice)).clicked() {
                            config.language = choice;
                            i18n::set(choice.unwrap_or(system));
                            out.push(SettingsAction::Changed);
                        }
                    }
                });
            });
        });
        ui.add_space(4.0);
        ui.separator();
        ui.add_space(4.0);
        ui.horizontal(|ui| {
            ui.label(RichText::new(t("Auto fetch")).font(theme::semibold(14.0)));
            ui.label(RichText::new(t("Fetches the open repo in the background.")).color(theme::c().text_dim));
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let label = |minutes: u32| match minutes {
                    0 => t("Off").to_owned(),
                    1 => t("Every minute").to_owned(),
                    n => tf!("Every {n} minutes", n),
                };
                egui::ComboBox::from_id_salt("auto_fetch").width(240.0).selected_text(label(config.auto_fetch_minutes)).show_ui(ui, |ui| {
                    for minutes in [0, 1, 5, 10, 15, 30, 60] {
                        if ui.selectable_value(&mut config.auto_fetch_minutes, minutes, label(minutes)).changed() {
                            out.push(SettingsAction::Changed);
                        }
                    }
                });
            });
        });
        ui.add_space(4.0);
        ui.separator();
        ui.add_space(4.0);
        graphics_setting(ui, config, out);
        ui.horizontal(|ui| {
            ui.label(RichText::new("GitCachalot").font(theme::semibold(14.0)));
            ui.label(RichText::new(theme::VERSION).color(theme::c().text_dim));
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui.button(t("Check for updates")).clicked() {
                    out.push(SettingsAction::CheckUpdates);
                }
            });
        });
    });
}

/// Everything keeps its place, whatever is chosen: what can't be used is only grayed out.
fn graphics_setting(ui: &mut egui::Ui, config: &mut Config, out: &mut Vec<SettingsAction>) {
    let running = graphics::running();
    if !running.software {
        return;
    }
    let choice = &mut config.graphics;
    let right = |ui: &mut egui::Ui, add: &mut dyn FnMut(&mut egui::Ui)| {
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| add(ui));
    };
    ui.horizontal(|ui| {
        ui.label(RichText::new(t("Hardware acceleration")).font(theme::semibold(14.0)));
        let about = if running.cards.is_empty() { t("No graphics card was found.") } else { t("Draws the window with a graphics card. Without it the processor does, which is slower.") };
        ui.label(RichText::new(about).color(theme::c().text_dim));
        right(ui, &mut |ui| {
            ui.add_enabled_ui(!running.cards.is_empty(), |ui| {
                // Without a card there is nothing to turn on.
                let mut on = choice.hardware && !running.cards.is_empty();
                if switch(ui, &mut on, t("Hardware acceleration")) {
                    choice.hardware = on;
                    out.push(SettingsAction::Changed);
                }
            });
        });
    });
    let name = |i: usize| {
        let (card, kind) = &running.cards[i];
        let kind = if *kind == Kind::Integrated { t("integrated") } else { t("dedicated") };
        // Two cards of the same model.
        let twin = running.cards[..i].iter().filter(|(c, _)| c.name == card.name).count();
        if twin == 0 { format!("{}  ·  {kind}", card.name) } else { format!("{} ({})  ·  {kind}", card.name, twin + 1) }
    };
    ui.horizontal(|ui| {
        ui.label(t("Hardware to use"));
        right(ui, &mut |ui| {
            let used = choice.used(&running.cards).cloned();
            ui.add_enabled_ui(used.is_some(), |ui| {
                let selected = running.cards.iter().position(|(c, _)| used.as_ref() == Some(c));
                let combo = egui::ComboBox::from_id_salt("graphics_card").width(360.0).truncate().selected_text(selected.map(name).unwrap_or_default());
                let combo = combo.show_ui(ui, |ui| {
                    for (i, (card, _)) in running.cards.iter().enumerate() {
                        if ui.selectable_label(selected == Some(i), name(i)).clicked() && selected != Some(i) {
                            choice.card = Some(card.clone());
                            out.push(SettingsAction::Changed);
                        }
                    }
                });
                let label = selected.map(name).unwrap_or_default();
                combo.response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::ComboBox, ui.is_enabled(), format!("{}: {label}", t("Hardware to use"))));
            });
        });
    });
    ui.horizontal(|ui| {
        ui.label(RichText::new(t("Changes apply after a restart.")).color(theme::c().text_dim));
        right(ui, &mut |ui| {
            let changed = choice.used(&running.cards) != running.choice.used(&running.cards);
            if ui.add_enabled(changed, egui::Button::new(t("Restart"))).clicked() {
                out.push(SettingsAction::Restart);
            }
        });
    });
    ui.add_space(4.0);
    ui.separator();
    ui.add_space(4.0);
}

/// An on/off switch. Returns whether it was clicked.
fn switch(ui: &mut egui::Ui, on: &mut bool, label: &str) -> bool {
    let (rect, mut resp) = ui.allocate_exact_size(vec2(40.0, 22.0), Sense::click());
    if resp.clicked() {
        *on = !*on;
        resp.mark_changed();
    }
    resp.widget_info(|| egui::WidgetInfo::selected(egui::Role::CheckBox, ui.is_enabled(), *on, label));
    let c = theme::c();
    let fill = if *on { c.accent } else { c.panel_hi };
    let stroke = Stroke::new(1.0, if resp.hovered() || resp.has_focus() || *on { c.accent } else { c.text_disabled });
    ui.painter().rect(rect, 11.0, fill, stroke, egui::StrokeKind::Inside);
    let x = if *on { rect.right() - 11.0 } else { rect.left() + 11.0 };
    ui.painter().circle_filled(pos2(x, rect.center().y), 7.0, if *on { egui::Color32::WHITE } else { c.text_dim });
    resp.on_hover_cursor(egui::CursorIcon::PointingHand).changed()
}

fn profile_section(ui: &mut egui::Ui, page: &mut SettingsPage, config: &mut Config, out: &mut Vec<SettingsAction>) {
    let p = &mut config.profiles[page.profile];
    title(ui, t("Profile"), t("This profile's name, commit identity and SSH key."));
    let mut changed = false;
    card(ui, |ui| {
        ui.horizontal(|ui| {
            let (rect, _) = ui.allocate_exact_size(vec2(38.0, 38.0), Sense::hover());
            let avatar = (!p.github_avatar.is_empty()).then_some(p.github_avatar.as_str());
            crate::avatar::paint(ui, rect, avatar, &p.name, theme::lane(page.profile));
            ui.add(egui::Label::new(RichText::new(&p.name).font(theme::semibold(18.0))).truncate());
        });
        ui.separator();
        let width = (ui.available_width() - 240.0).clamp(135.0,420.0);
        egui::Grid::new("profile_grid").num_columns(2).spacing(vec2(24.0, 13.0)).show(ui, |ui| {
            ui.label(t("Profile name"));
            changed |= ui.add(TextEdit::singleline(&mut p.name).margin(vec2(9.0, 7.0)).desired_width(width)).changed();
            ui.end_row();
            ui.label(t("Git user name"));
            changed |= ui.add(TextEdit::singleline(&mut p.git_name).hint_text(t("Full name")).margin(vec2(9.0, 7.0)).desired_width(width)).changed();
            ui.end_row();
            ui.label(t("Git email"));
            ui.horizontal(|ui| {
                changed |= ui.add(TextEdit::singleline(&mut p.git_email).hint_text("name@example.com").margin(vec2(9.0, 7.0)).desired_width(width)).changed();
                if !p.github_emails.is_empty() {
                    ui.menu_button(RichText::new(format!("{} GitHub", icons::GITHUB_LOGO)), |ui| {
                        for e in &p.github_emails {
                            if ui.selectable_label(*e == p.git_email, e).clicked() {
                                p.git_email = e.clone();
                                changed = true;
                                ui.close();
                            }
                        }
                    });
                }
            });
            ui.end_row();
            ui.label(t("SSH key"));
            ui.horizontal(|ui| {
                changed |= ui.add(TextEdit::singleline(&mut p.ssh_key).hint_text(t("empty: system ssh settings")).margin(vec2(9.0, 7.0)).desired_width(width)).changed();
                if ui.button(t("Choose…")).clicked()
                    && let Some(f) = crate::system::pick_file(t("SSH private key"), &crate::system::home_dir().unwrap_or_default().join(".ssh"))
                {
                    p.ssh_key = f.to_string_lossy().into_owned();
                    changed = true;
                }
            });
            ui.end_row();
        });
    });
    ui.add_space(12.0);
    identity_note(ui, p);
    if changed {
        out.push(SettingsAction::Changed);
    }
}

/// Which identity commits are made with, and whether it matches the GitHub account.
fn identity_note(ui: &mut egui::Ui, p: &crate::profile::Profile) {
    let (name, email) = (p.git_name.trim(), p.git_email.trim());
    if name.is_empty() || email.is_empty() {
        ui.label(RichText::new(format!("{}  {}", icons::INFO, t("Name or email is empty: commits use the identity from git's global config."))).color(theme::c().text_dim));
        return;
    }
    ui.label(RichText::new(format!("{}  {}", icons::GIT_COMMIT, tf!("Commits in this profile are made as {name} <{email}>.", name, email))).color(theme::c().text));
    if !p.github_user.is_empty() && !github::email_matches(email, &p.github_user, &p.github_emails) {
        ui.label(
            RichText::new(format!(
                "{}  {}",
                icons::WARNING,
                tf!("This email is not on the connected GitHub account (@{user}); GitHub won't link these commits to it.", user = p.github_user)
            ))
            .color(theme::c().yellow),
        );
    }
}

fn profiles_section(ui: &mut egui::Ui, page: &mut SettingsPage, config: &mut Config, out: &mut Vec<SettingsAction>) {
    title(ui, t("Profiles"), t("Each profile has its own open tabs, recent repos, commit identity and GitHub account."));
    let count = config.profiles.len();
    for (i, p) in config.profiles.iter().enumerate() {
        card(ui, |ui| {
            ui.horizontal(|ui| {
                let (rect, _) = ui.allocate_exact_size(vec2(40.0, 40.0), Sense::hover());
                let avatar = (!p.github_avatar.is_empty()).then_some(p.github_avatar.as_str());
                crate::avatar::paint(ui, rect, avatar, &p.name, theme::lane(i));
                ui.add_space(6.0);
                ui.vertical(|ui| {
                    ui.set_width((ui.available_width() - 255.0).max(100.0));
                    ui.horizontal(|ui| {
                        ui.add(egui::Label::new(RichText::new(&p.name).font(theme::semibold(16.0)).color(theme::c().text_strong)).truncate());
                        if i == config.active {
                            ui.label(RichText::new(t("active")).small().color(theme::c().green));
                        }
                    });
                    let ident = if p.git_email.is_empty() { t("no identity set").to_owned() } else { format!("{} <{}>", p.git_name, p.git_email) };
                    let gh = if p.github_user.is_empty() { t("GitHub not connected").to_owned() } else { format!("@{}", p.github_user) };
                    ui.label(RichText::new(format!("{ident}  ·  {gh}")).color(theme::c().text_dim));
                });
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if page.confirm_delete == Some(i) { return; }
                    if count > 1 && i != config.active {
                        let trash = ui.button(RichText::new(icons::TRASH).color(theme::c().red)).on_hover_text(t("Delete profile"));
                        crate::rows::name(&trash, t("Delete profile"));
                        if trash.clicked() {
                            page.confirm_delete = Some(i);
                        }
                        if ui.button(t("Make active")).clicked() {
                            out.push(SettingsAction::Activate(i));
                        }
                    }
                    if ui.button(t("Edit")).clicked() {
                        page.profile = i;
                        page.clear_credentials();
                        page.section = Section::Profile;
                    }
                });
            });
            if page.confirm_delete == Some(i) {
                ui.separator();
                ui.label(RichText::new(t("Delete the profile, its token and the workspaces that belong only to it?")).color(theme::c().text));
                ui.horizontal(|ui| {
                    if ui.button(t("Cancel")).clicked() {
                        page.confirm_delete = None;
                    }
                    if ui.button(RichText::new(t("Yes, delete")).color(theme::c().red)).clicked() {
                        out.push(SettingsAction::DeleteProfile(i));
                        page.confirm_delete = None;
                    }
                });
            }
        });
        ui.add_space(8.0);
    }
    if ui.button(format!("{}  {}", icons::PLUS, t("New profile"))).clicked() {
        out.push(SettingsAction::AddProfile);
    }
}

const TOKEN_URL: &str = "https://github.com/settings/tokens/new?scopes=repo,read:org,user:email&description=GitCachalot";

fn bitbucket_scopes(ui: &mut egui::Ui, out: &mut Vec<SettingsAction>) {
    ui.horizontal_wrapped(|ui| {
        if ui.link(format!("{} {}", t("Create API token with scopes"), icons::ARROW_SQUARE_OUT)).clicked() {
            out.push(SettingsAction::OpenUrl("https://id.atlassian.com/manage-profile/security/api-tokens".into()));
        }
        ui.label(t("Select Bitbucket and choose the scopes you need."));
    });
    egui::Grid::new("bitbucket_scopes").spacing(vec2(16.0, 4.0)).show(ui, |ui| {
        for (scope, purpose) in [
            ("read:user:bitbucket", t("Verify account (required)")),
            ("read:repository:bitbucket", t("Clone and pull over HTTPS")),
            ("read:workspace:bitbucket", t("Choose the repo to clone from a list")),
            ("write:repository:bitbucket", t("Push over HTTPS")),
            ("read:pullrequest:bitbucket", t("List pull requests")),
            ("write:pullrequest:bitbucket", t("Create pull requests")),
        ] {
            ui.monospace(scope);
            ui.label(RichText::new(purpose).color(theme::c().text_dim));
            theme::copy_button(ui, scope, t("Copy scope"));
            ui.end_row();
        }
    });
}

fn browser_login(ui: &mut egui::Ui, page: &mut SettingsPage, host: Host, id: &str, out: &mut Vec<SettingsAction>) {
    if page.browser.as_ref().is_some_and(|(active, _)| *active == host) {
        ui.horizontal_wrapped(|ui| {
            ui.spinner();
            ui.label(t("Waiting for approval in your browser…"));
            if ui.button(t("Cancel")).clicked() {
                page.browser = None;
            }
        });
        return;
    }
    let label = match host {
        Host::GitHub => t("Sign in with GitHub"),
        Host::Bitbucket => t("Sign in with Bitbucket"),
    };
    let ready = page.browser.is_none() && !page.connecting && !page.bb_connecting;
    let button = egui::Button::new(RichText::new(format!("{label}   {}", icons::ARROW_SQUARE_OUT)).color(theme::c().bg))
        .fill(theme::c().accent).min_size(vec2(200.0, 32.0));
    if ui.add_enabled(ready, button).clicked() {
        page.clear_credentials();
        let attempt = Arc::new(());
        out.push(SettingsAction::Browser { host, id: id.to_owned(), session: Arc::downgrade(&attempt) });
        page.browser = Some((host, attempt));
    }
}

fn integrations_section(ui: &mut egui::Ui, page: &mut SettingsPage, config: &mut Config, has_token: bool, out: &mut Vec<SettingsAction>) {
    let p = &config.profiles[page.profile];
    title(ui, t("Integrations"), &tf!("Accounts connected to the '{name}' profile. Each profile uses its own account, so work and personal accounts never mix.", name = p.name));
    if let Some(reason) = &page.reason {
        crate::dialog::warning(ui, reason);
        ui.add_space(6.0);
    }
    if let Some(error) = &page.oauth_error {
        ui.label(RichText::new(error).color(theme::c().red));
    }
    card(ui, |ui| {
        heading(ui, &format!("{}  Bitbucket Cloud", icons::CLOUD));
        ui.separator();
        if p.has_bitbucket() {
            ui.horizontal_wrapped(|ui| {
                ui.label(RichText::new(format!("{}  {}", icons::CHECK_CIRCLE, p.bitbucket_name)).color(theme::c().green));
                ui.label(RichText::new(if p.bitbucket_email.is_empty() { "OAuth" } else { &p.bitbucket_email }).color(theme::c().text_dim));
                if ui.button(t("Disconnect")).clicked() {
                    out.push(SettingsAction::DisconnectBitbucket(p.id.clone()));
                }
            });
            if !p.bitbucket_email.is_empty() {
                browser_login(ui, page, Host::Bitbucket, &p.id, out);
                ui.collapsing(t("Bitbucket token scopes"), |ui| bitbucket_scopes(ui, out));
            }
            return;
        }
        browser_login(ui, page, Host::Bitbucket, &p.id, out);
        if page.browser.is_some() { return; }
        ui.collapsing(t("Use a Bitbucket API token"), |ui| {
            bitbucket_scopes(ui, out);
            ui.separator();
            ui.label(t("Atlassian account email"));
            ui.add(TextEdit::singleline(&mut page.bb_email).hint_text("name@example.com").desired_width(360.0));
            ui.label(t("Bitbucket API token"));
            ui.horizontal_wrapped(|ui| {
                let field = ui.add(TextEdit::singleline(&mut page.bb_token).password(true).desired_width(360.0));
                let email = page.bb_email.trim();
                let ok = !page.bb_connecting && email.contains('@') && !email.contains(':') && !page.bb_token.trim().is_empty();
                if ui.add_enabled(ok, egui::Button::new(t("Connect to Bitbucket"))).clicked()
                    || (ok && field.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter))) {
                    page.bb_error = None;
                    page.bb_connecting = true;
                    out.push(SettingsAction::ConnectBitbucket {
                        id: p.id.clone(), email: email.to_owned(), token: page.bb_token.trim().to_owned(),
                    });
                    page.bb_token.clear();
                }
                if page.bb_connecting { ui.spinner(); }
            });
            if let Some(error) = &page.bb_error {
                ui.label(RichText::new(error).color(theme::c().red));
            }
        });
    });
    ui.add_space(10.0);
    card(ui, |ui| {
        heading(ui, &format!("{}  GitHub", icons::GITHUB_LOGO));
        ui.separator();
        if has_token && !p.github_user.is_empty() {
            ui.horizontal(|ui| {
                let (rect, _) = ui.allocate_exact_size(vec2(48.0, 48.0), Sense::hover());
                let avatar = (!p.github_avatar.is_empty()).then_some(p.github_avatar.as_str());
                crate::avatar::paint(ui, rect, avatar, &p.github_name, theme::c().accent);
                ui.add_space(8.0);
                ui.vertical(|ui| {
                    ui.set_width((ui.available_width() - 340.0).max(110.0));
                    ui.add(egui::Label::new(RichText::new(&p.github_name).font(theme::semibold(16.0)).color(theme::c().text_strong)).truncate());
                    let method = if p.github_oauth { " · OAuth" } else { "" };
                    ui.label(RichText::new(format!("@{}{method}", p.github_user)).color(theme::c().text_dim));
                });
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui.add_enabled(!page.connecting, egui::Button::new(t("Disconnect"))).clicked() {
                        out.push(SettingsAction::Disconnect(p.id.clone()));
                    }
                    if ui.add_enabled(!page.connecting && page.browser.is_none(), egui::Button::new(t("Refresh"))).on_hover_text(t("Fetch account info and emails again")).clicked() {
                        page.connecting = true;
                        out.push(SettingsAction::Connect { profile_id: p.id.clone(), token: None });
                    }
                    if page.connecting {
                        ui.spinner();
                    }
                    ui.label(RichText::new(format!("{} {}", icons::CHECK_CIRCLE, t("Connected"))).color(theme::c().green));
                });
            });
            if !p.github_emails.is_empty() {
                ui.add_space(8.0);
                ui.label(RichText::new(format!("{}: {}", t("Emails"), p.github_emails.join(", "))).small().color(theme::c().text_dim));
            }
            if !p.github_oauth { browser_login(ui, page, Host::GitHub, &p.id, out); }
            return;
        }
        if has_token {
            ui.horizontal_wrapped(|ui| {
                ui.label(RichText::new(format!("{} {}", icons::PROHIBIT, t("Not connected"))).color(theme::c().red));
                ui.label(RichText::new(t("· a token is saved but the account info hasn't been fetched")).color(theme::c().text_dim));
                if ui.add_enabled(!page.connecting && page.browser.is_none(), egui::Button::new(t("Verify"))).clicked() {
                    page.connecting = true;
                    out.push(SettingsAction::Connect { profile_id: p.id.clone(), token: None });
                }
            });
        }
        browser_login(ui, page, Host::GitHub, &p.id, out);
        if page.browser.is_some() { return; }
        ui.collapsing(t("Use a GitHub personal access token"), |ui| {
            ui.label(t("Personal access token"));
            ui.horizontal(|ui| {
                let r = ui.add(TextEdit::singleline(&mut page.token).password(true).hint_text(t("ghp_… or github_pat_…")).desired_width(360.0));
                let ok = !page.token.trim().is_empty() && !page.connecting;
                if ui.add_enabled(ok, egui::Button::new(format!("{}  {}", icons::GITHUB_LOGO, t("Connect to GitHub")))).clicked()
                    || (ok && r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)))
                {
                    page.connecting = true;
                    out.push(SettingsAction::Connect { profile_id: p.id.clone(), token: Some(page.token.trim().to_owned()) });
                }
                if page.connecting {
                    ui.spinner();
                }
            });
            ui.add_space(6.0);
            ui.horizontal(|ui| {
                if ui.link(format!("{} {}", t("Create token"), icons::ARROW_SQUARE_OUT)).clicked() {
                    out.push(SettingsAction::OpenUrl(TOKEN_URL.into()));
                }
                ui.label(RichText::new(t("(scopes: repo, read:org, user:email — sign in with this profile's GitHub account)")).small().color(theme::c().text_dim));
            });
        });
    });
    ui.add_space(10.0);
    ui.label(RichText::new(tf!("Browser sign-in and renewal use gitcachalot.emrekesler.com.tr. Tokens are stored in {store}.", store = KEYSTORE)).small().color(theme::c().text_dim));
    ui.add_space(10.0);
    identity_note(ui, p);
}
