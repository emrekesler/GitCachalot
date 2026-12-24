//! Finds the repositories below a workspace folder. Only `.git/HEAD` and `.git/config` are read, without opening
//! libgit2; it is fast even with hundreds of repositories and runs in the background.

use std::path::{Path, PathBuf};

#[derive(Debug, Clone)]
pub struct RepoInfo {
    pub path: PathBuf,
    pub name: String,
    /// Owner of origin (or of the first remote if there is none): `github.com/acme/web` → `acme`.
    pub owner: Option<String>,
    /// The checked-out branch; the short SHA if detached.
    pub branch: Option<String>,
}

/// How deep to go: `folder/repo` and `folder/group/repo`.
const MAX_DEPTH: usize = 2;
const SKIP: [&str; 4] = ["node_modules", "target", "bin", "obj"];

pub fn scan(folder: &Path) -> Vec<RepoInfo> {
    let mut out = Vec::new();
    walk(folder, 1, &mut out);
    out.sort_by_key(|r| r.name.to_lowercase());
    out
}

fn walk(dir: &Path, depth: usize, out: &mut Vec<RepoInfo>) {
    let Ok(entries) = std::fs::read_dir(dir) else { return };
    for e in entries.flatten() {
        let name = e.file_name().to_string_lossy().into_owned();
        if name.starts_with('.') || SKIP.contains(&name.as_str()) || !e.file_type().is_ok_and(|t| t.is_dir()) {
            continue;
        }
        let path = e.path();
        match git_dir(&path) {
            Some(gd) => out.push(info(path, name, &gd)),
            None if depth < MAX_DEPTH => walk(&path, depth + 1, out),
            None => {}
        }
    }
}

/// The `.git` folder, or the place the `gitdir: …` file of a worktree/submodule points to.
fn git_dir(repo: &Path) -> Option<PathBuf> {
    let dot = repo.join(".git");
    if dot.is_dir() {
        return Some(dot);
    }
    let text = std::fs::read_to_string(&dot).ok()?;
    let target = PathBuf::from(text.trim().strip_prefix("gitdir:")?.trim());
    Some(if target.is_absolute() { target } else { repo.join(target) })
}

fn info(path: PathBuf, name: String, git_dir: &Path) -> RepoInfo {
    // In worktrees the config is in the common directory.
    let common = std::fs::read_to_string(git_dir.join("commondir")).map_or_else(|_| git_dir.to_path_buf(), |c| git_dir.join(c.trim()));
    let branch = std::fs::read_to_string(git_dir.join("HEAD")).ok().and_then(|h| parse_head(&h));
    let owner = std::fs::read_to_string(common.join("config")).ok().and_then(|c| remote_url(&c)).and_then(|u| url_owner(&u));
    RepoInfo { path, name, owner, branch }
}

fn parse_head(head: &str) -> Option<String> {
    let head = head.trim();
    match head.strip_prefix("ref:") {
        Some(r) => Some(r.trim().strip_prefix("refs/heads/").unwrap_or(r.trim()).to_owned()),
        None => head.get(..7).map(str::to_owned),
    }
}

/// The url under `[remote "origin"]`; that of the first remote if there is no origin.
fn remote_url(config: &str) -> Option<String> {
    let (mut section, mut first, mut origin) = (String::new(), None, None);
    for line in config.lines().map(str::trim) {
        if line.starts_with('[') {
            section = line.to_owned();
            continue;
        }
        let Some((key, value)) = line.split_once('=') else { continue };
        if key.trim() != "url" || !section.starts_with("[remote ") {
            continue;
        }
        let value = value.trim().to_owned();
        if section == "[remote \"origin\"]" {
            origin = Some(value);
        } else if first.is_none() {
            first = Some(value);
        }
    }
    origin.or(first)
}

/// Owner/organization in a remote's address: https, `git@host:owner/repo` and Azure DevOps (`org/project/_git/repo`).
pub fn url_owner(url: &str) -> Option<String> {
    let rest = match url.split_once("://") {
        Some(("file", _)) => return None,
        Some((_, r)) => r.split_once('/')?.1,
        // `C:/…` is a local path, not `host:owner/repo`.
        None => match url.split_once(':')? {
            (drive, _) if drive.len() == 1 => return None,
            (_, r) => r,
        },
    };
    let parts: Vec<&str> = rest.trim_end_matches('/').split('/').filter(|s| !s.is_empty()).collect();
    if let Some(i) = parts.iter().position(|p| *p == "_git") {
        return parts.first().filter(|_| i > 0).map(|s| (*s).to_owned());
    }
    (parts.len() >= 2).then(|| parts[parts.len() - 2].to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn owner_from_remote_forms() {
        assert_eq!(url_owner("https://github.com/dm-yazilim/fast.git").as_deref(), Some("dm-yazilim"));
        assert_eq!(url_owner("git@github.com:hurriyet-software/core.git").as_deref(), Some("hurriyet-software"));
        assert_eq!(url_owner("ssh://git@github.com/acme/web").as_deref(), Some("acme"));
        assert_eq!(url_owner("https://dev.azure.com/org/proje/_git/repo").as_deref(), Some("org"));
        assert_eq!(url_owner("https://gitlab.com/grup/alt/repo.git").as_deref(), Some("alt"));
        assert_eq!(url_owner("/yerel/yol"), None);
        assert_eq!(url_owner("C:/repos/bare/proj.git"), None);
        assert_eq!(url_owner("file:///C:/repos/bare/proj.git"), None);
    }

    #[test]
    fn head_and_remote_parsing() {
        assert_eq!(parse_head("ref: refs/heads/feature/PVF-2418\n").as_deref(), Some("feature/PVF-2418"));
        assert_eq!(parse_head("0123456789abcdef\n").as_deref(), Some("0123456"));
        let cfg = "[core]\n\tbare = false\n[remote \"upstream\"]\n\turl = https://github.com/a/b.git\n[remote \"origin\"]\n\turl = git@github.com:c/d.git\n";
        assert_eq!(remote_url(cfg).as_deref(), Some("git@github.com:c/d.git"));
    }

    #[test]
    fn scans_nested_repos_and_skips_others() {
        let root = std::env::temp_dir().join(format!("gc_ws_test_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        for d in ["b-repo/.git", "grup/A-repo/.git", "bos", "node_modules/x/.git"] {
            std::fs::create_dir_all(root.join(d)).unwrap();
        }
        std::fs::write(root.join("b-repo/.git/HEAD"), "ref: refs/heads/main\n").unwrap();
        let names: Vec<String> = scan(&root).into_iter().map(|r| r.name).collect();
        assert_eq!(names, vec!["A-repo", "b-repo"]);
        let _ = std::fs::remove_dir_all(&root);
    }
}
