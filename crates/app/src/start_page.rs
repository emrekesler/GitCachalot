//! Start page. The search filters both the recent repositories and the workspaces.

use std::path::{Path, PathBuf};

use eframe::egui::{self, pos2, vec2, Color32, CursorIcon, Key, Rect, RichText, Sense, TextEdit};

use crate::i18n::t;
use crate::profile::Workspace;
use crate::tf;
use crate::theme::{self, icons};
use crate::workspace::RepoInfo;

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

/// A visible workspace: `index` is its position in the config; `repos` is `None` while it is being scanned.
pub struct WsView<'a> {
    pub index: usize,
    pub ws: &'a Workspace,
    pub repos: Option<&'a [RepoInfo]>,
    /// "All profiles" or the profile's name.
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
    let inset = ((full.width() - 1190.0) * 0.5).max(26.0);
    let mut bounds = full.shrink2(vec2(inset, 20.0));
    bounds.min.y += (full.height() * 0.055).min(48.0);
    ui.scope_builder(egui::UiBuilder::new().max_rect(bounds), |ui| {
        let c = theme::c();
        ui.spacing_mut().button_padding = vec2(14.0, 7.0);
        ui.horizontal(|ui| {
            let logo = egui::Image::new(egui::include_image!("../../../logo/Logo.svg"));
            ui.add(logo.fit_to_exact_size(vec2(44.0,44.0)));
            ui.label(RichText::new("GitCachalot").font(theme::semibold(26.0)).color(c.text_strong));
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                for (icon, label, a) in [
                    (icons::FOLDER_OPEN, t("Open repo"), StartAction::Browse),
                    (icons::CLOUD_ARROW_DOWN, t("Clone"), StartAction::Clone),
                    (icons::PLUS, t("Create"), StartAction::Create),
                ] {
                    let primary = matches!(a, StartAction::Browse);
                    let color = if primary { theme::lane_ink(c.accent) } else { c.text };
                    button_colors(ui.visuals_mut(), primary);
                    let btn = egui::Button::new(RichText::new(format!("{icon}  {label}")).color(color).font(theme::semibold(14.0)))
                        .corner_radius(7).min_size(vec2(0.0, 36.0));
                    if ui.add(btn).on_hover_cursor(CursorIcon::PointingHand).clicked() { action = Some(a); }
                }
            });
        });
        ui.add_space(20.0);
        let r = ui.add(
            TextEdit::singleline(search)
                .hint_text(format!("{}   {}", icons::MAGNIFYING_GLASS, tf!("Search repos ({shortcut})", shortcut = theme::FIND_SHORTCUT)))
                .desired_width(f32::INFINITY)
                .margin(vec2(13.0, 11.0)),
        );
        if std::mem::take(focus) { r.request_focus(); }
        let outline = if r.has_focus() { c.accent } else if r.hovered() { c.text_disabled } else { c.border };
        ui.painter().rect_stroke(r.rect, 7.0, egui::Stroke::new(1.0, outline), egui::StrokeKind::Inside);
        let q = search.trim().to_lowercase();
        let recent: Vec<_> = cx.recent.iter().filter(|p| q.is_empty() || p.to_string_lossy().to_lowercase().contains(&q)).collect();
        if r.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter)) {
            let first = recent.iter().copied().find(|p| p.exists()).or_else(|| {
                cx.workspaces.iter().filter(|w| !q.is_empty() || !w.ws.collapsed)
                    .flat_map(|w| w.repos.unwrap_or_default()).find(|r| matches_repo(r, &q)).map(|r| &r.path)
            });
            action = first.cloned().map(StartAction::Open);
        }
        ui.add_space(22.0);
        let area = ui.available_rect_before_wrap();
        let split = area.left() + (area.width() * 0.42).round();
        let left = Rect::from_min_max(area.min, pos2(split-14.0,area.bottom()));
        let right = Rect::from_min_max(pos2(split+14.0,area.top()),area.max);
        ui.scope_builder(egui::UiBuilder::new().max_rect(left), |ui| {
            section_title(ui, icons::CLOCK, t("Recent"), |ui| {
                if cx.gitkraken_found && ui.button(t("Import from GitKraken")).on_hover_text(t("Bring over open tabs, recent repos and git identity")).clicked() {
                    action = Some(StartAction::ImportGitKraken);
                }
            });
            if recent.is_empty() {
                empty(ui, icons::FOLDER_OPEN, if q.is_empty() { t("No repos opened yet.") } else { t("No matching repos") });
            }
            egui::ScrollArea::vertical().id_salt("recent").auto_shrink([false, false]).show(ui, |ui| {
                ui.spacing_mut().item_spacing.y = 0.0;
                for path in recent {
                    if let Some(a) = recent_row(ui, path, cx.open_tabs.contains(path)) { action = Some(a); }
                }
            });
        });
        ui.scope_builder(egui::UiBuilder::new().max_rect(right), |ui| {
            section_title(ui, icons::STACK, t("Workspaces"), |ui| {
                let label = RichText::new(format!("{}  {}", icons::PLUS, t("New workspace"))).color(c.accent);
                if ui.button(label).on_hover_text(t("Pick a folder; the repos inside it are listed automatically")).clicked() {
                    action = Some(StartAction::NewWorkspace);
                }
            });
            if let Some(a) = workspaces(ui, cx, &q) { action = Some(a); }
        });
    });
    action
}

