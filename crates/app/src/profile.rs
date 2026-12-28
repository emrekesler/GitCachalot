//! Profiles: each one has its own git identity, GitHub account and open repository tabs.
//! Settings are in `<config_dir>/GitCachalot/config.toml`, tokens in the operating system's credential store (Windows
//! Credential Manager, macOS Keychain, Linux Secret Service).

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::i18n::{t, Lang};
use crate::system;
use crate::tf;

const KEYRING_SERVICE: &str = "GitCachalot";

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Profile {
    /// Key that never changes (the token is stored under this id).
    pub id: String,
    pub name: String,
    pub git_name: String,
    pub git_email: String,
    pub github_user: String,
    pub github_oauth: bool,
    pub bitbucket_email: String,
    pub bitbucket_name: String,
    /// Display name and avatar of the connected GitHub account (filled in when the token is verified in
    /// Integrations).
    pub github_name: String,
    pub github_avatar: String,
    /// The account's verified emails; the commit identity is chosen from these.
    pub github_emails: Vec<String>,
    /// If empty, the system's ssh configuration is used.
    pub ssh_key: String,
    pub open_repos: Vec<PathBuf>,
    pub active_tab: usize,
    /// The "Recent" list on the start page, newest first.
    pub recent_repos: Vec<PathBuf>,
}

impl Profile {
    pub fn has_bitbucket(&self) -> bool {
        !self.bitbucket_name.is_empty() || !self.bitbucket_email.is_empty()
    }
}

const MAX_RECENT: usize = 30;

impl Profile {
    pub fn remember(&mut self, path: PathBuf) {
        self.recent_repos.retain(|p| *p != path);
        self.recent_repos.insert(0, path);
        self.recent_repos.truncate(MAX_RECENT);
    }
}

/// A folder and the repositories below it; listed on the start page as a group that opens and closes.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Workspace {
    pub name: String,
    pub folder: PathBuf,
    /// Visible only in this profile; in all profiles if `None`.
    pub profile: Option<String>,
    pub collapsed: bool,
}

impl Workspace {
    pub fn visible_in(&self, profile_id: &str) -> bool {
        self.profile.as_deref().is_none_or(|p| p == profile_id)
    }
}

/// UI preferences kept when the app is reopened (shared by all profiles).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct UiState {
    /// Closed panel sections (`sec:pr`, `sec:stash`, `sec:u` …); the same in every repository.
    pub collapsed_sections: Vec<String>,
    /// Closed branch folders per repository (`local/feature`, `rem:origin/…`); the key is the repository path.
    pub collapsed_folders: std::collections::BTreeMap<String, Vec<String>>,
    /// Whether the commit's file list is shown as flat paths (the default is a tree).
    pub path_view: bool,
    /// The diff view chosen last: whether it is File View, and whether it is side by side.
    pub diff_full_file: bool,
    pub diff_split: bool,
    /// Whether to hide whitespace differences in the diff.
    pub diff_ignore_ws: bool,
    /// The choice between the classic avatar graph and the new branch graph.
    pub classic_graph: bool,
    /// Heights of the left panel's sections set by dragging the separators (LOCAL, REMOTE, STASHES, PULL REQUESTS); 0
    /// = not set (a TOML array can't hold an empty value).
    pub section_heights: [f32; 4],
    /// The same for TAGS and WORKTREES. A separate field: a longer `section_heights` could not be read
    /// by older versions, nor the saved four by this one.
    pub more_section_heights: [f32; 2],
    /// Sidebar sections in the order the user dragged them into (`sec:local`, `sec:tag` …); empty is the default.
    pub section_order: Vec<String>,
    /// Manually set column widths in the commit list (refs, graph, author, date, sha); 0 = automatic.
    #[serde(default)]
    pub graph_columns: [f32; 5],
}

impl Default for UiState {
    fn default() -> Self {
        // STASHES is closed by default; it sits in the stack at the bottom, like in GitKraken.
        Self { collapsed_sections: vec!["sec:stash".into()], collapsed_folders: Default::default(), path_view: false, diff_full_file: false, diff_split: true, diff_ignore_ws: false, classic_graph: false, section_heights: [0.0; 4], more_section_heights: [0.0; 2], section_order: Vec::new(), graph_columns: [0.0; 5] }
    }
}

