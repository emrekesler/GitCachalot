//! Giriş sayfası (New Tab), ortadan ikiye bölünmüş: solda Repositories (Open / Clone / Create ve
//! aranabilir "Recent"), sağda Workspaces (klasör altındaki repolar, açılır-kapanır gruplar).

use std::path::{Path, PathBuf};

use eframe::egui::{self, pos2, vec2, Color32, CursorIcon, Key, Rect, RichText, Sense, TextEdit};

use crate::i18n::t;
use crate::profile::Workspace;
use crate::tf;
use crate::theme::{self, icons};
use crate::workspace::RepoInfo;

/// Tam logo (`logo/LogoFull.svg`, en-boy 12706×3426).
const LOGO_H: f32 = 40.0;
const WS_PURPLE: Color32 = Color32::from_rgb(200, 40, 190);

pub enum StartAction {
    Open(PathBuf),
    Browse,
    Clone,
    Create,
    Forget(PathBuf),
    ImportGitKraken,
    NewWorkspace,
    EditWorkspace(usize),
    RemoveWorkspace(usize),
    ToggleWorkspace(usize),
    RescanWorkspace(usize),
    RevealFolder(PathBuf),
}

/// Görünen bir workspace: `index` config'deki sırası; `repos` taranıyorsa `None`.
pub struct WsView<'a> {
    pub index: usize,
    pub ws: &'a Workspace,
    pub repos: Option<&'a [RepoInfo]>,
    /// "Tüm profiller" ya da profilin adı.
    pub scope: String,
}

pub struct StartCtx<'a> {
    pub recent: &'a [PathBuf],
    pub workspaces: Vec<WsView<'a>>,
    pub open_tabs: &'a [PathBuf],
    pub gitkraken_found: bool,
}

pub fn show(ui: &mut egui::Ui, cx: &StartCtx, search: &mut String, focus: &mut bool) -> Option<StartAction> {
    let mut action = None;
    let full = ui.available_rect_before_wrap();
    let mid = full.center().x.round();
    ui.painter().vline(mid, full.y_range(), egui::Stroke::new(1.0, theme::c().border));
    let left = Rect::from_min_max(full.min, pos2(mid, full.max.y)).shrink2(vec2(28.0, 22.0));
    let right = Rect::from_min_max(pos2(mid, full.min.y), full.max).shrink2(vec2(28.0, 22.0));
    ui.scope_builder(egui::UiBuilder::new().max_rect(left), |ui| {
        if let Some(a) = repositories(ui, cx, search, focus) {
            action = Some(a);
        }
    });
    ui.scope_builder(egui::UiBuilder::new().max_rect(right), |ui| {
        if let Some(a) = workspaces(ui, cx, &search.to_lowercase()) {
            action = Some(a);
        }
    });
    action
}

fn section_title(ui: &mut egui::Ui, icon: &str, title: &str, color: Color32) {
    ui.label(RichText::new(format!("{icon}  {title}")).font(theme::semibold(20.0)).color(theme::c().text_strong));
    ui.add_space(6.0);
    let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 4.0), Sense::hover());
    ui.painter().rect_filled(r, 2.0, color);
    ui.add_space(10.0);
}

