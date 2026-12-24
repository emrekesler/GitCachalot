//! Import from GitKraken: open tabs, recent repositories and git identity of each profile.
//! Tokens are not imported, because GitKraken stores them encrypted; they are entered in the profile settings.
//!
//! Data: `<data directory>/profiles/<guid>/profile` (JSON) and `.../localRepoCache` (JSON).

use std::path::{Path, PathBuf};

use serde::Deserialize;

use crate::profile::Profile;
use crate::tf;

const MAX_RECENT: usize = 30;

#[derive(Debug, Clone)]
pub struct GkProfile {
    pub name: String,
    pub git_name: String,
    pub git_email: String,
    pub tabs: Vec<PathBuf>,
    pub active_tab: usize,
    pub recent: Vec<PathBuf>,
}

/// Windows: `%APPDATA%\.gitkraken`, macOS/Linux: `~/.gitkraken`.
pub fn data_dir() -> Option<PathBuf> {
    let base = if cfg!(windows) { crate::system::config_dir() } else { crate::system::home_dir() };
    Some(base?.join(".gitkraken")).filter(|d| d.join("profiles").is_dir())
}

pub fn load(dir: &Path) -> Result<Vec<GkProfile>, String> {
    let entries = std::fs::read_dir(dir.join("profiles")).map_err(|e| e.to_string())?;
    let mut out = Vec::new();
    for entry in entries.flatten() {
        let p = entry.path();
        let Ok(profile) = std::fs::read_to_string(p.join("profile")) else { continue };
        let cache = std::fs::read_to_string(p.join("localRepoCache")).ok();
        out.push(parse(&profile, cache.as_deref())?);
    }
    out.sort_by(|a, b| a.name.cmp(&b.name));
    Ok(out)
}

#[derive(Deserialize, Default)]
#[serde(default, rename_all = "camelCase")]
struct RawProfile {
    profile_name: String,
    user_name: String,
    user_email: String,
    tab_info: RawTabInfo,
}

#[derive(Deserialize, Default)]
#[serde(default, rename_all = "camelCase")]
struct RawTabInfo {
    selected_tab_id: String,
    tabs: Vec<RawTab>,
}

#[derive(Deserialize, Default)]
#[serde(default, rename_all = "camelCase")]
struct RawTab {
    id: String,
    #[serde(rename = "type")]
    kind: String,
    repo_path: String,
}

#[derive(Deserialize, Default)]
#[serde(default, rename_all = "camelCase")]
struct RawCache {
    local_repo_cache: Vec<String>,
}

fn parse(profile_json: &str, cache_json: Option<&str>) -> Result<GkProfile, String> {
    let raw: RawProfile = serde_json::from_str(profile_json).map_err(|e| tf!("Couldn't read the GitKraken profile: {e}", e))?;
    let repo_tabs: Vec<&RawTab> = raw.tab_info.tabs.iter().filter(|t| t.kind == "REPO" && !t.repo_path.is_empty()).collect();
    let tabs: Vec<PathBuf> = repo_tabs.iter().map(|t| normalize(&t.repo_path)).collect();
    let active_tab = repo_tabs.iter().position(|t| t.id == raw.tab_info.selected_tab_id).unwrap_or(0);
    let cache: RawCache = cache_json.and_then(|c| serde_json::from_str(c).ok()).unwrap_or_default();

    // Open tabs first, then GitKraken's list of recent repositories; no duplicates.
    let mut recent: Vec<PathBuf> = Vec::new();
    for p in tabs.iter().cloned().chain(cache.local_repo_cache.iter().map(|s| normalize(s))) {
        if !recent.contains(&p) {
            recent.push(p);
        }
    }
    recent.truncate(MAX_RECENT);

    Ok(GkProfile {
        name: if raw.profile_name.is_empty() { "GitKraken".into() } else { raw.profile_name },
        git_name: raw.user_name,
        git_email: raw.user_email,
        tabs,
        active_tab,
        recent,
    })
}

/// `C:/x/repo/.git` or `C:/x/repo/` → `C:\x\repo`, with the platform's separator.
fn normalize(path: &str) -> PathBuf {
    let p = path.trim();
    let p = p.strip_suffix("/.git").or_else(|| p.strip_suffix("\\.git")).unwrap_or(p);
    let p = p.trim_end_matches(['/', '\\']);
    PathBuf::from(if cfg!(windows) { p.replace('/', "\\") } else { p.to_owned() })
}

/// Matches the names "Work"/"İş" and "Personal"/"Kişisel"; `None` (skip) if there is no match.
pub fn guess_target(gk_name: &str, profiles: &[Profile]) -> Option<usize> {
    const GROUPS: [&[&str]; 2] = [&["work", "iş", "is"], &["personal", "kişisel", "kisisel"]];
    // 'İ'.to_lowercase() gives "i̇" (with a combining dot); replace it with a plain 'i' first so that Turkish names
    // match.
    let words = |s: &str| -> Vec<String> {
        s.replace('İ', "i").to_lowercase().split(|c: char| !c.is_alphanumeric()).map(str::to_owned).collect()
    };
    let in_group = |s: &str, g: &[&str]| words(s).iter().any(|w| g.contains(&w.as_str()));
    let group = GROUPS.iter().find(|g| in_group(gk_name, g))?;
    profiles.iter().position(|p| in_group(&p.name, group))
}

/// Takes the tabs and the list from GitKraken; doesn't overwrite a git identity that is already filled in.
pub fn apply(gk: &GkProfile, p: &mut Profile) {
    p.open_repos = gk.tabs.clone();
    p.active_tab = gk.active_tab;
    p.recent_repos = gk.recent.clone();
    if p.git_name.is_empty() {
        p.git_name = gk.git_name.clone();
    }
    if p.git_email.is_empty() {
        p.git_email = gk.git_email.clone();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_tabs_recent_and_identity() {
        let profile = r#"{"profileName":"Ali (Work)","userName":"Ali","userEmail":"ali@x.com",
            "tabInfo":{"selectedTabId":"b","tabs":[
                {"id":"n","type":"NEW"},
                {"id":"a","type":"REPO","repoPath":"C:/p/one/"},
                {"id":"b","type":"REPO","repoPath":"C:/p/two/"}]}}"#;
        let cache = r#"{"localRepoCache":["C:/p/two/.git","C:/p/three/.git"]}"#;
        let gk = parse(profile, Some(cache)).unwrap();
        assert_eq!(gk.tabs, vec![normalize("C:/p/one"), normalize("C:/p/two")]);
        assert_eq!(gk.active_tab, 1);
        assert_eq!(gk.recent, vec![normalize("C:/p/one"), normalize("C:/p/two"), normalize("C:/p/three")]);
        assert_eq!((gk.git_name.as_str(), gk.git_email.as_str()), ("Ali", "ali@x.com"));
    }

    #[test]
    fn guesses_profile_by_name() {
        let p = |n: &str| Profile { name: n.into(), ..Default::default() };
        let ours = [p("İş"), p("Kişisel")];
        assert_eq!(guess_target("Emre Kesler (Work)", &ours), Some(0));
        assert_eq!(guess_target("Emre Kesler (Personal)", &ours), Some(1));
        assert_eq!(guess_target("Default Profile", &ours), None);
    }
}
