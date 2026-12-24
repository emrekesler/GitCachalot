//! Avatars of commit authors. Order: GitHub noreply address → GitHub commit API (with the active profile's token if
//! there is one, otherwise without; this way the GitHub photo behind a company email is found too) → Gravatar →
//! initials.
//! The email → URL mapping is cached on disk; the images are downloaded by the `egui_extras` http loader.

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::{Arc, Mutex};

use eframe::egui::{self, load::SizeHint, load::TexturePoll, Align2, Color32, FontId, Rect, Stroke, TextureOptions};
use gc_git::Oid;
use sha2::{Digest, Sha256};

const WORKERS: usize = 4;

/// (email, URL, whether to write it to disk)
type Resolved = (String, Option<String>, bool);

struct Request {
    email: String,
    sha: Oid,
    github: Option<(String, String)>,
    profile: Option<String>,
}

pub struct Avatars {
    /// `None`: no photo for this email (initials are used).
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

    /// GitHub details and profile token for the repository drawn in this frame.
    pub fn set_context(&mut self, github: Option<(String, String)>, profile: Option<String>) {
        (self.github, self.profile) = (github, profile);
    }

    /// Returns the URL if it is ready; otherwise queues the lookup.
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

    /// Takes the finished lookups and writes the permanent ones to disk.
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
    // v2: the old cache never tried GitHub, because of Gravatar results stored permanently while there was no token.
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
                // The lock is held only while taking the next request; the lookups run in parallel.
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

/// `(url, whether to write it to disk)`. After a network error the result isn't made permanent; it is tried again at
/// the next start.
fn resolve(req: &Request) -> (Option<String>, bool) {
    if let Some(url) = noreply_url(&req.email) {
        return (Some(url), true);
    }
    // Gravatar is stored permanently only if GitHub said "this email doesn't belong to an account"; if GitHub
    // couldn't be asked (a repository elsewhere, a network error, the rate limit without a token) it is tried again
    // at the next start.
    // Zero SHA: a person without a commit (co-author); the commit API returns only the main author, so they are
    // looked up by email in the public commits on GitHub.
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

/// `123+username@users.noreply.github.com` → GitHub avatar.
fn noreply_url(email: &str) -> Option<String> {
    let local = email.strip_suffix("@users.noreply.github.com")?;
    Some(match local.split_once('+') {
        Some((id, _)) if id.chars().all(|c| c.is_ascii_digit()) => format!("https://avatars.githubusercontent.com/u/{id}?s=64&v=4"),
        _ => format!("https://github.com/{local}.png?size=64"),
    })
}

fn gravatar_url(email: &str) -> String {
    let hash: String = Sha256::digest(email.as_bytes()).iter().map(|b| format!("{b:02x}")).collect();
    // d=404: an error is returned when there is no photo, and we fall back to the initials.
    format!("{}/avatar/{hash}?s=64&d=404", crate::system::gravatar())
}

/// Avatar of the commit's GitHub user; `Ok(None)` if the email doesn't belong to an account.
/// Without a token it works only for public repositories, at 60 requests per hour.
fn github_avatar(owner: &str, repo: &str, sha: Oid, token: Option<&str>) -> Result<Option<String>, ()> {
    let url = format!("{}/repos/{owner}/{repo}/commits/{sha}", crate::system::github_api());
    let mut resp = crate::github::headers(crate::github::api().get(&url), token).call().map_err(drop)?;
    // No access or a temporary error: don't treat it as a final result, try again at the next start.
    if resp.status() != 200 {
        return Err(());
    }
    let json: serde_json::Value = resp.body_mut().read_json().map_err(drop)?;
    Ok(json["author"]["avatar_url"].as_str().map(|u| format!("{u}&s=64")))
}

/// Author avatar of a public GitHub commit written with this email; `Ok(None)` if there is none.
fn github_avatar_by_email(email: &str, token: Option<&str>) -> Result<Option<String>, ()> {
    let url = format!("{}/search/commits?q=author-email:{}&per_page=1", crate::system::github_api(), email.replace('+', "%2B"));
    let mut resp = crate::github::headers(crate::github::api().get(&url), token).call().map_err(drop)?;
    if resp.status() != 200 {
        return Err(());
    }
    let json: serde_json::Value = resp.body_mut().read_json().map_err(drop)?;
    Ok(json["items"][0]["author"]["avatar_url"].as_str().map(|u| format!("{u}&s=64")))
}

/// Round avatar; initials on a colored circle when the image isn't ready or doesn't exist.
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

/// Avatar with a ring (graph node): the outer ring has the lane color.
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
        // The example documented by Gravatar: SHA-256("test@example.com")
        assert!(gravatar_url("test@example.com").contains("973dfe463ec85785f5f95af5ba3906eedb2d931c24e69824a89ea65dba4e813b"));
    }
}
