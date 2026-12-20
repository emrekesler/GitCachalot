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

/// İndirir, imzayı doğrular ve kurar. Windows'ta kurulum başlayınca süreç kapanır (geri dönmez);
/// macOS'ta paket değiştirilir, ardından `relaunch` çağrılmalı.
pub fn install(update: &Update) -> Result<(), String> {
    update.download_and_install().map_err(|e| e.to_string())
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
