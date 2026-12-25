#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod app;
mod arrow_keys;
mod bitbucket;
mod hosting;
mod avatar;
mod change_author;
mod commit_search;
mod compare;
mod conflict_view;
mod containing;
mod dialog;
mod draft;
mod highlight;
mod hook_rejected;
mod i18n;
mod image_diff;
mod lost_commits;
mod move_commits;
mod diff_search;
mod diff_view;
mod github;
mod gk_import;
mod rebase_guard;
mod graph_view;
mod oauth;
mod panel;
mod patch;
mod revert_merge;
mod merge_preview;
mod profile;
mod remote_status;
mod rows;
mod settings;
mod sidebar;
mod squash_merge;
mod start_page;
mod system;
mod theme;
#[cfg(test)]
mod ui_tests;
mod untrack;
mod update;
mod upstream;
mod welcome;
mod workspace;

use eframe::egui;

fn main() {
    // The same exe is also called as git's helper (askpass, rebase todo editor).
    let args: Vec<String> = std::env::args().collect();
    if args.get(1).map(String::as_str) == Some(gc_git::SEQ_EDITOR_ARG) {
        std::process::exit(gc_git::sequence_editor_main(&args));
    }
    if std::env::var_os(gc_git::GITHUB_PROFILE_ENV).is_some() || std::env::var_os(gc_git::BITBUCKET_PROFILE_ENV).is_some() {
        std::process::exit(gc_git::askpass_main(&args, oauth::git_credential));
    }

    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("GitCachalot")
            .with_inner_size([1600.0, 950.0])
            .with_min_inner_size([1000.0, 600.0])
            // Fills the screen on the first start (1600×950 overflowed on scaled screens); after that the saved state
            // applies.
            .with_maximized(true)
            .with_icon(app_icon().unwrap_or_default()),
        // The last position, size and maximized state are remembered. Although its documentation says "folder",
        // eframe opens this path as a file; when given a folder nothing was saved.
        centered: true,
        persist_window: true,
        persistence_path: system::config_dir().map(|d| d.join("GitCachalot").join("window.ron")),
        wgpu_options: graphics(cfg!(windows)),
        ..Default::default()
    };
    if let Err(e) = eframe::run_native("GitCachalot", options, Box::new(|cc| Ok(Box::new(app::GcApp::new(cc))))) {
        eprintln!("Couldn't start GitCachalot: {e}");
    }
}

/// How the window is drawn. On Windows without Vulkan: it would be chosen before DirectX 12, and Intel's Vulkan driver
/// (igvk64.dll) can crash the whole app. OpenGL stays for computers without DirectX 12. The environment variable
/// `WGPU_BACKEND` still overrides this.
fn graphics(windows: bool) -> eframe::egui_wgpu::WgpuConfiguration {
    use eframe::{egui_wgpu::WgpuSetup, wgpu::Backends};
    let mut options = eframe::egui_wgpu::WgpuConfiguration::default();
    if windows
        && Backends::from_env().is_none()
        && let WgpuSetup::CreateNew(setup) = &mut options.wgpu_setup
    {
        setup.instance_descriptor.backends = Backends::DX12 | Backends::GL;
    }
    options
}

/// Window and taskbar icon: `logo/Logo.svg`, drawn centered in a 256 px square.
fn app_icon() -> Option<egui::IconData> {
    const S: usize = 256;
    let hint = egui::load::SizeHint::Size { width: S as u32, height: S as u32, maintain_aspect_ratio: true };
    let img = egui_extras::image::load_svg_bytes_with_size(include_bytes!("../../../logo/Logo.svg"), hint, &Default::default()).ok()?;
    let size = img.resolution();
    let [w, h] = [size[0].min(S), size[1].min(S)];
    let (ox, oy) = ((S - w) / 2, (S - h) / 2);
    let mut rgba = vec![0u8; S * S * 4];
    for y in 0..h {
        for x in 0..w {
            let i = ((y + oy) * S + x + ox) * 4;
            rgba[i..i + 4].copy_from_slice(&img.pixels()[y * size[0] + x].to_srgba_unmultiplied());
        }
    }
    Some(egui::IconData { rgba, width: S as u32, height: S as u32 })
}

#[cfg(test)]
mod tests {
    #[test]
    fn windows_does_not_use_vulkan() {
        use eframe::{egui_wgpu::WgpuSetup, wgpu::Backends};
        let backends = |windows| match super::graphics(windows).wgpu_setup {
            WgpuSetup::CreateNew(s) => s.instance_descriptor.backends,
            WgpuSetup::Existing(_) => unreachable!(),
        };
        if Backends::from_env().is_none() {
            assert_eq!(backends(true), Backends::DX12 | Backends::GL);
            assert!(backends(false).contains(Backends::VULKAN | Backends::METAL));
        }
    }

    #[test]
    fn logo_renders_to_square_icon() {
        let icon = super::app_icon().expect("Logo.svg render edilemedi");
        assert_eq!((icon.width, icon.height, icon.rgba.len()), (256, 256, 256 * 256 * 4));
        assert!(icon.rgba.chunks(4).any(|p| p[3] > 0), "ikon tamamen saydam");
    }
}