/// Another tone of a button's fill, away from the color of its text (`ink`) so that the text stays readable.
fn shade(fill: Color32, ink: Color32, by: f32) -> Color32 {
    let (away, back) = if ink == Color32::WHITE { (Color32::BLACK, Color32::WHITE) } else { (Color32::WHITE, Color32::BLACK) };
    // A theme's accent can be nearly black or white already; going further wouldn't show.
    let room = (0..3).map(|i| fill[i].abs_diff(away[i])).max().unwrap_or(0);
    fill.lerp_to_gamma(if room < 90 { back } else { away }, by)
}

/// Colors of the buttons at the top, `primary` for the filled one. They are set here because a color given to the
/// button itself stays the same under the pointer, while pressed and with the keyboard focus.
fn button_colors(v: &mut egui::Visuals, primary: bool) {
    let c = theme::c();
    let shade = |by: f32| shade(c.accent, theme::lane_ink(c.accent), by);
    let w = &mut v.widgets;
    let states = if primary {
        [(&mut w.inactive, c.accent, c.accent), (&mut w.hovered, shade(0.22), shade(0.22)), (&mut w.active, shade(0.36), shade(0.36))]
    } else {
        [(&mut w.inactive, c.header, c.border), (&mut w.hovered, c.row_selected, c.accent), (&mut w.active, c.panel_hi, c.accent)]
    };
    for (state, fill, outline) in states {
        state.weak_bg_fill = fill;
        // The same width in every state: another one would move the neighbors.
        state.bg_stroke = egui::Stroke::new(1.0, outline);
    }
}

fn section_title(ui: &mut egui::Ui, icon: &str, text: &str, controls: impl FnOnce(&mut egui::Ui)) {
    ui.horizontal(|ui| {
        ui.set_height(34.0);
        ui.spacing_mut().button_padding = vec2(9.0, 5.0);
        ui.label(RichText::new(icon).size(19.0).color(theme::c().accent));
        ui.label(RichText::new(text).font(theme::semibold(17.0)).color(theme::c().text_strong));
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), controls);
    });
    ui.add_space(7.0);
    ui.separator();
    ui.add_space(6.0);
}

fn empty(ui: &mut egui::Ui, icon: &str, message: &str) {
    egui::Frame::NONE.fill(theme::c().header).corner_radius(8).inner_margin(24).show(ui, |ui| {
        ui.vertical_centered(|ui| {
            ui.label(RichText::new(icon).size(28.0).color(theme::c().accent));
            ui.add_space(4.0);
            ui.label(RichText::new(message).color(theme::c().text_dim));
        });
    });
}

