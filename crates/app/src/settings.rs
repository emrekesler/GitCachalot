//! Ayarlar ekranı: sekme içeriğinin yerine açılır (GitKraken'deki Preferences gibi).
//! Solda "Ayarlardan çık", düzenlenen profil ve bölümler; sağda bölümün içeriği.
//! Alanlar doğrudan `Config`'e yazılır, her değişiklikte kaydedilir.

use eframe::egui::{self, vec2, Frame, Margin, RichText, Sense, TextEdit};

use crate::github;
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
    /// Düzenlenen profilin indeksi (aktif profil olmak zorunda değil).
    pub profile: usize,
    /// GitHub'a bağlanırken girilen token.
    pub token: String,
    pub connecting: bool,
    /// Silme onayı bekleyen profil.
    pub confirm_delete: Option<usize>,
}

impl SettingsPage {
    pub fn new(profile: usize, section: Section) -> Self {
        Self { section, profile, token: String::new(), connecting: false, confirm_delete: None }
    }
}

pub enum SettingsAction {
    Exit,
    /// Config değişti, kaydedilmeli.
    Changed,
    /// Token'ı doğrula; geçerliyse profile bağla. `None`: anahtar deposundaki token'ı doğrula.
    Connect { profile_id: String, token: Option<String> },
    Disconnect(String),
    AddProfile,
    DeleteProfile(usize),
    Activate(usize),
    OpenUrl(String),
    CheckUpdates,
    OpenThemesFolder,
    /// Kullanıcıya hata olarak gösterilecek mesaj.
    Failed(String),
}

/// `has_token`: düzenlenen profilin anahtar deposunda token'ı var mı.
pub fn show(ui: &mut egui::Ui, page: &mut SettingsPage, config: &mut Config, has_token: bool) -> Vec<SettingsAction> {
    let mut out = Vec::new();
    page.profile = page.profile.min(config.profiles.len() - 1);
    egui::Panel::left("settings_nav")
        .resizable(false)
        .default_size(280.0)
        .size_range(280.0..=280.0)
        .frame(Frame::NONE.fill(theme::c().panel).inner_margin(Margin { left: 10, right: 10, top: 14, bottom: 10 }))
        .show(ui, |ui| nav(ui, page, config, &mut out));
    egui::CentralPanel::default().frame(Frame::NONE.fill(theme::c().bg).inner_margin(Margin::symmetric(28, 20))).show(ui, |ui| {
        egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
            ui.set_max_width(760.0);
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
    let exit = egui::Button::new(RichText::new(format!("{}  {}", icons::SIGN_OUT, t("Exit settings"))).size(17.0)).frame(false);
    if ui.add(exit).on_hover_cursor(egui::CursorIcon::PointingHand).clicked() {
        out.push(SettingsAction::Exit);
    }
    ui.add_space(16.0);
    ui.label(RichText::new(t("Editing profile")).color(theme::c().text_dim));
    ui.add_space(4.0);
    let current = &config.profiles[page.profile];
    let active = |i: usize| if i == config.active { format!("  ({})", t("active")) } else { String::new() };
    egui::ComboBox::from_id_salt("settings_profile")
        .width(ui.available_width())
        .selected_text(RichText::new(format!("{}  {}{}", icons::USER_CIRCLE, current.name, active(page.profile))).size(15.0))
        .show_ui(ui, |ui| {
            for (i, p) in config.profiles.iter().enumerate() {
                if ui.selectable_label(i == page.profile, format!("{}{}", p.name, active(i))).clicked() {
                    page.profile = i;
                    page.token.clear();
                }
            }
        });
    ui.add_space(20.0);
    ui.label(RichText::new(t("Settings")).color(theme::c().text_dim));
    ui.add_space(4.0);
    for s in Section::ALL {
        let (icon, label) = s.label();
        if nav_item(ui, icon, label, page.section == s) {
            page.section = s;
        }
    }
}

fn nav_item(ui: &mut egui::Ui, icon: &str, label: &str, selected: bool) -> bool {
    let (rect, resp) = ui.allocate_exact_size(vec2(ui.available_width(), 44.0), Sense::click());
    let p = ui.painter();
    if selected {
        p.rect_filled(rect, 3.0, theme::c().row_selected);
    } else if resp.hovered() {
        p.rect_filled(rect, 3.0, theme::c().panel_hi);
    }
    let color = if selected { theme::c().selected_text } else { theme::c().text };
    p.text(rect.left_center() + vec2(22.0, 0.0), egui::Align2::CENTER_CENTER, icon, egui::FontId::proportional(19.0), color);
    p.text(rect.left_center() + vec2(48.0, 0.0), egui::Align2::LEFT_CENTER, label, egui::FontId::proportional(16.0), color);
    resp.on_hover_cursor(egui::CursorIcon::PointingHand).clicked()
}

fn title(ui: &mut egui::Ui, text: &str, sub: &str) {
    ui.label(RichText::new(text).font(theme::semibold(22.0)).color(theme::c().text_strong));
    ui.add_space(2.0);
    ui.label(RichText::new(sub).color(theme::c().text_dim));
    ui.add_space(14.0);
}

fn card(ui: &mut egui::Ui, add: impl FnOnce(&mut egui::Ui)) {
    Frame::NONE
        .fill(theme::c().panel)
        .stroke(egui::Stroke::new(1.0, theme::c().border))
        .corner_radius(4)
        .inner_margin(Margin::same(16))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            add(ui);
        });
}