fn repositories(ui: &mut egui::Ui, cx: &StartCtx, search: &mut String, focus: &mut bool) -> Option<StartAction> {
    let mut action = None;
    let logo = egui::Image::new(egui::include_image!("../../../logo/LogoFull.svg"));
    ui.add(logo.fit_to_exact_size(vec2(LOGO_H * 12706.0 / 3426.0, LOGO_H)));
    ui.add_space(22.0);
    section_title(ui, icons::GIT_BRANCH, t("Repositories"), theme::c().accent);
    ui.horizontal_wrapped(|ui| {
        for (icon, label, a) in [
            (icons::FOLDER_OPEN, t("Open"), StartAction::Browse),
            (icons::CLOUD_ARROW_DOWN, t("Clone"), StartAction::Clone),
            (icons::PLUS_SQUARE, t("Create"), StartAction::Create),
        ] {
            let btn = egui::Button::new(RichText::new(format!("{icon}  {label}")).size(14.0)).fill(theme::c().header).min_size(vec2(0.0, 34.0));
            if ui.add(btn).clicked() {
                action = Some(a);
            }
        }
        if cx.gitkraken_found {
            ui.add_space(8.0);
            let btn = egui::Button::new(RichText::new(format!("⇩  {}", t("Import from GitKraken"))).size(13.0)).frame(false);
            if ui.add(btn).on_hover_text(t("Bring over open tabs, recent repos and git identity")).clicked() {
                action = Some(StartAction::ImportGitKraken);
            }
        }
    });
    ui.add_space(10.0);

    let r = ui.add(
        TextEdit::singleline(search)
            .hint_text(format!("{}  {}", icons::MAGNIFYING_GLASS, tf!("Search repos ({shortcut})", shortcut = theme::FIND_SHORTCUT)))
            .desired_width(f32::INFINITY)
            .margin(vec2(8.0, 6.0)),
    );
    if std::mem::take(focus) {
        r.request_focus();
    }
    let q = search.to_lowercase();
    let matches: Vec<&PathBuf> = cx.recent.iter().filter(|p| q.is_empty() || p.to_string_lossy().to_lowercase().contains(&q)).collect();
    if r.lost_focus()
        && ui.input(|i| i.key_pressed(Key::Enter))
        && let Some(p) = matches.first()
    {
        action = Some(StartAction::Open((*p).clone()));
    }

    ui.add_space(14.0);
    ui.label(RichText::new(t("Recent")).color(theme::c().text_dim));
    if cx.recent.is_empty() {
        ui.label(RichText::new(t("No repos opened yet.")).color(theme::c().text_dim));
    }
    egui::ScrollArea::vertical().id_salt("recent").auto_shrink([false, false]).show(ui, |ui| {
        ui.spacing_mut().item_spacing.y = 2.0;
        for p in matches {
            if let Some(a) = recent_row(ui, p) {
                action = Some(a);
            }
        }
    });
    action
}

fn recent_row(ui: &mut egui::Ui, path: &Path) -> Option<StartAction> {
    let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let exists = path.exists();
    let mut action = None;
    ui.horizontal(|ui| {
        let color = if exists { theme::c().accent } else { theme::c().text_dim };
        let r = ui
            .add(egui::Label::new(RichText::new(name).color(color).strong()).sense(Sense::click()))
            .on_hover_cursor(CursorIcon::PointingHand);
        let path_text = RichText::new(path.to_string_lossy()).color(theme::c().text_dim);
        ui.add(egui::Label::new(if exists { path_text } else { path_text.strikethrough() }).truncate());
        if r.clicked() && exists {
            action = Some(StartAction::Open(path.to_path_buf()));
        }
        r.context_menu(|ui| {
            if ui.button(t("Remove from list")).clicked() {
                action = Some(StartAction::Forget(path.to_path_buf()));
                ui.close();
            }
        });
    });
    action
}

