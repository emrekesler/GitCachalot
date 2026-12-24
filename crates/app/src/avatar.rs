//! Commit yazarı avatarları. Sıra: GitHub noreply adresi → GitHub commit API'si (aktif profilin
//! token'ı varsa onunla, yoksa token'sız; böylece şirket e-postasının GitHub fotoğrafı da bulunur)
//! → Gravatar → baş harfler.
//! E-posta → URL eşlemesi diskte önbelleklenir; resimleri `egui_extras` http yükleyicisi indirir.

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::{Arc, Mutex};

use eframe::egui::{self, load::SizeHint, load::TexturePoll, Align2, Color32, FontId, Rect, Stroke, TextureOptions};
use gc_git::Oid;
use sha2::{Digest, Sha256};

const WORKERS: usize = 4;

/// (e-posta, URL, diske yazılsın mı)
type Resolved = (String, Option<String>, bool);

struct Request {
    email: String,
    sha: Oid,
    github: Option<(String, String)>,
    profile: Option<String>,
}

pub struct Avatars {
    /// `None`: bu e-posta için fotoğraf yok (baş harfler kullanılır).
    urls: HashMap<String, Option<String>>,
    pending: HashSet<String>,
    tx: Option<Sender<Request>>,
    rx: Option<Receiver<Resolved>>,
    github: Option<(String, String)>,
    profile: Option<String>,
}

impl Avatars {
    pub fn new() -> Self {
        let urls = cache_file()
            .and_then(|p| std::fs::read_to_string(p).ok())
            .and_then(|s| serde_json::from_str(&s).ok())
            .unwrap_or_default();
        Self { urls, pending: HashSet::new(), tx: None, rx: None, github: None, profile: None }
    }

    /// Bu karede çizilecek repo için GitHub bilgisi ve profil token'ı.
    pub fn set_context(&mut self, github: Option<(String, String)>, profile: Option<String>) {
        (self.github, self.profile) = (github, profile);
    }

    /// Hazırsa URL'yi verir; değilse çözümlemeyi sıraya koyar.
    pub fn url(&mut self, ctx: &egui::Context, email: &str, sha: Oid) -> Option<String> {
        let key = email.trim().to_lowercase();
        if let Some(url) = self.urls.get(&key) {
            return url.clone();
        }
        if !key.is_empty() && self.pending.insert(key.clone()) {
            let tx = self.tx.get_or_insert_with(|| {
                let (tx, rx) = start_workers(ctx);
                self.rx = Some(rx);
                tx
            });
            let _ = tx.send(Request { email: key, sha, github: self.github.clone(), profile: self.profile.clone() });
        }
        None
    }

    /// Biten çözümlemeleri alır; kalıcı olanları diske yazar.
    pub fn poll(&mut self) {
        let Some(rx) = &self.rx else { return };
        let mut changed = false;
        while let Ok((email, url, persist)) = rx.try_recv() {
            self.pending.remove(&email);
            changed |= persist;
            self.urls.insert(email, url);
        }
        if changed && let (Some(path), Ok(json)) = (cache_file(), serde_json::to_string(&self.urls)) {
            if let Some(dir) = path.parent() {
                let _ = std::fs::create_dir_all(dir);
            }
            let _ = std::fs::write(path, json);
        }
    }
}

fn cache_file() -> Option<PathBuf> {
    // v2: eski önbellek, token yokken kalıcı yazılmış Gravatar sonuçları yüzünden GitHub'ı hiç denemiyordu.
    Some(crate::system::cache_dir()?.join("GitCachalot").join("avatars-v2.json"))
}

fn start_workers(ctx: &egui::Context) -> (Sender<Request>, Receiver<Resolved>) {
    let (tx_req, rx_req) = channel::<Request>();
    let (tx_res, rx_res) = channel();
    let rx_req = Arc::new(Mutex::new(rx_req));
    for _ in 0..WORKERS {
        let (rx_req, tx_res, ctx) = (rx_req.clone(), tx_res.clone(), ctx.clone());
        std::thread::spawn(move || {
            loop {
                // Kilit yalnızca sıradaki isteği alırken tutulur; çözümleme paralel yürür.
                let next = rx_req.lock().ok().and_then(|r| r.recv().ok());
                let Some(req) = next else { break };
                let (url, persist) = resolve(&req);
                if tx_res.send((req.email, url, persist)).is_err() {
                    break;
                }
                ctx.request_repaint();
            }
        });
    }
    (tx_req, rx_res)
}

/// `(url, diske yazılsın mı)`. Ağ hatasında sonuç kalıcı yapılmaz, sonraki açılışta yeniden denenir.
fn resolve(req: &Request) -> (Option<String>, bool) {
    if let Some(url) = noreply_url(&req.email) {
        return (Some(url), true);
    }
    // Gravatar yalnız GitHub "bu e-posta bir hesaba bağlı değil" dediyse kalıcı yazılır; GitHub'a
    // sorulamadıysa (GitHub dışı repo, ağ hatası, token'sız istek sınırı) sonraki açılışta yeniden denenir.
    // Sıfır SHA: commit'i olmayan kişi (co-author); commit API'si yalnız ana yazarı döndürdüğü için
    // e-postayla GitHub'daki herkese açık commit'lerden aranır.
    let token = req.profile.as_deref().filter(|_| req.github.is_some())
        .and_then(|id| crate::oauth::access(crate::hosting::Host::GitHub, id).ok().flatten());
    let lookup = if req.sha.is_zero() && req.github.is_some() {
        Some(github_avatar_by_email(&req.email, token.as_deref()))
    } else {
        req.github.as_ref().map(|(owner, repo)| github_avatar(owner, repo, req.sha, token.as_deref()))
    };
    match lookup {
        Some(Ok(Some(url))) => (Some(url), true),
        Some(Ok(None)) => (Some(gravatar_url(&req.email)), true),
        _ => (Some(gravatar_url(&req.email)), false),
    }
}