fn general_section(ui: &mut egui::Ui, config: &mut Config, out: &mut Vec<SettingsAction>) {
    title(ui, t("General"), t("Settings that apply to the whole app."));
    card(ui, |ui| {
        egui::Grid::new("general_grid").num_columns(2).spacing(vec2(14.0, 10.0)).show(ui, |ui| {
            ui.label(t("Version"));
            ui.horizontal(|ui| {
                ui.label(RichText::new(theme::VERSION).color(theme::BRAND));
                if ui.button(t("Check for updates")).clicked() {
                    out.push(SettingsAction::CheckUpdates);
                }
            });
            ui.end_row();
            ui.label(t("Language"));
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
            ui.end_row();
            ui.label(t("Theme"));
            ui.horizontal(|ui| {
                let current = config.theme.clone().unwrap_or_else(|| theme::BUILT_IN[0].0.to_owned());
                // Yerleşik adlar çevrilir; dosya temaları olduğu gibi.
                let label = |n: &str| if theme::BUILT_IN.iter().any(|(b, _)| *b == n) { t(n).to_owned() } else { n.to_owned() };
                egui::ComboBox::from_id_salt("theme").width(240.0).selected_text(label(&current)).show_ui(ui, |ui| {
                    for name in theme::names() {
                        if ui.selectable_label(name == current, label(&name)).clicked() {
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
                if ui.button(t("Themes folder")).on_hover_text(t("Add your own theme as a .toml file here; see the README for the format.")).clicked() {
                    out.push(SettingsAction::OpenThemesFolder);
                }
            });
            ui.end_row();
        });
    });
}

fn profile_section(ui: &mut egui::Ui, page: &mut SettingsPage, config: &mut Config, out: &mut Vec<SettingsAction>) {
    let p = &mut config.profiles[page.profile];
    title(ui, t("Profile"), t("This profile's name, commit identity and SSH key."));
    let mut changed = false;
    card(ui, |ui| {
        egui::Grid::new("profile_grid").num_columns(2).spacing(vec2(14.0, 10.0)).show(ui, |ui| {
            ui.label(t("Profile name"));
            changed |= ui.add(TextEdit::singleline(&mut p.name).desired_width(340.0)).changed();
            ui.end_row();
            ui.label(t("Git user name"));
            changed |= ui.add(TextEdit::singleline(&mut p.git_name).hint_text(t("Full name")).desired_width(340.0)).changed();
            ui.end_row();
            ui.label(t("Git email"));
            ui.horizontal(|ui| {
                changed |= ui.add(TextEdit::singleline(&mut p.git_email).hint_text("name@example.com").desired_width(340.0)).changed();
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
                changed |= ui.add(TextEdit::singleline(&mut p.ssh_key).hint_text(t("empty: system ssh settings")).desired_width(340.0)).changed();
                if ui.button(t("Choose…")).clicked()
                    && let Some(f) = rfd::FileDialog::new().set_title(t("SSH private key")).set_directory(dirs::home_dir().unwrap_or_default().join(".ssh")).pick_file()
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

/// Commit'lerin hangi kimlikle atılacağı ve GitHub hesabıyla eşleşip eşleşmediği.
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
                    ui.horizontal(|ui| {
                        ui.label(RichText::new(&p.name).font(theme::semibold(16.0)).color(theme::c().text_strong));
                        if i == config.active {
                            ui.label(RichText::new(t("active")).small().color(theme::c().green));
                        }
                    });
                    let ident = if p.git_email.is_empty() { t("no identity set").to_owned() } else { format!("{} <{}>", p.git_name, p.git_email) };
                    let gh = if p.github_user.is_empty() { t("GitHub not connected").to_owned() } else { format!("@{}", p.github_user) };
                    ui.label(RichText::new(format!("{ident}  ·  {gh}")).color(theme::c().text_dim));
                });
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if page.confirm_delete == Some(i) {
                        if ui.button(t("Cancel")).clicked() {
                            page.confirm_delete = None;
                        }
                        if ui.button(RichText::new(t("Yes, delete")).color(theme::c().red)).clicked() {
                            out.push(SettingsAction::DeleteProfile(i));
                            page.confirm_delete = None;
                        }
                        ui.label(RichText::new(t("Delete the profile, its token and the workspaces that belong only to it?")).color(theme::c().yellow));
                        return;
                    }
                    if count > 1 && i != config.active {
                        if ui.button(RichText::new(icons::TRASH).color(theme::c().red)).on_hover_text(t("Delete profile")).clicked() {
                            page.confirm_delete = Some(i);
                        }
                        if ui.button(t("Make active")).clicked() {
                            out.push(SettingsAction::Activate(i));
                        }
                    }
                    if ui.button(t("Edit")).clicked() {
                        page.profile = i;
                        page.section = Section::Profile;
                    }
                });
            });
        });
        ui.add_space(8.0);
    }
    if ui.button(format!("{}  {}", icons::PLUS, t("New profile"))).clicked() {
        out.push(SettingsAction::AddProfile);
    }
}

const TOKEN_URL: &str = "https://github.com/settings/tokens/new?scopes=repo,read:org,user:email&description=GitCachalot";

fn integrations_section(ui: &mut egui::Ui, page: &mut SettingsPage, config: &mut Config, has_token: bool, out: &mut Vec<SettingsAction>) {
    let p = &config.profiles[page.profile];
    title(ui, t("Integrations"), &tf!("Accounts connected to the '{name}' profile. Each profile uses its own account, so work and personal accounts never mix.", name = p.name));
    ui.label(RichText::new(format!("{}  GitHub", icons::GITHUB_LOGO)).font(theme::semibold(18.0)).color(theme::c().text_strong));
    ui.add_space(8.0);
    card(ui, |ui| {
        if has_token && !p.github_user.is_empty() {
            ui.horizontal(|ui| {
                let (rect, _) = ui.allocate_exact_size(vec2(48.0, 48.0), Sense::hover());
                let avatar = (!p.github_avatar.is_empty()).then_some(p.github_avatar.as_str());
                crate::avatar::paint(ui, rect, avatar, &p.github_name, theme::c().accent);
                ui.add_space(8.0);
                ui.vertical(|ui| {
                    ui.label(RichText::new(&p.github_name).font(theme::semibold(16.0)).color(theme::c().text_strong));
                    ui.label(RichText::new(format!("@{}", p.github_user)).color(theme::c().text_dim));
                });
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui.button(t("Disconnect")).clicked() {
                        out.push(SettingsAction::Disconnect(p.id.clone()));
                    }
                    if ui.add_enabled(!page.connecting, egui::Button::new(t("Refresh"))).on_hover_text(t("Fetch account info and emails again")).clicked() {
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
            return;
        }
        ui.horizontal(|ui| {
            ui.label(RichText::new(format!("{} {}", icons::PROHIBIT, t("Not connected"))).color(theme::c().red));
            if has_token {
                ui.label(RichText::new(t("· a token is saved but the account info hasn't been fetched")).color(theme::c().text_dim));
                if ui.add_enabled(!page.connecting, egui::Button::new(t("Verify"))).clicked() {
                    page.connecting = true;
                    out.push(SettingsAction::Connect { profile_id: p.id.clone(), token: None });
                }
            }
        });
        ui.add_space(10.0);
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
    ui.add_space(10.0);
    ui.label(RichText::new(tf!("The token is stored in {store}; it's used for HTTPS push/pull, pull requests and avatars.", store = KEYSTORE)).small().color(theme::c().text_dim));
    ui.add_space(10.0);
    identity_note(ui, p);
}