impl UiState {
    /// Is this a key to keep: sections and branch folders (not the file tree folders, which belong to one commit)?
    pub fn is_section(key: &str) -> bool {
        key.starts_with("sec:")
    }

    pub fn is_folder(key: &str) -> bool {
        key.starts_with("local/") || key.starts_with("rem:")
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Config {
    pub active: usize,
    pub profiles: Vec<Profile>,
    #[serde(default)]
    pub workspaces: Vec<Workspace>,
    #[serde(default)]
    pub ui: UiState,
    /// Interface language; the operating system's language if `None`.
    #[serde(default)]
    pub language: Option<Lang>,
    /// Theme name (built in, or a file in the themes folder); Studio Light if `None`.
    #[serde(default)]
    pub theme: Option<String>,
    /// Minutes between background fetches of the open repo; 0 turns them off.
    #[serde(default = "auto_fetch_default")]
    pub auto_fetch_minutes: u32,
    /// Rebase suggestions already made.
    #[serde(default)]
    pub rebase_asked: crate::rebase_guard::AskedMap,
    /// Commit messages being written, per repository folder.
    #[serde(default)]
    pub drafts: std::collections::BTreeMap<String, crate::draft::Draft>,
    /// What draws the window; read before the rest, see `graphics`.
    #[serde(default)]
    pub graphics: crate::graphics::Choice,
}

fn auto_fetch_default() -> u32 {
    5
}

impl Default for Config {
    fn default() -> Self {
        let p = |id: &str, name: &str| Profile { id: id.into(), name: name.into(), ..Default::default() };
        Self { active: 0, profiles: vec![p("work", t("Work")), p("personal", t("Personal"))], workspaces: Vec::new(), ui: UiState::default(), language: None, theme: None, auto_fetch_minutes: auto_fetch_default(), rebase_asked: Default::default(), drafts: Default::default(), graphics: Default::default() }
    }
}

impl Config {
    pub fn path() -> Option<PathBuf> {
        Some(system::config_dir()?.join("GitCachalot").join("config.toml"))
    }

    /// Nothing was ever saved: the app has just been installed.
    pub fn is_first_start() -> bool {
        Self::path().is_some_and(|p| !p.exists())
    }

    /// The settings and a warning to show the user (if any).
    pub fn load() -> (Self, Option<String>) {
        match Self::path() {
            Some(p) => Self::load_from(&p),
            None => (Config::default(), None),
        }
    }

    /// An unreadable file must not be silently overwritten with the defaults: it is first kept as `.bak`.
    fn load_from(path: &Path) -> (Self, Option<String>) {
        let text = match std::fs::read_to_string(path) {
            Ok(t) => t,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return (Config::default(), None),
            Err(e) => return (Config::default(), Some(tf!("Couldn't read the settings: {e}", e))),
        };
        match toml::from_str::<Config>(&text) {
            Ok(cfg) if !cfg.profiles.is_empty() => (cfg, None),
            result => {
                let bak = path.with_extension("toml.bak");
                let why = result.err().map_or(t("no profiles").to_owned(), |e| e.message().to_owned());
                let note = match std::fs::copy(path, &bak) {
                    Ok(_) => tf!("The settings file is broken ({why}); opened with defaults and kept the old file as {bak}", why, bak = bak.display()),
                    Err(e) => tf!("The settings file is broken ({why}) and couldn't be backed up: {e}", why, e),
                };
                (Config::default(), Some(note))
            }
        }
    }

    pub fn save(&self) -> Result<(), String> {
        self.save_to(&Self::path().ok_or(t("config folder not found"))?)
    }

    /// Writes to a temporary file first and then moves it into place: if writing is interrupted, the old file stays
    /// intact.
    fn save_to(&self, path: &Path) -> Result<(), String> {
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
        }
        let text = toml::to_string_pretty(self).map_err(|e| e.to_string())?;
        let tmp = path.with_extension("toml.tmp");
        std::fs::write(&tmp, text).map_err(|e| e.to_string())?;
        std::fs::rename(&tmp, path).map_err(|e| e.to_string())
    }

    pub fn profile(&self) -> &Profile {
        &self.profiles[self.active.min(self.profiles.len() - 1)]
    }

    pub fn profile_mut(&mut self) -> &mut Profile {
        let i = self.active.min(self.profiles.len() - 1);
        &mut self.profiles[i]
    }

    /// A profile id that isn't in use.
    pub fn new_profile_id(&self) -> String {
        (1..).map(|n| format!("profile-{n}")).find(|id| self.profiles.iter().all(|p| p.id != *id)).expect("sonsuz aralık")
    }
}

#[cfg_attr(test, allow(dead_code))]
fn entry(user: &str) -> Result<keyring::Entry, String> {
    keyring::Entry::new(KEYRING_SERVICE, user).map_err(|e| e.to_string())
}

pub fn token_get(profile_id: &str) -> Option<String> {
    system::read_token(&format!("github:{profile_id}"))
}

/// An empty token deletes the entry.
pub fn token_set(profile_id: &str, token: &str) -> Result<(), String> {
    system::store_token(&format!("github:{profile_id}"), token)
}

pub fn bitbucket_token(id: &str) -> Option<String> {
    system::read_token(&format!("bitbucket:{id}"))
}

pub fn save_bitbucket_token(id: &str, token: &str) -> Result<(), String> {
    system::store_token(&format!("bitbucket:{id}"), token)
}

/// Windows caps one credential at 2560 bytes. Longer OAuth grants are split over numbered entries
/// in slot `a` or `b`; the main entry then holds `gc-parts-v1:<slot>:<count>`.
#[cfg(windows)]
mod parts {
    use super::{delete, entry};