fn recent_row(ui: &mut egui::Ui, path: &Path, open: bool) -> Option<StartAction> {
    let name = path.file_name().unwrap_or_default().to_string_lossy();
    let exists = path.exists();
    let (rect, resp) = ui.allocate_exact_size(vec2(ui.available_width(), 58.0), Sense::click());
    crate::rows::name(&resp, &name);
    let c = theme::c();
    let p = ui.painter_at(rect);
    if resp.hovered() { p.rect_filled(rect, 7.0, c.row_hover); }
    let y = rect.center().y;
    let center = pos2(rect.left()+25.0, y);
    p.rect_filled(Rect::from_center_size(center,vec2(34.0,34.0)), 7.0, if open { c.row_selected } else { c.panel });
    let color = if open { c.accent } else { c.text_dim };
    p.text(center, egui::Align2::CENTER_CENTER, if open { icons::FOLDER_OPEN } else { icons::FOLDER_SIMPLE }, egui::FontId::proportional(19.0),color);
    if open { p.circle_filled(center+vec2(14.0,14.0),4.0,c.green); }
    if exists && resp.hovered() {
        p.text(pos2(rect.right()-17.0,y),egui::Align2::CENTER_CENTER,icons::ARROW_RIGHT,egui::FontId::proportional(17.0),c.accent);
    }
    let x = rect.left()+54.0;
    let clip = p.with_clip_rect(Rect::from_min_max(rect.min,rect.max-vec2(32.0,0.0)));
    let ink = if !exists { c.text_disabled } else if open { c.accent } else { c.text_strong };
    clip.text(pos2(x,y-10.0),egui::Align2::LEFT_CENTER, name,theme::semibold(15.0),ink);
    let mut job = egui::text::LayoutJob::simple_singleline(path.to_string_lossy().into_owned(), egui::FontId::proportional(12.5), c.text_dim);
    job.wrap = egui::text::TextWrapping { max_width: rect.right() - x - 32.0, max_rows: 1, break_anywhere: true, overflow_character: Some('…') };
    let path_text = clip.layout_job(job);
    if !exists { clip.hline(x..=x+path_text.size().x, y+10.0, egui::Stroke::new(1.0,c.text_dim)); }
    clip.galley(pos2(x, y + 10.0 - path_text.size().y * 0.5), path_text, c.text_dim);
    let resp = resp.on_hover_text(if exists { path.to_string_lossy().into_owned() } else { format!("{}\n{}", path.display(), t("Folder not found")) });
    let resp = if exists { resp.on_hover_cursor(CursorIcon::PointingHand) } else { resp };
    let mut action = (exists && resp.clicked()).then(|| StartAction::Open(path.to_owned()));
    resp.context_menu(|ui| {
        if exists && ui.button(t("Open folder")).clicked() {
            action = Some(StartAction::RevealFolder(path.to_owned()));
            ui.close();
        }
        if ui.button(t("Remove from list")).clicked() {
            action = Some(StartAction::Forget(path.to_owned()));
            ui.close();
        }
    });
    action
}

fn matches_repo(r: &RepoInfo, q: &str) -> bool {
    q.is_empty() || r.name.to_lowercase().contains(q) || r.branch.as_deref().is_some_and(|b| b.to_lowercase().contains(q))
}