/// `123+kullanici@users.noreply.github.com` → GitHub avatarı.
fn noreply_url(email: &str) -> Option<String> {
    let local = email.strip_suffix("@users.noreply.github.com")?;
    Some(match local.split_once('+') {
        Some((id, _)) if id.chars().all(|c| c.is_ascii_digit()) => format!("https://avatars.githubusercontent.com/u/{id}?s=64&v=4"),
        _ => format!("https://github.com/{local}.png?size=64"),
    })
}

fn gravatar_url(email: &str) -> String {
    let hash: String = Sha256::digest(email.as_bytes()).iter().map(|b| format!("{b:02x}")).collect();
    // d=404: fotoğraf yoksa hata döner, baş harflere düşeriz.
    format!("{}/avatar/{hash}?s=64&d=404", crate::system::gravatar())
}

/// Commit'in GitHub kullanıcısının avatarı; e-posta bir hesaba bağlı değilse `Ok(None)`.
/// Token'sız istek yalnız herkese açık repolarda ve saatte 60 istekle çalışır.
fn github_avatar(owner: &str, repo: &str, sha: Oid, token: Option<&str>) -> Result<Option<String>, ()> {
    let url = format!("{}/repos/{owner}/{repo}/commits/{sha}", crate::system::github_api());
    let mut resp = crate::github::headers(crate::github::api().get(&url), token).call().map_err(drop)?;
    // Erişim yok/geçici hata: kalıcı sonuç sayma, sonraki açılışta yeniden dene.
    if resp.status() != 200 {
        return Err(());
    }
    let json: serde_json::Value = resp.body_mut().read_json().map_err(drop)?;
    Ok(json["author"]["avatar_url"].as_str().map(|u| format!("{u}&s=64")))
}

/// Bu e-postayla yazılmış herkese açık bir GitHub commit'inin yazar avatarı; hiç yoksa `Ok(None)`.
fn github_avatar_by_email(email: &str, token: Option<&str>) -> Result<Option<String>, ()> {
    let url = format!("{}/search/commits?q=author-email:{}&per_page=1", crate::system::github_api(), email.replace('+', "%2B"));
    let mut resp = crate::github::headers(crate::github::api().get(&url), token).call().map_err(drop)?;
    if resp.status() != 200 {
        return Err(());
    }
    let json: serde_json::Value = resp.body_mut().read_json().map_err(drop)?;
    Ok(json["items"][0]["author"]["avatar_url"].as_str().map(|u| format!("{u}&s=64")))
}

/// Daire avatar; resim hazır değilse veya yoksa renkli daire üzerinde baş harfler.
pub fn paint(ui: &egui::Ui, rect: Rect, url: Option<&str>, name: &str, color: Color32) {
    let p = ui.painter();
    let r = rect.width() / 2.0;
    if let Some(url) = url
        && let Ok(TexturePoll::Ready { texture }) = ui.ctx().try_load_texture(url, TextureOptions::LINEAR, SizeHint::Width(64))
    {
        p.circle_filled(rect.center(), r, color);
        egui::Image::from_texture(texture).corner_radius(r).paint_at(ui, rect.shrink(1.5));
        return;
    }
    p.circle_filled(rect.center(), r, color);
    p.circle_filled(rect.center(), r - 1.5, color.gamma_multiply(0.55));
    let initials: String = name.split_whitespace().take(2).filter_map(|w| w.chars().next()).flat_map(char::to_uppercase).collect();
    p.text(rect.center(), Align2::CENTER_CENTER, initials, FontId::proportional(r * 0.85), crate::theme::lane_ink(color));
}

/// Halkalı avatar (graph düğümü): lane rengi dış halka.
pub fn paint_ringed(ui: &egui::Ui, rect: Rect, url: Option<&str>, name: &str, color: Color32) {
    paint(ui, rect, url, name, color);
    ui.painter().circle_stroke(rect.center(), rect.width() / 2.0, Stroke::new(2.0, color));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn noreply_and_gravatar_urls() {
        assert_eq!(
            noreply_url("12345+ali@users.noreply.github.com").as_deref(),
            Some("https://avatars.githubusercontent.com/u/12345?s=64&v=4")
        );
        assert_eq!(noreply_url("ali@users.noreply.github.com").as_deref(), Some("https://github.com/ali.png?size=64"));
        assert_eq!(noreply_url("ali@example.com"), None);
        // Gravatar'ın belgelediği örnek: SHA-256("test@example.com")
        assert!(gravatar_url("test@example.com").contains("973dfe463ec85785f5f95af5ba3906eedb2d931c24e69824a89ea65dba4e813b"));
    }
}