    pub const PREFIX: &str = "gc-parts-v1:";
    pub const LIMIT: usize = 2560;
    // More than the 32 KiB sign-in reply limit needs.
    const MAX: usize = 16;

    fn name(user: &str, slot: &str, i: usize) -> String {
        format!("{user}:{slot}{i}")
    }

    pub fn read(user: &str, header: &[u8]) -> Option<Vec<u8>> {
        let (slot, count) = std::str::from_utf8(header).ok()?.strip_prefix(PREFIX)?.split_once(':')?;
        let mut all = Vec::new();
        for i in 0..count.parse().ok()? {
            all.extend(entry(&name(user, slot, i)).ok()?.get_secret().ok()?);
        }
        Some(all)
    }

    /// Fills the unused slot before switching the main entry, so readers and failed writes keep the old grant.
    pub fn store(user: &str, token: &str) -> Result<(), String> {
        let chunks = token.as_bytes().chunks(LIMIT);
        let count = chunks.len();
        if count > MAX {
            return Err(crate::i18n::t("couldn't open the credential store").into());
        }
        let main = entry(user)?;
        let in_a = main.get_secret().is_ok_and(|h| h.starts_with(format!("{PREFIX}a:").as_bytes()));
        let slot = if in_a { "b" } else { "a" };
        for (i, chunk) in chunks.enumerate() {
            entry(&name(user, slot, i))?.set_secret(chunk).map_err(|e| e.to_string())?;
        }
        main.set_secret(format!("{PREFIX}{slot}:{count}").as_bytes()).map_err(|e| e.to_string())
    }

    pub fn clear(user: &str) -> Result<(), String> {
        for slot in ["a", "b"] {
            for i in 0..MAX {
                delete(&name(user, slot, i))?;
            }
        }
        Ok(())
    }
}

#[cfg_attr(test, allow(dead_code))]
pub fn read_token(user: &str) -> Option<String> {
    let e = entry(user).ok()?;
    // Windows passwords are UTF-16. Store the longer access + refresh pair as UTF-8.
    #[cfg(windows)]
    {
        let mut bytes = e.get_secret().ok()?;
        if bytes.starts_with(parts::PREFIX.as_bytes()) {
            bytes = parts::read(user, &bytes)?;
        }
        if bytes.starts_with(crate::oauth::PREFIX.as_bytes()) {
            return String::from_utf8(bytes).ok();
        }
        if !bytes.len().is_multiple_of(2) || bytes.is_empty() { return None; }
        let units: Vec<_> = bytes.as_chunks::<2>().0.iter().copied().map(u16::from_le_bytes).collect();
        String::from_utf16(&units).ok()
    }
    #[cfg(not(windows))]
    e.get_password().ok().filter(|t| !t.is_empty())
}

#[cfg_attr(test, allow(dead_code))]
fn delete(user: &str) -> Result<(), String> {
    match entry(user)?.delete_credential() {
        Ok(()) | Err(keyring::Error::NoEntry) => Ok(()),
        Err(e) => Err(e.to_string()),
    }
}

#[cfg_attr(test, allow(dead_code))]
pub fn store_token(user: &str, token: &str) -> Result<(), String> {
    #[cfg(windows)]
    if token.starts_with(crate::oauth::PREFIX) && token.len() > parts::LIMIT {
        return parts::store(user, token);
    }
    if token.is_empty() {
        delete(user)?;
    } else {
        let e = entry(user)?;
        #[cfg(windows)]
        let saved = if token.starts_with(crate::oauth::PREFIX) { e.set_secret(token.as_bytes()) } else { e.set_password(token) };
        #[cfg(not(windows))]
        let saved = e.set_password(token);
        saved.map_err(|e| e.to_string())?;
    }
    #[cfg(windows)]
    parts::clear(user)?;
    Ok(())
}

/// Name, as shown to the user, of the place where the tokens are stored.
pub const KEYSTORE: &str = if cfg!(windows) {
    "Windows Credential Manager"
} else if cfg!(target_os = "macos") {
    "macOS Keychain"
} else {
    "Secret Service (GNOME Keyring / KWallet)"
};

#[cfg(test)]
mod tests {
    use super::{Config, UiState};