fn workspaces(ui: &mut egui::Ui, cx: &StartCtx, q: &str) -> Option<StartAction> {
    let mut action = None;
    if cx.workspaces.is_empty() {
        empty(ui, icons::STACK, t("Add the folder that holds your repos as a workspace; the repos inside it are listed here."));
        return None;
    }
    egui::ScrollArea::vertical().id_salt("workspaces").auto_shrink([false, false]).show(ui, |ui| {
        ui.spacing_mut().item_spacing.y = 0.0;
        let mut found = false;
        for w in &cx.workspaces {
            let repos: Vec<&RepoInfo> = w
                .repos
                .unwrap_or_default()
                .iter()
                .filter(|r| matches_repo(r, q))
                .collect();
            if !q.is_empty() && repos.is_empty() {
                continue;
            }
            found = true;
            if let Some(a) = ws_header(ui, w, repos.len(), !q.is_empty()) {
                action = Some(a);
            }
            // Closed groups open too while searching.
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
        if !found { empty(ui, icons::MAGNIFYING_GLASS, t("No matching repos")); }
    });
    action
}

fn ws_header(ui: &mut egui::Ui, w: &WsView, count: usize, expanded: bool) -> Option<StartAction> {
    let mut action = None;
    let (rect, resp) = ui.allocate_exact_size(vec2(ui.available_width(), 42.0), Sense::click());
    crate::rows::name(&resp, &w.ws.name);
    let p = ui.painter_at(rect);
    p.rect_filled(rect, 7.0, if resp.hovered() { theme::c().panel_hi } else { theme::c().panel });
    let p = p.with_clip_rect(Rect::from_min_max(rect.min,rect.max-vec2(65.0,0.0)));
    let y = rect.center().y;
    let caret = if w.ws.collapsed && !expanded { icons::CARET_RIGHT } else { icons::CARET_DOWN };
    p.text(pos2(rect.left() + 14.0, y), egui::Align2::CENTER_CENTER, caret, egui::FontId::proportional(13.0), theme::c().text_dim);
    p.text(pos2(rect.left() + 36.0, y), egui::Align2::CENTER_CENTER, icons::FOLDER_SIMPLE, egui::FontId::proportional(18.0), theme::c().accent);
    let name = p.text(pos2(rect.left() + 50.0, y), egui::Align2::LEFT_CENTER, &w.ws.name, theme::semibold(14.0), theme::c().text_strong);
    // Count badge.
    let badge = egui::Rect::from_min_size(pos2(name.right() + 8.0, y - 9.0), vec2(if count > 9 { 26.0 } else { 18.0 }, 18.0));
    p.rect_filled(badge, 9.0, theme::c().panel_hi);
    p.text(badge.center(), egui::Align2::CENTER_CENTER, count.to_string(), egui::FontId::proportional(11.5), theme::c().text);
    let scope = p.text(pos2(badge.right() + 10.0, y), egui::Align2::LEFT_CENTER, format!("{} {}", icons::FOLDER_SIMPLE, w.scope), egui::FontId::proportional(12.5), theme::c().text_dim);
    // Leave room for the buttons and shorten the folder path.
    let path_right = rect.right() - 70.0;
    if path_right - scope.right() > 60.0 {
        let mut job = egui::text::LayoutJob::simple_singleline(w.ws.folder.to_string_lossy().into_owned(), egui::FontId::proportional(12.0), theme::c().text_disabled);
        job.wrap = egui::text::TextWrapping { max_width: path_right - scope.right() - 14.0, max_rows: 1, break_anywhere: true, overflow_character: Some('…') };
        let galley = ui.painter().layout_job(job);
        p.galley(pos2(scope.right() + 14.0, y - galley.size().y / 2.0), galley, theme::c().text_disabled);
    }
    let p = ui.painter_at(rect);
    let menu_rect = Rect::from_center_size(pos2(rect.right() - 18.0, y), vec2(26.0, 26.0));
    let refresh_rect = Rect::from_center_size(pos2(rect.right() - 46.0, y), vec2(26.0, 26.0));
    let refresh = ui.interact(refresh_rect, resp.id.with("refresh"), Sense::click()).on_hover_text(t("Rescan"));
    crate::rows::name(&refresh, t("Rescan"));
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
    let (rect, resp) = ui.allocate_exact_size(vec2(ui.available_width(), 38.0), Sense::click());
    crate::rows::name(&resp, &r.name);
    let p = ui.painter_at(rect);
    if resp.hovered() {
        p.rect_filled(rect, 6.0, theme::c().row_hover);
    }
    let y = rect.center().y;
    p.text(pos2(rect.left()+23.0, y), egui::Align2::CENTER_CENTER, icons::GIT_BRANCH, egui::FontId::proportional(15.0), if open {theme::c().green} else {theme::c().text_disabled});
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
        p.rect_filled(chip, 5.0, theme::c().panel);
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_shade_shows_on_any_accent() {
        let dark_ink = Color32::from_rgb(14, 18, 27);
        for (hex, ink) in [
            ([0x35, 0x58, 0xb3], Color32::WHITE), ([0, 0, 0], Color32::WHITE), ([0x20, 0x20, 0x22], Color32::WHITE), ([0, 0, 0x60], Color32::WHITE),
            ([0xb7, 0xbc, 0xff], dark_ink), ([0xff, 0xff, 0xff], dark_ink), ([0xf0, 0xf0, 0xf0], dark_ink),
        ] {
            let fill = Color32::from_rgb(hex[0], hex[1], hex[2]);
            let differs = |a: Color32, b: Color32| (0..3).map(|i| a[i].abs_diff(b[i])).max().unwrap();
            let (hovered, pressed) = (shade(fill, ink, 0.22), shade(fill, ink, 0.36));
            assert!(differs(fill, hovered) >= 15 && differs(hovered, pressed) >= 8, "{fill:?}: {hovered:?}, {pressed:?}");
            assert!(differs(hovered, ink) > 100 && differs(pressed, ink) > 100, "{fill:?}: the text stays readable");
        }
    }
}
