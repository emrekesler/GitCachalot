//! Automatic updates. For every version GitHub Actions signs the packages and adds a `latest.json` to the release;
//! the app looks at that file at startup.
//! - Windows: the installer is downloaded, its signature verified, it is installed silently and the app reopens.
//! - macOS: the `.app` bundle is downloaded, verified and replaced in place; the new version runs after a restart.
//! - Linux: .deb / .tar.gz can't update themselves; the new version is only announced and the download page opens.

use cargo_packager_updater::semver::Version;
use cargo_packager_updater::{Config, Update};

pub const MANIFEST_URL: &str = "https://github.com/emrekesler/GitCachalot/releases/latest/download/latest.json";
pub const RELEASES_URL: &str = "https://github.com/emrekesler/GitCachalot/releases/latest";

/// Public key that verifies the signature of updates (its private half is the `UPDATER_PRIVATE_KEY` secret on
/// GitHub).
const PUBKEY: &str = "dW50cnVzdGVkIGNvbW1lbnQ6IG1pbmlzaWduIHB1YmxpYyBrZXk6IDdCQTM1NzA0RTYwQkVCMDEKUldRQjZ3dm1CRmVqZTZkRW1Ea1hkSEdIMlpWUzZYdDdYZHBRWW00VHk3VnJFeWx0OTRnTmp1eUUK";

pub enum Available {
    /// Windows / macOS: can be downloaded and installed.
    Install(Box<Update>),
    /// Linux: download page only.
    Download { version: String },
}

impl Available {
    pub fn version(&self) -> &str {
        match self {
            Available::Install(u) => u.version.trim_start_matches('v'),
            Available::Download { version } => version,
        }
    }

    pub fn notes(&self) -> Option<&str> {
        match self {
            Available::Install(u) => u.body.as_deref(),
            Available::Download { .. } => None,
        }
    }
}

/// `GITCACHALOT_UPDATE_MANIFEST` allows trying another manifest (to test a version before releasing it).
fn manifest_url() -> String {
    std::env::var("GITCACHALOT_UPDATE_MANIFEST").unwrap_or_else(|_| MANIFEST_URL.to_owned())
}

fn current() -> Version {
    env!("CARGO_PKG_VERSION").parse().expect("Cargo.toml version is semver")
}

/// Is this an installed app? An exe run during development (from `target/`) must not try to update itself.
pub fn enabled() -> bool {
    std::env::current_exe().is_ok_and(|p| !p.components().any(|c| c.as_os_str() == "target"))
}

/// Returns the new version if there is one. Blocks on the network; call it in the background.
pub fn check() -> Result<Option<Available>, String> {
    if cfg!(target_os = "linux") {
        let mut resp = crate::github::api().get(&manifest_url()).call().map_err(|e| e.to_string())?;
        if resp.status() != 200 {
            return Ok(None); // no version released yet
        }
        let json: serde_json::Value = resp.body_mut().read_json().map_err(|e| e.to_string())?;
        let version: Version = json["version"].as_str().unwrap_or_default().trim_start_matches('v').parse().map_err(|e| format!("{e}"))?;
        return Ok((version > current()).then(|| Available::Download { version: version.to_string() }));
    }
    let config = Config { endpoints: vec![manifest_url().parse().map_err(|e| format!("{e}"))?], pubkey: PUBKEY.into(), ..Default::default() };
    cargo_packager_updater::check_update(current(), config)
        .map(|u| u.map(|u| Available::Install(Box::new(u))))
        .map_err(|e| e.to_string())
}

#[derive(Clone, Copy)]
pub enum Progress {
    Downloading { received: u64, total: Option<u64> },
    Verifying,
    Installing,
}

pub fn install(update: &Update, report: impl Fn(Progress)) -> Result<(), String> {
    use std::cell::Cell;
    use std::time::{Duration, Instant};

    let received = Cell::new(0_u64);
    let last = Cell::new(Instant::now());
    let bytes = update.download_extended(
        |chunk, total| {
            let n = received.get() + chunk as u64;
            if received.get() == 0 || last.get().elapsed() >= Duration::from_millis(100) || total == Some(n) {
                report(Progress::Downloading { received: n, total });
                last.set(Instant::now());
            }
            received.set(n);
        },
        || report(Progress::Verifying),
    ).map_err(|e| e.to_string())?;
    // download_extended returns the bytes only after the signature has been verified.
    report(Progress::Installing);
    #[cfg(windows)]
    if matches!(update.format, cargo_packager_updater::UpdateFormat::Nsis) {
        return launch_nsis(&bytes).map_err(|e| e.to_string());
    }
    update.install(bytes).map_err(|e| e.to_string())
}