    #[cfg(windows)]
    #[test]
    fn long_oauth_grants_fit_in_the_windows_credential_store() {
        use super::{entry, read_token, store_token};
        let user = format!("test:{}", std::process::id());
        let long = |c: &str, n| format!("{}{}", crate::oauth::PREFIX, c.repeat(n));
        // Growing, rotating, shrinking, a manual token, then disconnect.
        let results: Vec<_> = [long("x", 9000), long("y", 6000), long("z", 7000), long("s", 10), "manual".into(), long("w", 3000), String::new()]
            .into_iter()
            .map(|token| (store_token(&user, &token), read_token(&user), token))
            .collect();
        let left = ["a0", "a1", "b0", "b1"].iter().any(|p| entry(&format!("{user}:{p}")).unwrap().get_secret().is_ok());
        for (saved, back, token) in results {
            saved.unwrap();
            assert_eq!(back.unwrap_or_default(), token);
        }
        assert!(!left);
    }

    #[test]
    fn graph_choice_survives_restart_and_old_settings_still_load() {
        let mut ui: UiState = toml::from_str("diff_split = false").unwrap();
        assert!(!ui.classic_graph && !ui.diff_split);
        assert_eq!(ui.graph_columns, [0.0; 5]);
        assert!(ui.section_order.is_empty());
        ui.section_order = vec!["sec:tag".into(), "sec:local".into()];
        ui.more_section_heights = [180.0, 0.0];
        ui.classic_graph = true;
        ui.graph_columns = [120.0, 0.0, 88.0, 170.0, 16.0];
        ui.collapsed_folders.insert("repo".into(), vec!["local/fix/calendar".into(), "rem:origin/feature".into()]);
        let saved = toml::to_string(&ui).unwrap();
        assert_eq!(toml::from_str::<UiState>(&saved).unwrap(), ui);
    }

    #[test]
    fn broken_config_is_backed_up_and_save_replaces_atomically() {
        let dir = std::env::temp_dir().join(format!("gc_cfg_test_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("config.toml");

        assert!(Config::load_from(&path).1.is_none(), "dosya yoksa uyarı olmamalı");

        std::fs::write(&path, "active = \"bozuk").unwrap();
        let (cfg, warn) = Config::load_from(&path);
        assert!(warn.is_some());
        assert_eq!(std::fs::read_to_string(dir.join("config.toml.bak")).unwrap(), "active = \"bozuk");

        let mut cfg = cfg;
        let old: Config = toml::from_str("active = 0\nprofiles = []").unwrap();
        assert_eq!(old.auto_fetch_minutes, 5, "settings saved before this option existed");
        cfg.auto_fetch_minutes = 0;
        cfg.profiles[0].name = "Kayıtlı".into();
        cfg.save_to(&path).unwrap();
        assert!(!dir.join("config.toml.tmp").exists());
        let (back, warn) = Config::load_from(&path);
        assert!(warn.is_none());
        assert_eq!((back.profiles[0].name.as_str(), back.auto_fetch_minutes), ("Kayıtlı", 0));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
