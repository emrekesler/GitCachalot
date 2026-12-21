//! Otomatik güncelleme. Her sürümde GitHub Actions paketleri imzalar ve Release'e bir
//! `latest.json` koyar; uygulama açılışta bu dosyaya bakar.
//! - Windows: kurulum programı indirilir, imzası doğrulanır, sessiz kurulur, uygulama yeniden açılır.
//! - macOS: `.app` paketi indirilir, doğrulanır ve yerinde değiştirilir; yeniden başlatınca yeni sürüm.
//! - Linux: .deb / .tar.gz kendini güncelleyemez; yalnız yeni sürüm haber verilir, indirme sayfası açılır.

use cargo_packager_updater::semver::Version;
use cargo_packager_updater::{Config, Update};

pub const MANIFEST_URL: &str = "https://github.com/emrekesler/GitCachalot/releases/latest/download/latest.json";
pub const RELEASES_URL: &str = "https://github.com/emrekesler/GitCachalot/releases/latest";

/// Güncellemelerin imzasını doğrulayan açık anahtar (gizli eşi GitHub'da `UPDATER_PRIVATE_KEY` secret'ı).
const PUBKEY: &str = "dW50cnVzdGVkIGNvbW1lbnQ6IG1pbmlzaWduIHB1YmxpYyBrZXk6IDdCQTM1NzA0RTYwQkVCMDEKUldRQjZ3dm1CRmVqZTZkRW1Ea1hkSEdIMlpWUzZYdDdYZHBRWW00VHk3VnJFeWx0OTRnTmp1eUUK";

pub enum Available {
    /// Windows / macOS: indirilip kurulabilir.
    Install(Box<Update>),
    /// Linux: yalnız indirme sayfası.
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

/// `GITCACHALOT_UPDATE_MANIFEST` ile başka bir manifest denenebilir (sürümü yayından önce test etmek için).
fn manifest_url() -> String {
    std::env::var("GITCACHALOT_UPDATE_MANIFEST").unwrap_or_else(|_| MANIFEST_URL.to_owned())
}

fn current() -> Version {
    env!("CARGO_PKG_VERSION").parse().expect("Cargo.toml version is semver")
}

/// Kurulu bir uygulama mı? Geliştirirken (`target/` içinden) çalışan exe kendini güncellemeye kalkmasın.
pub fn enabled() -> bool {
    std::env::current_exe().is_ok_and(|p| !p.components().any(|c| c.as_os_str() == "target"))
}

/// Yeni sürüm varsa onu döndürür. Ağ engellenir; arka planda çağrılmalı.
pub fn check() -> Result<Option<Available>, String> {
    if cfg!(target_os = "linux") {
        let mut resp = crate::github::api().get(&manifest_url()).call().map_err(|e| e.to_string())?;
        if resp.status() != 200 {
            return Ok(None); // henüz yayınlanmış sürüm yok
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
    // download_extended yalnızca imza doğrulandıktan sonra baytları döndürür.
    report(Progress::Installing);
    #[cfg(windows)]
    if matches!(update.format, cargo_packager_updater::UpdateFormat::Nsis) {
        return launch_nsis(&bytes).map_err(|e| e.to_string());
    }
    update.install(bytes).map_err(|e| e.to_string())
}

// Kütüphanenin Windows kurulumu PowerShell başlar başlamaz uygulamayı kapatır.
// Bizim NSIS paketi kullanıcı bazlıdır. /P ilerlemeyi gösterir, /R uygulamayı yeniden açar.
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
        // EnumWindows çağrı boyunca aynı iş parçacığında çalışır. data aşağıdaki pid'yi gösterir.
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
        // SAFETY: pid, eşzamanlı EnumWindows çağrısı tamamlanana kadar geçerli.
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

/// macOS: güncellenen `.app` paketini yeniden açıp bu süreci kapatır.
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

        // Kurulum yerine aynı test sürecini gecikmeli, ekran dışı bir pencereyle başlat.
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

    /// Uçtan uca: imzalı paketi yerel bir manifest üzerinden bulur, indirir ve imzasını doğrular
    /// (kurmaz). `GITCACHALOT_UPDATE_MANIFEST` bir test manifestini göstermeli; yayın öncesi elle çalıştırılır:
    /// `cargo test -p gitcachalot update -- --ignored`.
    #[test]
    #[ignore = "needs a signed package served by a local manifest"]
    fn finds_downloads_and_verifies_signed_update() {
        let Some(super::Available::Install(u)) = super::check().expect("check") else { panic!("no update found") };
        let bytes = u.download().expect("download + signature verification");
        assert!(!bytes.is_empty());
    }
}