fn workspaces(ui: &mut egui::Ui, cx: &StartCtx, q: &str) -> Option<StartAction> {
    let mut action = None;
    // Logo yüksekliği kadar boşluk: iki taraftaki başlıklar aynı hizada.
    ui.add_space(LOGO_H + 22.0);
    section_title(ui, icons::STACK, t("Workspaces"), WS_PURPLE);
    let btn = egui::Button::new(RichText::new(format!("{}  {}", icons::PLUS_SQUARE, t("New workspace"))).size(14.0)).fill(theme::c().header).min_size(vec2(0.0, 34.0));
    if ui.add(btn).on_hover_text(t("Pick a folder; the repos inside it are listed automatically")).clicked() {
        action = Some(StartAction::NewWorkspace);
    }
    ui.add_space(12.0);
    if cx.workspaces.is_empty() {
        ui.label(RichText::new(t("Add the folder that holds your repos as a workspace; the repos inside it are listed here.")).color(theme::c().text_dim));
        return action;
    }
    egui::ScrollArea::vertical().id_salt("workspaces").auto_shrink([false, false]).show(ui, |ui| {
        ui.spacing_mut().item_spacing.y = 0.0;
        for w in &cx.workspaces {
            let repos: Vec<&RepoInfo> = w
                .repos
                .unwrap_or_default()
                .iter()
                .filter(|r| q.is_empty() || r.name.to_lowercase().contains(q) || r.branch.as_deref().is_some_and(|b| b.to_lowercase().contains(q)))
                .collect();
            if !q.is_empty() && repos.is_empty() {
                continue;
            }
            if let Some(a) = ws_header(ui, w, repos.len()) {
                action = Some(a);
            }
            // Arama sırasında kapalı gruplar da açılır.
            if w.ws.collapsed && q.is_empty() {
                continue;
            }
            match w.repos {
                None => {
                    ui.horizontal(|ui| {
                        ui.add_space(40.0);
                        ui.spinner();
                        ui.label(RichText::new(t("Scanning…")).color(theme::c().text_dim));
                    });
                }
                Some([]) => {
                    ui.horizontal(|ui| {
                        ui.add_space(40.0);
                        ui.label(RichText::new(t("No repos found in this folder.")).color(theme::c().text_dim));
                    });
                }
                Some(_) => {
                    for r in repos {
                        let open = cx.open_tabs.contains(&r.path);
                        if let Some(a) = ws_row(ui, r, open) {
                            action = Some(a);
                        }
                    }
                }
            }
            ui.add_space(10.0);
        }
    });
    action
}

/// GitKraken'deki workspace başlığı: ok, ikon, ad, sayı rozeti, klasör ve kapsam; sağda yenile ve menü.
fn ws_header(ui: &mut egui::Ui, w: &WsView, count: usize) -> Option<StartAction> {
    let mut action = None;
    let (rect, resp) = ui.allocate_exact_size(vec2(ui.available_width(), 34.0), Sense::click());
    let p = ui.painter_at(rect);
    p.rect_filled(rect, 2.0, if resp.hovered() { theme::c().panel_hi } else { theme::c().header });
    let y = rect.center().y;
    let caret = if w.ws.collapsed { icons::CARET_RIGHT } else { icons::CARET_DOWN };
    p.text(pos2(rect.left() + 14.0, y), egui::Align2::CENTER_CENTER, caret, egui::FontId::proportional(13.0), theme::c().text_dim);
    p.text(pos2(rect.left() + 36.0, y), egui::Align2::CENTER_CENTER, icons::STACK, egui::FontId::proportional(15.0), theme::c().text);
    let name = p.text(pos2(rect.left() + 50.0, y), egui::Align2::LEFT_CENTER, &w.ws.name, theme::semibold(14.0), theme::c().text_strong);
    // Sayı rozeti.
    let badge = egui::Rect::from_min_size(pos2(name.right() + 8.0, y - 9.0), vec2(if count > 9 { 26.0 } else { 18.0 }, 18.0));
    p.rect_filled(badge, 9.0, theme::c().panel_hi);
    p.text(badge.center(), egui::Align2::CENTER_CENTER, count.to_string(), egui::FontId::proportional(11.5), theme::c().text);
    let scope = p.text(pos2(badge.right() + 10.0, y), egui::Align2::LEFT_CENTER, format!("{} {}", icons::FOLDER_SIMPLE, w.scope), egui::FontId::proportional(12.5), theme::c().text_dim);
    // Butonlar için yer bırakıp klasör yolunu kısaltarak yaz.
    let path_right = rect.right() - 70.0;
    if path_right - scope.right() > 60.0 {
        let mut job = egui::text::LayoutJob::simple_singleline(w.ws.folder.to_string_lossy().into_owned(), egui::FontId::proportional(12.0), theme::c().text_disabled);
        job.wrap = egui::text::TextWrapping { max_width: path_right - scope.right() - 14.0, max_rows: 1, break_anywhere: true, overflow_character: Some('…') };
        let galley = ui.painter().layout_job(job);
        p.galley(pos2(scope.right() + 14.0, y - galley.size().y / 2.0), galley, theme::c().text_disabled);
    }
    let menu_rect = Rect::from_center_size(pos2(rect.right() - 18.0, y), vec2(26.0, 26.0));
    let refresh_rect = Rect::from_center_size(pos2(rect.right() - 46.0, y), vec2(26.0, 26.0));
    let refresh = ui.interact(refresh_rect, resp.id.with("refresh"), Sense::click()).on_hover_text(t("Rescan"));
    let menu = ui.interact(menu_rect, resp.id.with("menu"), Sense::click());
    for (r, icon) in [(&refresh, icons::ARROW_CLOCKWISE), (&menu, icons::DOTS_THREE)] {
        if r.hovered() {
            p.rect_filled(r.rect, 3.0, theme::c().toolbar_hover);
        }
        p.text(r.rect.center(), egui::Align2::CENTER_CENTER, icon, egui::FontId::proportional(15.0), theme::c().text);
    }
    if refresh.clicked() {
        action = Some(StartAction::RescanWorkspace(w.index));
    } else if resp.clicked() && !menu.hovered() {
        action = Some(StartAction::ToggleWorkspace(w.index));
    }
    let items = |ui: &mut egui::Ui, action: &mut Option<StartAction>| {
        for (label, a) in [
            (t("Edit…"), StartAction::EditWorkspace(w.index)),
            (t("Open folder"), StartAction::RevealFolder(w.ws.folder.clone())),
            (t("Remove workspace"), StartAction::RemoveWorkspace(w.index)),
        ] {
            if ui.button(label).clicked() {
                *action = Some(a);
                ui.close();
            }
        }
    };
    egui::Popup::menu(&menu).show(|ui| items(ui, &mut action));
    resp.context_menu(|ui| items(ui, &mut action));
    action
}

