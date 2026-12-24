//! Commits that no branch, tag or stash holds any more but git still remembers in its reflogs:
//! left behind by a reset, an amend, a rebase, a deleted branch or work on a detached HEAD.

use std::collections::{HashMap, HashSet};
use std::path::Path;

use git2::{Oid, Repository, Sort};

use crate::snapshot::Commit;

/// The newest commit of a lost line of work.
#[derive(Debug, Clone)]
pub struct LostCommit {
    pub tip: Commit,
    /// Lost commits a branch at `tip` would bring back, `tip` included.
    pub count: usize,
    /// Where that work left the history that still exists; `None` if it never did.
    pub base: Option<Oid>,
    /// The branch it was last seen on, which may be gone.
    pub branch: Option<String>,
    /// When a branch or HEAD last pointed at it.
    pub seen: i64,
    /// A newer version of every one of these commits is still in the history (amended, rebased or cherry-picked).
    pub replaced: bool,
}

/// Last seen first. Only reads; remote branches' reflogs are left out, as they are other people's old versions.
pub fn lost_commits(path: &Path) -> Result<Vec<LostCommit>, git2::Error> {
    let repo = Repository::open(path)?;
    let worktrees = worktrees(path, &repo)?;
    let seen = sightings(&repo, &worktrees)?;
    let held = held(&repo, &worktrees)?;

    let mut walk = repo.revwalk()?;
    // Git may already have deleted some of the commits a reflog mentions.
    for &id in seen.keys().filter(|id| repo.find_commit(**id).is_ok()) {
        walk.push(id)?;
    }
    for &id in &held {
        walk.hide(id)?;
    }
    let mut lost = HashMap::new();
    for id in walk {
        let c = repo.find_commit(id?)?;
        lost.insert(c.id(), (Commit::read(&c), version_key(&c)));
    }
    if lost.is_empty() {
        return Ok(Vec::new());
    }

    // Amend, rebase and cherry-pick keep the author date. Different commits can share it (a script makes
    // several in a second), so a newer version must look like one as well.
    let oldest = lost.values().map(|(_, time)| *time).min().unwrap_or(i64::MIN);
    let wanted: HashSet<_> = lost.values().map(|(_, key)| *key).collect();
    let mut kept: HashMap<_, Vec<Oid>> = HashMap::new();
    let mut walk = repo.revwalk()?;
    walk.set_sorting(Sort::TIME)?;
    for &id in &held {
        walk.push(id)?;
    }
    for id in walk {
        let c = repo.find_commit(id?)?;
        // A newer version can't have been committed before the original was written.
        if c.time().seconds() < oldest {
            break;
        }
        let key = version_key(&c);
        if wanted.contains(&key) {
            kept.entry(key).or_default().push(c.id());
        }
    }

    let parents: HashSet<Oid> = lost.values().flat_map(|(c, _)| c.parents.iter().copied()).collect();
    let mut out = Vec::new();
    let mut versions = HashSet::new();
    for (tip, _) in lost.values().filter(|(c, _)| !parents.contains(&c.id)) {
        let (mut group, mut todo) = (HashSet::from([tip.id]), vec![tip.id]);
        let mut replaced = true;
        while let Some(id) = todo.pop() {
            let (c, key) = &lost[&id];
            for &newer in kept.get(key).into_iter().flatten() {
                if versions.contains(&id) {
                    break;
                }
                if same_work(&repo, id, newer)? {
                    versions.insert(id);
                }
            }
            replaced &= versions.contains(&id);
            todo.extend(c.parents.iter().copied().filter(|p| lost.contains_key(p) && group.insert(*p)));
        }
        let mut base = Some(tip.id);
        while let Some((c, _)) = base.and_then(|id| lost.get(&id)) {
            base = c.parents.first().copied();
        }
        let (seen, branch) = seen.get(&tip.id).cloned().unwrap_or((tip.time, None));
        out.push(LostCommit { tip: tip.clone(), count: group.len(), base, branch, seen, replaced });
    }
    out.sort_by_key(|l| (std::cmp::Reverse(l.seen), l.tip.id));
    Ok(out)
}

