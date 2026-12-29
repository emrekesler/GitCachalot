use crate::sequence::Sequence;
use crate::worktree::{load_worktrees, Worktree};
use std::collections::HashMap;
use std::path::{Path, PathBuf};

use git2::{BranchType, Oid, Repository, RepositoryState, Sort, Status, StatusOptions};

/// A row in the graph. The `id` of the WIP row is the zero Oid.
#[derive(Debug, Clone)]
pub struct Commit {
    pub id: Oid,
    pub parents: Vec<Oid>,
    pub summary: String,
    pub author: String,
    pub email: String,
    /// Unix seconds.
    pub time: i64,
}

impl Commit {
    pub(crate) fn read(c: &git2::Commit) -> Self {
        let author = c.author();
        Self {
            id: c.id(),
            parents: c.parent_ids().collect(),
            summary: c.summary().ok().flatten().unwrap_or("").to_owned(),
            author: author.name().unwrap_or("").to_owned(),
            email: author.email().unwrap_or("").to_owned(),
            time: c.time().seconds(),
        }
    }

    pub fn is_wip(&self) -> bool {
        self.id.is_zero()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RefKind {
    Local,
    Remote,
    Tag,
}

#[derive(Debug, Clone)]
pub struct RefLabel {
    pub name: String,
    pub kind: RefKind,
    pub is_head: bool,
}

#[derive(Debug, Clone)]
pub struct Branch {
    /// Local: `feature/x`, remote: `origin/feature/x`.
    pub name: String,
    pub remote: Option<String>,
    pub target: Oid,
    pub is_head: bool,
    pub upstream: Option<String>,
    pub ahead: usize,
    pub behind: usize,
}

impl Branch {
    pub fn full_ref(&self) -> String {
        format!("refs/{}/{}", if self.remote.is_some() { "remotes" } else { "heads" }, self.name)
    }
}

#[derive(Debug, Clone)]
pub struct Stash {
    pub index: usize,
    pub message: String,
    pub id: Oid,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Change {
    Added,
    Modified,
    Deleted,
    Renamed,
    Conflicted,
}

#[derive(Debug, Clone)]
pub struct FileChange {
    pub path: String,
    pub change: Change,
}

/// A multi-step operation in progress (for the banner).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RepoOp {
    None,
    Merge,
    Rebase { step: u32, total: u32 },
    CherryPick,
    Revert,
    Other,
}

/// Immutable snapshot of a repository, handed to the UI. Built in the background, shared with an `Arc`.
pub struct RepoSnapshot {
    pub workdir: PathBuf,
    pub git_dir: PathBuf,
    pub name: String,
    pub head_branch: Option<String>,
    pub head_id: Option<Oid>,
    /// The full message of HEAD, for amend.
    pub head_message: String,
    pub branches: Vec<Branch>,
    /// Names of the branches checked out here lately, the last one first. Some may be gone; empty without a reflog.
    pub recent_branches: Vec<String>,
    pub stashes: Vec<Stash>,
    /// Every checkout of the repository; empty without linked worktrees.
    pub worktrees: Vec<Worktree>,
    pub remotes: Vec<(String, String)>,
    /// The branch `origin/HEAD` points to (default base of a PR).
    pub default_branch: Option<String>,
    pub commits: Vec<Commit>,
    pub index_of: HashMap<Oid, usize>,
    pub graph: gc_graph::Layout,
    pub history: gc_graph::History,
    /// Needed only in the classic view, when there are parallel edges that join.
    pub time_graph: Option<gc_graph::Layout>,
    pub has_more: bool,
    pub refs: HashMap<Oid, Vec<RefLabel>>,
    /// The first `conflicts()` files are the conflicted ones.
    pub unstaged: Vec<FileChange>,
    pub staged: Vec<FileChange>,
    pub op: RepoOp,
    /// Several commits being cherry-picked or reverted; `op` says which.
    pub sequence: Option<Sequence>,
    /// Files of the operation in progress whose conflict is already resolved and can be brought back.
    pub resolved: Vec<crate::ResolvedConflict>,
    /// Full names of the refs whose history alone was loaded; empty when everything is shown.
    pub focused_refs: Vec<String>,
}

impl RepoSnapshot {
    pub fn has_wip(&self) -> bool {
        !self.unstaged.is_empty() || !self.staged.is_empty()
    }

    pub fn conflicts(&self) -> usize {
        self.unstaged.iter().filter(|f| f.change == Change::Conflicted).count()
    }

    /// The other worktree that has local `branch` checked out, if its folder exists.
    pub fn worktree_of(&self, branch: &str) -> Option<&Worktree> {
        self.worktrees.iter().find(|w| !w.current && !w.missing && w.branch.as_deref() == Some(branch))
    }

    pub fn current_branch(&self) -> Option<&Branch> {
        self.branches.iter().find(|b| b.is_head && b.remote.is_none())
    }
}

pub fn load(path: &Path, limit: usize) -> Result<RepoSnapshot, git2::Error> {
    load_focused(path, limit, &[])
}

/// Loads only the history of the `focused_refs` (`refs/heads/x`). Refs that no longer exist are dropped;
/// if none is left, everything is loaded.
pub fn load_focused(path: &Path, limit: usize, focused_refs: &[String]) -> Result<RepoSnapshot, git2::Error> {
    let mut repo = Repository::discover(path)?;
    let focused_refs: Vec<String> = focused_refs.iter().filter(|r| repo.refname_to_id(r).is_ok()).cloned().collect();
    let workdir = repo
        .workdir()
        .ok_or_else(|| git2::Error::from_str("bare repolar desteklenmiyor"))?
        .to_path_buf();
    let git_dir = repo.path().to_path_buf();
    let name = workdir
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();

    let head = repo.head().ok();
    let head_id = head.as_ref().and_then(|h| h.target());
    let head_branch = match &head {
        Some(h) if h.is_branch() => h.shorthand().ok().map(str::to_owned),
        Some(_) => None, // detached
        None => repo
            .find_reference("HEAD")
            .ok()
            .and_then(|r| r.symbolic_target().ok().flatten().map(|t| t.trim_start_matches("refs/heads/").to_owned())),
    };
    drop(head); // stash_foreach below needs &mut repo
    let head_message = head_id
        .and_then(|id| repo.find_commit(id).ok())
        .and_then(|c| c.message().ok().map(str::to_owned))
        .unwrap_or_default();

    let worktrees = load_worktrees(&repo, &workdir);
    let branches = load_branches(&repo)?;
    let recent_branches = load_recent_branches(&repo).unwrap_or_default();
    let mut refs: HashMap<Oid, Vec<RefLabel>> = HashMap::new();
    for b in &branches {
        refs.entry(b.target).or_default().push(RefLabel {
            name: b.name.clone(),
            kind: if b.remote.is_some() { RefKind::Remote } else { RefKind::Local },
            is_head: b.is_head && b.remote.is_none(),
        });
    }
    for r in repo.references_glob("refs/tags/*")?.flatten() {
        if let (Ok(name), Ok(c)) = (r.shorthand(), r.peel_to_commit()) {
            refs.entry(c.id()).or_default().push(RefLabel {
                name: name.to_owned(),
                kind: RefKind::Tag,
                is_head: false,
            });
        }
    }
    for labels in refs.values_mut() {
        labels.sort_by_key(|l| (!l.is_head, l.kind as u8, l.name.clone()));
    }

    let (unstaged, staged) = load_status(&repo)?;

    let mut commits = Vec::with_capacity(limit + 1);
    if !unstaged.is_empty() || !staged.is_empty() {
        // No line down from the changes row when HEAD itself isn't part of the history in focus.
        let shown = |head: &Oid| {
            focused_refs.is_empty() || focused_refs.iter().filter_map(|r| repo.refname_to_id(r).ok()).any(|tip| tip == *head || repo.graph_descendant_of(tip, *head).unwrap_or(false))
        };
        commits.push(Commit {
            id: Oid::ZERO_SHA1,
            parents: head_id.filter(shown).into_iter().collect(),
            summary: "// WIP".into(),
            author: String::new(),
            email: String::new(),
            time: 0,
        });
    }
    let mut has_more = false;
    let mut walk = repo.revwalk()?;
    walk.set_sorting(Sort::TOPOLOGICAL | Sort::TIME)?;
    if focused_refs.is_empty() {
        if head_id.is_some() {
            walk.push_head()?;
        }
        for glob in ["refs/heads", "refs/remotes", "refs/tags"] {
            walk.push_glob(glob)?;
        }
    }
    for r in &focused_refs {
        walk.push_ref(r)?;
    }
    for (n, oid) in walk.enumerate() {
        if n == limit {
            has_more = true;
            break;
        }
        commits.push(Commit::read(&repo.find_commit(oid?)?));
    }
    let index_of: HashMap<_, _> = commits.iter().enumerate().map(|(i, c)| (c.id, i)).collect();
    let graph = gc_graph::layout(commits.iter().map(|c| (c.id, c.parents.as_slice())));
    let history = gc_graph::History::new(
        commits.iter().map(|c| {
            if c.is_wip() { Vec::new() } else { c.parents.iter().map(|p| index_of.get(p).copied()).collect() }
        }).collect(),
        |i| refs.get(&commits[i].id).is_some_and(|labels| labels.iter().any(|l| l.kind != RefKind::Tag)),
    );
    let time_graph = graph.rows.iter().any(|r| r.outgoing.iter().skip(1).any(|k| r.pass.contains(k)))
        .then(|| gc_graph::independent_layout(commits.iter().map(|c| (c.id, c.parents.as_slice()))));

    let mut stashes = Vec::new();
    repo.stash_foreach(|index, message, id| {
        stashes.push(Stash { index, message: message.to_owned(), id: *id });
        true
    })?;

    let remotes = repo
        .remotes()?
        .iter()
        .flatten()
        .flatten()
        .filter_map(|n| Some((n.to_owned(), repo.find_remote(n).ok()?.url().ok()?.to_owned())))
        .collect();
    let default_branch = repo
        .find_reference("refs/remotes/origin/HEAD")
        .ok()
        .and_then(|r| r.symbolic_target().ok().flatten().map(|t| t.trim_start_matches("refs/remotes/origin/").to_owned()));

    let sequence = crate::sequence::sequence(&repo);
    let op = match repo.state() {
        // Between two commits of a sequence.
        RepositoryState::Clean => match &sequence {
            Some(s) if s.revert => RepoOp::Revert,
            Some(_) => RepoOp::CherryPick,
            None => RepoOp::None,
        },
        RepositoryState::Merge => RepoOp::Merge,
        RepositoryState::Rebase
        | RepositoryState::RebaseInteractive
        | RepositoryState::RebaseMerge
        | RepositoryState::ApplyMailboxOrRebase => {
            let (step, total) = rebase_progress(&git_dir);
            RepoOp::Rebase { step, total }
        }
        RepositoryState::CherryPick | RepositoryState::CherryPickSequence => RepoOp::CherryPick,
        RepositoryState::Revert | RepositoryState::RevertSequence => RepoOp::Revert,
        _ => RepoOp::Other,
    };
    let resolved = crate::reopen_conflict::resolved_conflicts(&repo).map_err(|e| git2::Error::from_str(&e))?;

    Ok(RepoSnapshot {
        workdir,
        git_dir,
        name,
        head_branch,
        head_id,
        head_message,
        branches,
        recent_branches,
        stashes,
        worktrees,
        remotes,
        default_branch,
        commits,
        index_of,
        graph,
        history,
        time_graph,
        has_more,
        refs,
        unstaged,
        staged,
        op,
        sequence,
        resolved,
        focused_refs,
    })
}

/// From HEAD's reflog; a worktree has its own.
fn load_recent_branches(repo: &Repository) -> Result<Vec<String>, git2::Error> {
    const MAX: usize = 50;
    let mut out: Vec<String> = Vec::new();
    if !repo.reference_has_log("HEAD")? {
        return Ok(out);
    }
    for e in repo.reflog("HEAD")?.iter() {
        let Some((from, to)) = e.message().ok().flatten().and_then(|m| m.strip_prefix("checkout: moving from ")?.split_once(" to ")) else { continue };
        for name in [to, from] {
            if out.len() < MAX && !out.iter().any(|n| n == name) {
                out.push(name.to_owned());
            }
        }
        if out.len() == MAX {
            break;
        }
    }
    Ok(out)
}

fn load_branches(repo: &Repository) -> Result<Vec<Branch>, git2::Error> {
    let mut out = Vec::new();
    for item in repo.branches(None)? {
        let (b, kind) = item?;
        // Symbolic refs such as origin/HEAD have no target, skip them.
        let (Some(name), Some(target)) = (b.name()?.map(str::to_owned), b.get().target()) else {
            continue;
        };
        let remote = match kind {
            BranchType::Remote => name.split_once('/').map(|(r, _)| r.to_owned()),
            BranchType::Local => None,
        };
        let (mut upstream, mut ahead, mut behind) = (None, 0, 0);
        if remote.is_none()
            && let Ok(up) = b.upstream()
            && let (Ok(Some(up_name)), Some(up_target)) = (up.name(), up.get().target())
        {
            upstream = Some(up_name.to_owned());
            (ahead, behind) = repo.graph_ahead_behind(target, up_target).unwrap_or((0, 0));
        }
        out.push(Branch { name, remote, target, is_head: b.is_head(), upstream, ahead, behind });
    }
    out.sort_by(|a, b| a.name.cmp(&b.name));
    Ok(out)
}

fn load_status(repo: &Repository) -> Result<(Vec<FileChange>, Vec<FileChange>), git2::Error> {
    let mut opts = StatusOptions::new();
    opts.include_untracked(true)
        .recurse_untracked_dirs(true)
        .renames_head_to_index(true);
    let (mut unstaged, mut staged) = (Vec::new(), Vec::new());
    for e in repo.statuses(Some(&mut opts))?.iter() {
        let Ok(path) = e.path() else { continue };
        let s = e.status();
        if s.is_conflicted() {
            unstaged.push(FileChange { path: path.to_owned(), change: Change::Conflicted });
            continue;
        }
        if let Some(change) = index_change(s) {
            staged.push(FileChange { path: path.to_owned(), change });
        }
        if let Some(change) = worktree_change(s) {
            unstaged.push(FileChange { path: path.to_owned(), change });
        }
    }
    // Conflicted files first, so the panel can split them off as their own group.
    unstaged.sort_by_key(|f| f.change != Change::Conflicted);
    Ok((unstaged, staged))
}

fn index_change(s: Status) -> Option<Change> {
    if s.is_index_new() {
        Some(Change::Added)
    } else if s.is_index_modified() || s.is_index_typechange() {
        Some(Change::Modified)
    } else if s.is_index_deleted() {
        Some(Change::Deleted)
    } else if s.is_index_renamed() {
        Some(Change::Renamed)
    } else {
        None
    }
}

fn worktree_change(s: Status) -> Option<Change> {
    if s.is_wt_new() {
        Some(Change::Added)
    } else if s.is_wt_modified() || s.is_wt_typechange() {
        Some(Change::Modified)
    } else if s.is_wt_deleted() {
        Some(Change::Deleted)
    } else if s.is_wt_renamed() {
        Some(Change::Renamed)
    } else {
        None
    }
}

fn rebase_progress(git_dir: &Path) -> (u32, u32) {
    let read = |p: PathBuf| std::fs::read_to_string(p).ok()?.trim().parse::<u32>().ok();
    for (dir, step, total) in [("rebase-merge", "msgnum", "end"), ("rebase-apply", "next", "last")] {
        let d = git_dir.join(dir);
        if let (Some(s), Some(t)) = (read(d.join(step)), read(d.join(total))) {
            return (s, t);
        }
    }
    (0, 0)
}

/// Number of commits that no branch or tag could reach any more after the remote-tracking branch `name` (e.g.
/// `origin/x`) is deleted.
pub fn remote_only_count(path: &Path, name: &str) -> Result<usize, git2::Error> {
    let repo = Repository::open(path)?;
    let full = format!("refs/remotes/{name}");
    let mut walk = repo.revwalk()?;
    walk.push_ref(&full)?;
    if repo.head_detached()?
        && let Some(id) = repo.head()?.target()
    {
        walk.hide(id)?;
    }
    for r in repo.references()? {
        let r = r?;
        // Symbolic refs (e.g. `origin/HEAD`) must not make the deleted branch count as "safe" by pointing to it.
        if r.symbolic_target_bytes().is_some() || r.name_bytes() == full.as_bytes() {
            continue;
        }
        let Ok(c) = r.peel_to_commit() else { continue };
        walk.hide(c.id())?;
    }
    Ok(walk.count())
}

/// Number of commits reachable from `ids` that are on no remote branch (they would be lost by a deletion); shared
/// commits count once.
pub fn unpushed_count(path: &Path, ids: &[Oid]) -> Result<usize, git2::Error> {
    let repo = Repository::open(path)?;
    let mut walk = repo.revwalk()?;
    for id in ids {
        walk.push(*id)?;
    }
    walk.hide_glob("refs/remotes")?;
    Ok(walk.count())
}

/// `user.email` from git's settings for this repository.
pub fn user_email(path: &Path) -> Option<String> {
    Repository::discover(path).ok()?.config().ok()?.get_string("user.email").ok()
}

/// Is the commit one of `tips` or in the history of one?
pub fn is_contained(path: &Path, id: Oid, tips: &[Oid]) -> Result<bool, git2::Error> {
    let repo = Repository::open(path)?;
    let mut walk = repo.revwalk()?;
    walk.push(id)?;
    for tip in tips {
        walk.hide(*tip)?;
    }
    Ok(walk.next().is_none())
}

/// Number of commits reachable only from `tag` (they disappear from the history when the tag is deleted).
pub fn tag_only_count(path: &Path, tag: &str) -> Result<usize, git2::Error> {
    let repo = Repository::open(path)?;
    let full = format!("refs/tags/{tag}");
    let mut walk = repo.revwalk()?;
    walk.push(repo.find_reference(&full)?.peel_to_commit()?.id())?;
    if let Ok(head) = repo.head().and_then(|h| h.peel_to_commit()) {
        walk.hide(head.id())?;
    }
    for r in repo.references()?.flatten() {
        if r.name().ok() != Some(full.as_str())
            && let Ok(c) = r.peel_to_commit()
        {
            walk.hide(c.id())?;
        }
    }
    Ok(walk.count())
}

/// What removing a remote takes away locally.
#[derive(Debug, Default)]
pub struct RemoteUsage {
    /// Remote-tracking branches that disappear.
    pub branches: usize,
    /// Local branches that lose their upstream.
    pub upstream_of: Vec<String>,
    /// Commits no local branch, tag, HEAD or other remote contains.
    pub only_here: usize,
}

pub fn remote_usage(path: &Path, remote: &str) -> Result<RemoteUsage, git2::Error> {
    let repo = Repository::open(path)?;
    let config = repo.config()?;
    let prefix = format!("refs/remotes/{remote}/");
    let mut usage = RemoteUsage::default();
    let mut walk = repo.revwalk()?;
    if repo.head().is_ok() {
        walk.hide_head()?;
    }
    for r in repo.references()?.flatten() {
        let Ok(name) = r.name() else { continue };
        let Ok(commit) = r.peel_to_commit() else { continue };
        if name.starts_with(&prefix) {
            // `origin/HEAD` is symbolic, not a branch.
            if r.target().is_some() {
                usage.branches += 1;
                walk.push(commit.id())?;
            }
        } else if ["refs/heads/", "refs/remotes/", "refs/tags/"].iter().any(|p| name.starts_with(p)) {
            walk.hide(commit.id())?;
        }
    }
    usage.only_here = walk.count();
    for item in repo.branches(Some(BranchType::Local))? {
        let (branch, _) = item?;
        if let Some(name) = branch.name()?
            && config.get_string(&format!("branch.{name}.remote")).ok().as_deref() == Some(remote)
        {
            usage.upstream_of.push(name.to_owned());
        }
    }
    Ok(usage)
}

/// The `onto..HEAD` commits for an interactive rebase: (id, summary, full message), oldest to newest, without merges.
pub fn rebase_commits(path: &Path, onto: &str) -> Result<Vec<(Oid, String, String)>, git2::Error> {
    let repo = Repository::open(path)?;
    let onto = repo.revparse_single(onto)?.peel_to_commit()?.id();
    let mut walk = repo.revwalk()?;
    walk.set_sorting(Sort::TOPOLOGICAL | Sort::REVERSE)?;
    walk.push_head()?;
    walk.hide(onto)?;
    let mut out = Vec::new();
    for oid in walk {
        let c = repo.find_commit(oid?)?;
        if c.parent_count() <= 1 {
            out.push((
                c.id(),
                c.summary().ok().flatten().unwrap_or("").to_owned(),
                c.message().unwrap_or("").to_owned(),
            ));
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{run_op, GitEnv, Op};

    #[test]
    fn user_email_comes_from_the_repository_first() {
        let dir = std::env::temp_dir().join(format!("gc-user-email-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let repo = Repository::init(&dir).unwrap();
        repo.config().unwrap().set_str("user.email", "here@x.com").unwrap();
        assert_eq!(user_email(&dir).as_deref(), Some("here@x.com"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn recent_branches_are_listed_from_the_last_one() {
        let dir = std::env::temp_dir().join(format!("gc-recent-branches-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let repo = Repository::init(&dir).unwrap();
        repo.set_head("refs/heads/main").unwrap();
        let env = GitEnv { identity: Some(("t".into(), "t@example.com".into())), ..GitEnv::default() };
        let run = |op: Op| run_op(&dir, &env, &op).unwrap();
        let recent = || load(&dir, 10).unwrap().recent_branches;
        assert!(recent().is_empty(), "no commit yet");
        std::fs::write(dir.join("a"), "a").unwrap();
        run(Op::Commit { message: "checkout: moving from x to y".into(), amend: false, all: true });
        assert!(recent().is_empty(), "never switched");
        for name in ["one", "topic/two"] {
            run(Op::CreateBranch { name: name.into(), at: "HEAD".into(), checkout: true });
        }
        run(Op::Checkout("one".into()));
        run(Op::Checkout("main".into()));
        assert_eq!(recent(), ["main", "one", "topic/two"]);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn focus_loads_only_those_branches() {
        let dir = std::env::temp_dir().join(format!("gc-focus-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        Repository::init(&dir).unwrap();
        let env = GitEnv { identity: Some(("t".into(), "t@example.com".into())), ..GitEnv::default() };
        let run = |op: Op| run_op(&dir, &env, &op).unwrap();
        let commit = |name: &str| {
            std::fs::write(dir.join(name), name).unwrap();
            run(Op::Commit { message: name.into(), amend: false, all: true });
        };
        commit("base");
        run(Op::CreateBranch { name: "one".into(), at: "HEAD".into(), checkout: true });
        commit("one");
        run(Op::CreateBranch { name: "two".into(), at: "HEAD~1".into(), checkout: true });
        commit("two");
        std::fs::write(dir.join("wip"), "").unwrap();
        let load = |refs: &[&str]| {
            let refs: Vec<String> = refs.iter().map(|r| r.to_string()).collect();
            let s = load_focused(&dir, 10, &refs).unwrap();
            let mut names: Vec<String> = s.commits[1..].iter().map(|c| c.summary.clone()).collect();
            names.sort();
            (names.join(" "), s.commits[0].parents.len(), s.focused_refs.len())
        };
        // The changes row stays; it hangs from HEAD only if HEAD is shown.
        assert_eq!(load(&["refs/heads/one"]), ("base one".into(), 0, 1));
        assert_eq!(load(&["refs/heads/two"]), ("base two".into(), 1, 1));
        assert_eq!(load(&["refs/heads/one", "refs/heads/two"]), ("base one two".into(), 1, 2));
        // A deleted branch doesn't leave an empty graph.
        assert_eq!(load(&["refs/heads/gone"]), ("base one two".into(), 1, 0));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