fn ws_row(ui: &mut egui::Ui, r: &RepoInfo, open: bool) -> Option<StartAction> {
    let (rect, resp) = ui.allocate_exact_size(vec2(ui.available_width(), 30.0), Sense::click());
    let p = ui.painter_at(rect);
    if resp.hovered() {
        p.rect_filled(rect, 0.0, theme::c().row_hover);
    }
    let y = rect.center().y;
    let w = rect.width();
    let col = |frac: f32| rect.left() + 40.0 + (w - 40.0) * frac;
    let clip = |text: String, font: egui::FontId, color: Color32, max: f32| {
        let mut job = egui::text::LayoutJob::simple_singleline(text, font, color);
        job.wrap = egui::text::TextWrapping { max_width: max.max(10.0), max_rows: 1, break_anywhere: true, overflow_character: Some('…') };
        ui.painter().layout_job(job)
    };
    let name_color = if open { theme::c().accent } else { theme::c().text };
    let name = clip(r.name.clone(), egui::FontId::proportional(14.0), name_color, col(0.42) - col(0.0) - 10.0);
    p.galley(pos2(col(0.0), y - name.size().y / 2.0), name, name_color);
    if let Some(owner) = &r.owner {
        let g = clip(owner.clone(), egui::FontId::proportional(13.0), theme::c().text_dim, col(0.7) - col(0.42) - 10.0);
        p.galley(pos2(col(0.42), y - g.size().y / 2.0), g, theme::c().text_dim);
    }
    if let Some(branch) = &r.branch {
        let g = clip(format!("{} {branch}", icons::GIT_BRANCH), egui::FontId::proportional(12.0), theme::c().text, rect.right() - col(0.7) - 20.0);
        let chip = Rect::from_min_size(pos2(col(0.7), y - 10.0), vec2(g.size().x + 12.0, 20.0));
        p.rect_filled(chip, 3.0, theme::c().panel_hi);
        p.galley(pos2(chip.left() + 6.0, y - g.size().y / 2.0), g, theme::c().text);
    }
    let resp = resp.on_hover_cursor(CursorIcon::PointingHand).on_hover_text(r.path.to_string_lossy());
    let mut action = resp.clicked().then(|| StartAction::Open(r.path.clone()));
    resp.context_menu(|ui| {
        if ui.button(t("Open")).clicked() {
            action = Some(StartAction::Open(r.path.clone()));
            ui.close();
        }
        if ui.button(t("Open folder")).clicked() {
            action = Some(StartAction::RevealFolder(r.path.clone()));
            ui.close();
        }
    });
    action
}