fn version_key(c: &git2::Commit) -> i64 {
    c.author().when().seconds()
}

/// Whether two commits with the same `version_key` say the same or change a file in common. Between different
/// authors (corrected afterwards) only the message counts.
fn same_work(repo: &Repository, a: Oid, b: Oid) -> Result<bool, git2::Error> {
    let (a, b) = (repo.find_commit(a)?, repo.find_commit(b)?);
    if a.summary_bytes() == b.summary_bytes() {
        return Ok(true);
    }
    if a.author().email_bytes() != b.author().email_bytes() {
        return Ok(false);
    }
    let paths = |c: &git2::Commit| -> Result<HashSet<Vec<u8>>, git2::Error> {
        // The parent may already have been deleted; then every file counts.
        let parent = c.parent(0).ok().map(|p| p.tree()).transpose()?;
        let diff = repo.diff_tree_to_tree(parent.as_ref(), Some(&c.tree()?), None)?;
        Ok(diff.deltas().flat_map(|d| [d.old_file().path_bytes(), d.new_file().path_bytes()]).flatten().map(<[u8]>::to_vec).collect())
    };
    Ok(!paths(&a)?.is_disjoint(&paths(&b)?))
}

/// This repository together with its other worktrees; each has its own HEAD.
fn worktrees(path: &Path, repo: &Repository) -> Result<Vec<Repository>, git2::Error> {
    let mut out = vec![Repository::open(path)?];
    // `commondir` is the main worktree's git directory, even when `repo` is a linked worktree.
    out.extend(Repository::open(repo.commondir()).ok().filter(|r| r.path() != repo.path()));
    for name in repo.worktrees()?.iter().flatten().flatten() {
        // The folder of a worktree may be missing.
        let linked = repo.find_worktree(name).ok().and_then(|w| Repository::open_from_worktree(&w).ok());
        out.extend(linked.filter(|r| r.path() != repo.path()));
    }
    Ok(out)
}

/// Every commit a ref, a HEAD or an entry of the stash list points at.
fn held(repo: &Repository, worktrees: &[Repository]) -> Result<HashSet<Oid>, git2::Error> {
    let mut out = HashSet::new();
    for r in repo.references()? {
        // `origin/HEAD` may point at a branch that is gone, and a tag at something other than a commit.
        out.extend(r?.peel_to_commit().ok().map(|c| c.id()));
    }
    out.extend(worktrees.iter().filter_map(|r| r.head().ok()?.target()));
    // Only the newest stash is a ref; the others exist in its reflog alone.
    if repo.reference_has_log("refs/stash")? {
        out.extend(repo.reflog("refs/stash")?.iter().map(|e| e.id_new()).filter(|id| repo.find_commit(*id).is_ok()));
    }
    Ok(out)
}

/// When and on which branch each commit was last pointed at, according to the reflogs of the local
/// branches and of every HEAD.
fn sightings(repo: &Repository, worktrees: &[Repository]) -> Result<HashMap<Oid, (i64, Option<String>)>, git2::Error> {
    let mut out: HashMap<Oid, (i64, Option<String>)> = HashMap::new();
    // A branch's own log is certain about the name; HEAD's log also knows branches that were deleted,
    // so it only fills in names that are still missing.
    let mut note = |id: Oid, time: i64, branch: Option<&str>, certain: bool| {
        if id.is_zero() {
            return;
        }
        let entry = out.entry(id).or_insert((time, None));
        if entry.1.is_none() || (certain && time > entry.0) {
            entry.1 = branch.map(str::to_owned);
        }
        entry.0 = entry.0.max(time);
    };
    for r in repo.references_glob("refs/heads/*")? {
        let r = r?;
        let (Ok(name), Ok(short)) = (r.name(), r.shorthand()) else { continue };
        if repo.reference_has_log(name)? {
            for e in repo.reflog(name)?.iter() {
                let time = e.committer().when().seconds();
                note(e.id_old(), time, Some(short), true);
                note(e.id_new(), time, Some(short), true);
            }
        }
    }
    for repo in worktrees {
        if !repo.reference_has_log("HEAD")? {
            continue;
        }
        let head = repo.find_reference("HEAD")?;
        let mut on = head.symbolic_target().ok().flatten().and_then(|t| t.strip_prefix("refs/heads/")).map(str::to_owned);
        // Newest first: an entry that left a branch names it, and older entries happened on that branch.
        for e in repo.reflog("HEAD")?.iter() {
            let time = e.committer().when().seconds();
            note(e.id_new(), time, on.as_deref(), false);
            if let Some(from) = e.message().ok().flatten().and_then(left_branch) {
                on = from.map(str::to_owned);
            }
            note(e.id_old(), time, on.as_deref(), false);
        }
    }
    Ok(out)
}

