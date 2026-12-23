//! Linked worktrees: listing them and checking what removing one would lose.

use std::path::{Path, PathBuf};

use git2::{Oid, Repository};

use crate::cli::{run, GitEnv};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Worktree {
    pub path: PathBuf,
    pub head: Option<Oid>,
    /// `None`: detached HEAD.
    pub branch: Option<String>,
    /// The original checkout; it can't be removed.
    pub main: bool,
    /// The one this snapshot was loaded from.
    pub current: bool,
    pub locked: bool,
    /// Its folder is gone.
    pub missing: bool,
}

impl Worktree {
    pub fn folder_name(&self) -> String {
        self.path.file_name().map_or_else(|| self.path.to_string_lossy().into_owned(), |n| n.to_string_lossy().into_owned())
    }
}

/// What removing a worktree would delete for good.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct WorktreeRemoval {
    /// Uncommitted and untracked entries; `None`: couldn't be checked.
    pub changes: Option<usize>,
    /// Ignored files and folders (`.env`, `target/`): git deletes them without asking.
    pub ignored: Vec<String>,
    /// Detached HEAD with commits that no branch or tag holds.
    pub orphaned: bool,
}

fn git_output(dir: &Path, args: &[&str]) -> Option<String> {
    let mut cmd = GitEnv::default().command(dir, false);
    cmd.args(args);
    run(cmd, None).ok().filter(|o| o.ok).map(|o| o.stdout)
}

/// Empty when there are no linked worktrees, so ordinary repositories don't pay for a git process.
pub(crate) fn load_worktrees(repo: &Repository, workdir: &Path) -> Vec<Worktree> {
    // A linked worktree's git dir names the shared one in `commondir`.
    let common = std::fs::read_to_string(repo.path().join("commondir"))
        .map_or_else(|_| repo.path().to_path_buf(), |c| repo.path().join(c.trim()));
    if !common.join("worktrees").is_dir() {
        return Vec::new();
    }
    let Some(text) = git_output(workdir, &["worktree", "list", "--porcelain"]) else { return Vec::new() };
    let here = workdir.canonicalize().ok();
    let mut list = parse(&text);
    for w in &mut list {
        w.missing |= !w.path.is_dir();
        w.current = here.is_some() && w.path.canonicalize().ok() == here;
    }
    if list.iter().all(|w| w.main) {
        list.clear();
    }
    list
}

/// `git worktree list --porcelain`: blocks separated by blank lines, the main worktree first.
fn parse(text: &str) -> Vec<Worktree> {
    let mut out: Vec<Worktree> = Vec::new();
    let mut first = true;
    let mut open = false;
    for line in text.lines() {
        let (key, value) = line.split_once(' ').unwrap_or((line, ""));
        match key {
            "worktree" => {
                // Git writes `C:/x` on Windows; other programs want its own separators.
                let path = Path::new(value).components().collect();
                out.push(Worktree { path, head: None, branch: None, main: first, current: false, locked: false, missing: false });
                (first, open) = (false, true);
            }
            "" => open = false,
            _ if !open => {}
            // A bare main repository has no checkout to show.
            "bare" => {
                out.pop();
                open = false;
            }
            key => {
                let Some(w) = out.last_mut() else { continue };
                match key {
                    "HEAD" => w.head = Oid::from_str(value).ok().filter(|id| !id.is_zero()),
                    "branch" => w.branch = Some(value.strip_prefix("refs/heads/").unwrap_or(value).to_owned()),
                    "locked" => w.locked = true,
                    "prunable" => w.missing = true,
                    _ => {}
                }
            }
        }
    }
    out
}