// The library's Windows installation closes the app as soon as PowerShell starts.
// Our NSIS package is per user. /P shows the progress, /R reopens the app.
#[cfg(windows)]
fn launch_nsis(bytes: &[u8]) -> std::io::Result<()> {
    use std::io::Write;
    let mut file = tempfile::Builder::new().prefix("GitCachalot-").suffix(".exe").tempfile()?;
    file.write_all(bytes)?;
    let path = file.into_temp_path();
    let mut installer = std::process::Command::new(&path).args(["/P", "/R"]).spawn()?;
    wait_for_window(&mut installer)?;
    std::process::exit(0);
}

#[cfg(windows)]
fn wait_for_window(child: &mut std::process::Child) -> std::io::Result<()> {
    use std::time::{Duration, Instant};
    use windows_sys::Win32::Foundation::{HWND, LPARAM};
    use windows_sys::Win32::UI::WindowsAndMessaging::{EnumWindows, GetWindowThreadProcessId, IsWindowVisible};

    unsafe extern "system" fn check(hwnd: HWND, data: LPARAM) -> i32 {
        let mut owner = 0;
        // EnumWindows runs on the same thread for the whole call. data points to the pid below.
        unsafe {
            let pid = &mut *(data as *mut u32);
            GetWindowThreadProcessId(hwnd, &mut owner);
            if owner == *pid && IsWindowVisible(hwnd) != 0 {
                *pid = 0;
                return 0;
            }
        }
        1
    }

    let start = Instant::now();
    loop {
        if let Some(status) = child.try_wait()? {
            return Err(std::io::Error::other(format!("{} ({status})", crate::i18n::t("The installer exited before showing its window."))));
        }
        let mut pid = child.id();
        // SAFETY: pid is valid until the synchronous EnumWindows call completes.
        unsafe { EnumWindows(Some(check), std::ptr::addr_of_mut!(pid) as LPARAM); }
        if pid == 0 {
            return Ok(());
        }
        if start.elapsed() >= Duration::from_secs(90) {
            child.kill()?;
            child.wait()?;
            return Err(std::io::Error::new(std::io::ErrorKind::TimedOut, crate::i18n::t("The installer window did not open in time.")));
        }
        std::thread::sleep(Duration::from_millis(100));
    }
}

/// macOS: reopens the updated `.app` bundle and exits this process.
pub fn relaunch() {
    let exe = std::env::current_exe().unwrap_or_default();
    if let Some(app) = exe.ancestors().find(|p| p.extension().is_some_and(|e| e == "app")) {
        let _ = std::process::Command::new("open").arg("-n").arg(app).spawn();
    }
    std::process::exit(0);
}

#[cfg(test)]
mod tests {
    #[cfg(windows)]
    #[test]
    fn waits_for_installer_window() {
        use std::time::{Duration, Instant};
        use windows_sys::Win32::UI::WindowsAndMessaging::{CreateWindowExW, DestroyWindow, WS_POPUP, WS_VISIBLE, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW};

        // Instead of the installer, start the same test process with a delayed, off-screen window.
        if std::env::var_os("GC_WINDOW_TEST_CHILD").is_some() {
            std::thread::sleep(Duration::from_millis(400));
            unsafe {
                let window = CreateWindowExW(
                    WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW, windows_sys::core::w!("STATIC"), std::ptr::null(),
                    WS_POPUP | WS_VISIBLE, -3000, -3000, 1, 1,
                    std::ptr::null_mut(), std::ptr::null_mut(), std::ptr::null_mut(), std::ptr::null(),
                );
                assert!(!window.is_null());
                std::thread::sleep(Duration::from_secs(1));
                DestroyWindow(window);
            }
            return;
        }
        let start = Instant::now();
        let mut child = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "update::tests::waits_for_installer_window"])
            .env("GC_WINDOW_TEST_CHILD", "1")
            .spawn().unwrap();
        super::wait_for_window(&mut child).unwrap();
        assert!(start.elapsed() >= Duration::from_millis(400));
        assert!(child.wait().unwrap().success());
        assert!(super::wait_for_window(&mut child).is_err());
    }

    /// End to end: finds a signed package through a local manifest, downloads it and verifies its signature (doesn't
    /// install it). `GITCACHALOT_UPDATE_MANIFEST` must point to a test manifest; run by hand before a release:
    /// `cargo test -p gitcachalot update -- --ignored`.
    #[test]
    #[ignore = "needs a signed package served by a local manifest"]
    fn finds_downloads_and_verifies_signed_update() {
        let Some(super::Available::Install(u)) = super::check().expect("check") else { panic!("no update found") };
        let bytes = u.download().expect("download + signature verification");
        assert!(!bytes.is_empty());
    }
}