/// `checkout: moving from a to b` → `Some(Some("a"))`; the inner value is `None` if HEAD was detached.
fn left_branch(message: &str) -> Option<Option<&str>> {
    let (from, _) = message.strip_prefix("checkout: moving from ")?.split_once(" to ")?;
    Some(Some(from).filter(|f| Oid::from_str(f).is_err() || f.len() < 40))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::GitEnv;
    use std::cell::Cell;
    use std::path::PathBuf;

    /// Every git command runs one minute after the previous one, so that dates tell commits apart.
    struct Repo(PathBuf, GitEnv, Cell<i64>);

    impl Repo {
        fn new(name: &str) -> Self {
            let root = std::env::temp_dir().join(format!("gc-lost-{name}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&root);
            let dir = root.join("repo");
            std::fs::create_dir_all(&dir).unwrap();
            let env = GitEnv { identity: Some(("t".into(), "t@example.com".into())), ..GitEnv::default() };
            crate::init_repo(&dir, &env).unwrap();
            let r = Repo(dir, env, Cell::new(1_700_000_000));
            r.git(&["symbolic-ref", "HEAD", "refs/heads/main"]);
            r
        }
        fn git_in(&self, dir: &Path, args: &[&str]) -> String {
            self.2.set(self.2.get() + 60);
            let date = format!("{} +0000", self.2.get());
            let dates = [("GIT_AUTHOR_DATE", date.clone()), ("GIT_COMMITTER_DATE", date)];
            crate::ops::git(dir, &self.1, false, args, &dates, None).unwrap_or_else(|e| panic!("{args:?}: {}", e.message))
        }
        fn git(&self, args: &[&str]) -> String {
            self.git_in(&self.0, args)
        }
        fn commit(&self, name: &str) -> Oid {
            std::fs::write(self.0.join(name), name).unwrap();
            self.git(&["add", "-A"]);
            self.git(&["commit", "-q", "-m", name]);
            self.id("HEAD")
        }
        fn id(&self, rev: &str) -> Oid {
            Oid::from_str(&self.git(&["rev-parse", rev])).unwrap()
        }
        fn lost(&self) -> Vec<LostCommit> {
            lost_commits(&self.0).unwrap()
        }
        /// (summary, commits, branch, replaced)
        fn list(&self) -> Vec<(String, usize, Option<String>, bool)> {
            self.lost().into_iter().map(|l| (l.tip.summary, l.count, l.branch, l.replaced)).collect()
        }
    }

    impl Drop for Repo {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(self.0.parent().unwrap());
        }
    }

    fn entry(summary: &str, count: usize, branch: Option<&str>, replaced: bool) -> (String, usize, Option<String>, bool) {
        (summary.into(), count, branch.map(str::to_owned), replaced)
    }

    #[test]
    fn nothing_is_lost_in_an_empty_or_untouched_repo() {
        let r = Repo::new("none");
        assert!(r.lost().is_empty());
        r.commit("a");
        r.git(&["checkout", "-q", "-b", "side"]);
        r.commit("b");
        r.git(&["checkout", "-q", "main"]);
        // A dangling `origin/HEAD` is common after the default branch was renamed on the server.
        r.git(&["symbolic-ref", "refs/remotes/origin/HEAD", "refs/remotes/origin/gone"]);
        assert!(r.lost().is_empty());
        // Held by a tag alone, or by nothing but the detached HEAD.
        r.git(&["tag", "-a", "-m", "t", "keep", "side"]);
        r.git(&["branch", "-D", "side"]);
        r.git(&["checkout", "-q", "--detach"]);
        r.commit("c");
        assert!(r.lost().is_empty());
    }

    #[test]
    fn finds_work_of_a_reset_a_deleted_branch_and_a_detached_head() {
        let r = Repo::new("found");
        let first = r.commit("a");
        r.commit("b");
        r.commit("c");
        r.git(&["reset", "-q", "--hard", "HEAD~2"]);
        r.git(&["checkout", "-q", "-b", "özellik/bir"]);
        r.commit("d");
        r.git(&["checkout", "-q", "--detach", "main"]);
        r.git(&["branch", "-D", "özellik/bir"]);
        r.commit("e");
        r.git(&["checkout", "-q", "main"]);
        assert_eq!(r.list(), [entry("e", 1, None, false), entry("d", 1, Some("özellik/bir"), false), entry("c", 2, Some("main"), false)]);
        let lost = r.lost();
        assert!(lost.iter().all(|l| l.base == Some(first)));

        // A branch brings its commits back and takes them off the list.
        r.git(&["branch", "back", &lost[2].tip.id.to_string()]);
        assert_eq!(r.list().len(), 2);
    }

    #[test]
    fn finds_a_moved_branch_that_was_never_checked_out() {
        let r = Repo::new("moved");
        r.commit("a");
        let id = r.git(&["commit-tree", "-p", "HEAD", "-m", "x", "HEAD^{tree}"]);
        r.git(&["branch", "fix/topic", &id]);
        r.git(&["branch", "-f", "fix/topic", "main"]);
        assert_eq!(r.list(), [entry("x", 1, Some("fix/topic"), false)]);
    }

    #[test]
    fn a_lost_root_commit_has_no_base() {
        let r = Repo::new("root");
        r.commit("a");
        r.git(&["checkout", "-q", "--orphan", "other"]);
        r.commit("b");
        r.git(&["checkout", "-q", "main"]);
        r.git(&["branch", "-D", "other"]);
        let lost = r.lost();
        assert_eq!((lost.len(), lost[0].base, lost[0].count), (1, None, 1));
    }

    #[test]
    fn tells_old_versions_from_lost_work() {
        let r = Repo::new("versions");
        r.commit("a");
        r.git(&["checkout", "-q", "-b", "topic"]);
        r.commit("b");
        r.git(&["commit", "-q", "--amend", "-m", "b, better"]);
        assert_eq!(r.list(), [entry("b", 1, Some("topic"), true)]);

        r.commit("c");
        r.git(&["checkout", "-q", "main"]);
        r.commit("m");
        r.git(&["checkout", "-q", "topic"]);
        r.git(&["rebase", "-q", "main"]);
        assert_eq!(r.list(), [entry("c", 2, Some("topic"), true), entry("b", 1, Some("topic"), true)]);

        // Only one of the two commits survives a reset plus cherry-pick: the other one is lost work.
        let tip = r.id("topic").to_string();
        r.git(&["reset", "-q", "--hard", "main"]);
        r.git(&["cherry-pick", &tip]);
        assert!(r.list().iter().all(|(.., replaced)| !replaced), "{:?}", r.list());
    }

    #[test]
    fn stashes_in_the_list_are_not_lost() {
        let r = Repo::new("stash");
        r.commit("a");
        for text in ["one", "two", "three"] {
            std::fs::write(r.0.join("a"), text).unwrap();
            std::fs::write(r.0.join("new"), text).unwrap();
            r.git(&["stash", "push", "-q", "-u"]);
        }
        // A detached HEAD on an older stash puts it into HEAD's log, too.
        r.git(&["checkout", "-q", "--detach", "stash@{2}"]);
        r.git(&["checkout", "-q", "main"]);
        assert!(r.lost().is_empty(), "{:?}", r.list());
    }

    #[test]
    fn sees_every_worktree_from_each_of_them() {
        let r = Repo::new("worktree");
        r.commit("a");
        let linked = r.0.parent().unwrap().join("linked");
        r.git(&["worktree", "add", "-q", "--detach", "../linked"]);
        let commit = |name: &str| {
            std::fs::write(linked.join(name), name).unwrap();
            r.git_in(&linked, &["add", "-A"]);
            r.git_in(&linked, &["commit", "-q", "-m", name]);
        };
        commit("lost there");
        r.git_in(&linked, &["checkout", "-q", "--detach", "main"]);
        // Checked out in the other worktree and on no branch: still in use.
        commit("in use there");
        for dir in [&r.0, &linked] {
            let found: Vec<_> = lost_commits(dir).unwrap().into_iter().map(|l| l.tip.summary).collect();
            assert_eq!(found, ["lost there"], "{dir:?}");
        }
    }

    /// Only the author and the second they were written in are the same.
    #[test]
    fn different_work_of_the_same_second_is_not_an_older_version() {
        let r = Repo::new("same-second");
        r.commit("a");
        let at = |args: &[&str]| {
            let mut cmd = std::process::Command::new("git");
            cmd.current_dir(&r.0).args(["-c", "user.name=t", "-c", "user.email=t@example.com", "-c", "commit.gpgsign=false"]).args(args);
            assert!(cmd.env("GIT_AUTHOR_DATE", "2024-05-01T10:00:00Z").output().unwrap().status.success(), "{args:?}");
        };
        let write = |name: &str| std::fs::write(r.0.join(name), name).unwrap();
        write("lost");
        at(&["add", "-A"]);
        at(&["commit", "-qm", "lost work"]);
        at(&["reset", "-q", "--hard", "HEAD~1"]);
        write("kept");
        at(&["add", "-A"]);
        at(&["commit", "-qm", "kept work"]);
        // Another message and more content, but the same file: a newer version of `kept work`.
        std::fs::write(r.0.join("kept"), "more").unwrap();
        at(&["commit", "-qa", "--amend", "-m", "finished work"]);
        let mut found: Vec<_> = r.lost().into_iter().map(|l| (l.tip.summary, l.replaced)).collect();
        found.sort();
        assert_eq!(found, [("kept work".to_owned(), true), ("lost work".to_owned(), false)]);
    }

    #[test]
    fn skips_commits_git_already_deleted() {
        let r = Repo::new("pruned");
        r.commit("a");
        r.commit("b");
        r.git(&["reset", "-q", "--hard", "HEAD~1"]);
        let id = r.lost()[0].tip.id.to_string();
        let object = r.0.join(".git/objects").join(&id[..2]).join(&id[2..]);
        // Git writes objects read-only, which Windows refuses to delete.
        let mut rights = std::fs::metadata(&object).unwrap().permissions();
        #[allow(clippy::permissions_set_readonly_false)]
        rights.set_readonly(false);
        std::fs::set_permissions(&object, rights).unwrap();
        std::fs::remove_file(object).unwrap();
        assert!(r.lost().is_empty());
    }

    #[test]
    fn reads_the_branch_from_a_checkout() {
        assert_eq!(left_branch("checkout: moving from a/b to main"), Some(Some("a/b")));
        assert_eq!(left_branch("checkout: moving from 0123456789012345678901234567890123456789 to main"), Some(None));
        // A short name that could be a hash is still a branch: git writes detached ones in full.
        assert_eq!(left_branch("checkout: moving from cafe to main"), Some(Some("cafe")));
        assert_eq!(left_branch("commit: moving from a to b"), None);
    }
}