/// `repo` is any other checkout of the same repository.
pub fn worktree_removal(repo: &Path, w: &Worktree) -> WorktreeRemoval {
    let orphaned = w.branch.is_none()
        && w.head.is_some_and(|id| {
            git_output(repo, &["for-each-ref", "--count=1", "--contains", &id.to_string()]).is_none_or(|out| out.trim().is_empty())
        });
    let mut out = WorktreeRemoval { orphaned, ..Default::default() };
    if !w.path.exists() {
        out.changes = Some(0);
        return out;
    }
    let args = ["status", "--porcelain", "-z", "--no-renames", "--ignored", "--untracked-files=normal"];
    if let Some(status) = git_output(&w.path, &args) {
        let mut changes = 0;
        for entry in status.split('\0').filter(|e| !e.is_empty()) {
            match entry.strip_prefix("!! ") {
                Some(path) => out.ignored.push(path.to_owned()),
                None => changes += 1,
            }
        }
        out.changes = Some(changes);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{load, run_op, Op};

    #[test]
    fn parses_porcelain_output() {
        let id = "1234567890123456789012345678901234567890";
        let text = format!(
            "worktree /r/main\nHEAD {id}\nbranch refs/heads/main\n\n\
             worktree /r/with space\nHEAD {id}\ndetached\nlocked on a usb disk\n\n\
             worktree /r/gone\nHEAD {id}\nbranch refs/heads/feature/x\nprunable gitdir file points to non-existent location\n"
        );
        let list = parse(&text);
        assert_eq!(list.len(), 3);
        assert!(list[0].main && list[0].branch.as_deref() == Some("main"));
        assert_eq!(list[1].path, Path::new("/r/with space"));
        assert!(list[1].locked && list[1].branch.is_none() && !list[1].main);
        assert!(list[2].missing && list[2].branch.as_deref() == Some("feature/x"));
        // A bare repository is not a worktree one can open; its linked ones are not "main".
        let bare = parse(&format!("worktree /r/bare.git\nbare\n\nworktree /r/a\nHEAD {id}\nbranch refs/heads/a\n"));
        assert!(bare.len() == 1 && !bare[0].main);
    }

    /// Its tab watches the folder while it is removed; Windows can refuse to delete a folder that is in use.
    #[test]
    fn removes_a_worktree_that_is_open_in_a_tab() {
        let root = std::env::temp_dir().join(format!("gc-worktree-watched-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let (dir, linked) = (root.join("repo"), root.join("linked"));
        Repository::init(&dir).unwrap();
        let env = GitEnv { identity: Some(("t".into(), "t@example.com".into())), ..GitEnv::default() };
        let op = |op: Op| run_op(&dir, &env, &op).unwrap();
        std::fs::create_dir(dir.join("sub")).unwrap();
        std::fs::write(dir.join("sub/a.txt"), "a").unwrap();
        op(Op::Commit { message: "one".into(), amend: false, all: true });
        op(Op::AddWorktree { path: linked.clone(), branch: "x".into(), new_from: Some("HEAD".into()) });
        let snap = load(&linked, 10).unwrap();
        assert!(!cfg!(windows) || !snap.worktrees[1].path.to_string_lossy().contains('/'));
        let watcher = crate::watch(&snap.workdir, &snap.git_dir, || {}).unwrap();
        op(Op::RemoveWorktree { path: linked.clone(), force: false });
        drop(watcher);
        assert!(!linked.exists());
        assert!(load(&dir, 10).unwrap().worktrees.is_empty());
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn adds_lists_and_removes_worktrees() {
        let root = std::env::temp_dir().join(format!("gc-worktree-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let dir = root.join("repo");
        Repository::init(&dir).unwrap();
        let env = GitEnv { identity: Some(("t".into(), "t@example.com".into())), ..GitEnv::default() };
        let op = |dir: &Path, op: Op| run_op(dir, &env, &op);
        std::fs::write(dir.join(".gitignore"), ".env\n").unwrap();
        op(&dir, Op::Commit { message: "one".into(), amend: false, all: true }).unwrap();
        assert!(load(&dir, 10).unwrap().worktrees.is_empty());
        let main = load(&dir, 10).unwrap().head_branch.unwrap();
        op(&dir, Op::CreateBranch { name: "free".into(), at: "HEAD".into(), checkout: false }).unwrap();

        // An existing branch, and a new one in a folder whose name has a space.
        let (a, b) = (root.join("repo-free"), root.join("repo new"));
        op(&dir, Op::AddWorktree { path: a.clone(), branch: "free".into(), new_from: None }).unwrap();
        let from = format!("refs/heads/{main}");
        op(&dir, Op::AddWorktree { path: b.clone(), branch: "topic/new".into(), new_from: Some(from) }).unwrap();

        let snap = load(&dir, 10).unwrap();
        assert_eq!(snap.worktrees.len(), 3);
        assert!(snap.worktrees[0].main && snap.worktrees[0].current);
        assert!(snap.worktree_of("free").is_some_and(|w| w.folder_name() == "repo-free"));
        assert!(snap.worktree_of("topic/new").is_some());
        assert!(snap.worktree_of(&main).is_none(), "the current checkout is not 'elsewhere'");
        // Seen from a linked worktree the main one is elsewhere.
        let linked = load(&a, 10).unwrap();
        assert!(linked.worktree_of(&main).is_some_and(|w| w.main));
        assert!(linked.worktrees.iter().any(|w| w.current && w.branch.as_deref() == Some("free")));

        // git refuses to check the same branch out twice.
        let again = Op::AddWorktree { path: root.join("again"), branch: "free".into(), new_from: None };
        assert!(op(&dir, again).is_err());

        let w = snap.worktree_of("free").unwrap();
        assert_eq!(worktree_removal(&dir, w), WorktreeRemoval { changes: Some(0), ..Default::default() });
        std::fs::write(a.join(".env"), "secret").unwrap();
        std::fs::write(a.join("untracked.txt"), "x").unwrap();
        let r = worktree_removal(&dir, w);
        assert_eq!((r.changes, r.ignored.as_slice()), (Some(1), [".env".to_owned()].as_slice()));
        // Without force, uncommitted files keep the folder.
        assert!(op(&dir, Op::RemoveWorktree { path: a.clone(), force: false }).is_err());
        assert!(a.join("untracked.txt").exists());
        op(&dir, Op::RemoveWorktree { path: a.clone(), force: true }).unwrap();
        assert!(!a.exists());

        // A detached HEAD with its own commit would be lost.
        crate::ops::git(&b, &env, false, &["switch", "--detach"], &[], None).unwrap();
        std::fs::write(b.join("f"), "1").unwrap();
        op(&b, Op::Commit { message: "detached".into(), amend: false, all: true }).unwrap();
        let snap = load(&dir, 10).unwrap();
        let w = snap.worktrees.iter().find(|w| !w.main).unwrap();
        assert!(w.branch.is_none() && worktree_removal(&dir, w).orphaned);

        // A folder deleted by hand is listed as missing and can still be removed.
        std::fs::remove_dir_all(&b).unwrap();
        let snap = load(&dir, 10).unwrap();
        assert!(snap.worktrees.iter().any(|w| w.missing));
        op(&dir, Op::RemoveWorktree { path: b, force: false }).unwrap();
        assert!(load(&dir, 10).unwrap().worktrees.is_empty());
        let _ = std::fs::remove_dir_all(&root);
    }
}
