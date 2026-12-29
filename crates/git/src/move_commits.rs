//! Move the newest commits of the checked-out branch to a new branch, for example after committing on `main`
//! by mistake.
//!
//! Only refs change: the new branch gets the current commit and is checked out, then the old branch goes back.
//! HEAD stays on the same commit, so the files, the index and uncommitted changes aren't touched.

use std::path::Path;

use git2::{BranchType, Oid, Repository, RepositoryState, Sort};

use crate::cli::GitEnv;
use crate::fixup::{error, lib, Git, BUSY};
use crate::ops::{valid_branch_name, OpError};
use crate::upstream::configured_upstream;

pub(crate) const CHANGED: &str = "The branch changed in the meantime, so nothing was done. Try again.";

/// What the user needs to know before moving `from` and everything after it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CommitMove {
    /// The checked-out branch and its newest commit.
    pub branch: String,
    pub head: Oid,
    /// The commit `branch` goes back to.
    pub base: Oid,
    pub base_summary: String,
    /// The commits that leave `branch`, newest first; merged branches count too.
    pub commits: Vec<(Oid, String)>,
    /// The remote branch that already has some of them, and how many.
    pub pushed: Option<(String, usize)>,
}

pub fn commit_move(workdir: &Path, from: Oid) -> Result<CommitMove, OpError> {
    let repo = Repository::open(workdir).map_err(lib)?;
    let (branch, head) = checked_out(&repo)?;
    let mut c = repo.find_commit(head).map_err(lib)?;
    while c.id() != from {
        // A commit that came in with a merge has no place on this branch to go back to.
        if c.parent_count() == 0 {
            return Err(error("Only commits made or merged on the checked-out branch can be moved."));
        }
        c = c.parent(0).map_err(lib)?;
    }
    if c.parent_count() == 0 {
        return Err(error("The first commit can't be moved: the branch would be left without commits."));
    }
    let base = c.parent(0).map_err(lib)?;
    let summary = |c: &git2::Commit| c.summary_bytes().map(|s| String::from_utf8_lossy(s).into_owned()).unwrap_or_default();
    // What `head` has and none of `without` has.
    let only_here = |without: &[Oid]| -> Result<Vec<Oid>, git2::Error> {
        let mut walk = repo.revwalk()?;
        walk.set_sorting(Sort::TOPOLOGICAL | Sort::TIME)?;
        walk.push(head)?;
        for id in without {
            walk.hide(*id)?;
        }
        walk.collect()
    };
    let ids = only_here(&[base.id()]).map_err(lib)?;
    let mut pushed = None;
    for (name, tip) in remote_branches(workdir, &repo, &branch).map_err(lib)? {
        let n = ids.len() - only_here(&[base.id(), tip]).map_err(lib)?.len();
        if n > 0 {
            pushed = Some((name, n));
            break;
        }
    }
    let commits = ids.into_iter().map(|id| Ok((id, summary(&repo.find_commit(id)?)))).collect::<Result<_, git2::Error>>().map_err(lib)?;
    Ok(CommitMove { branch, head, base: base.id(), base_summary: summary(&base), commits, pushed })
}

/// The checked-out branch and its commit, if nothing is in progress.
fn checked_out(repo: &Repository) -> Result<(String, Oid), OpError> {
    if repo.state() != RepositoryState::Clean || repo.index().map_err(lib)?.has_conflicts() {
        return Err(error(BUSY));
    }
    let head = repo.head().map_err(lib)?;
    if !head.is_branch() {
        return Err(error("Check out a branch first."));
    }
    let id = head.peel_to_commit().map_err(lib)?.id();
    Ok((head.shorthand().map_err(lib)?.to_owned(), id))
}

/// Where `branch` was pushed to: its upstream; without one, the branches of the same name on the remotes.
fn remote_branches(workdir: &Path, repo: &Repository, branch: &str) -> Result<Vec<(String, Oid)>, git2::Error> {
    let names = match configured_upstream(workdir, branch)? {
        Some(up) if up.exists => vec![up.name],
        _ => repo.remotes()?.iter().filter_map(|r| Some(format!("refs/remotes/{}/{branch}", r.ok()??))).collect(),
    };
    let short = |full: &str| full.trim_start_matches("refs/remotes/").trim_start_matches("refs/heads/").to_owned();
    Ok(names.iter().filter_map(|n| Some((short(n), repo.find_reference(n).ok()?.peel_to_commit().ok()?.id()))).collect())
}

pub(crate) fn move_commits(workdir: &Path, env: &GitEnv, name: &str, branch: &str, head: Oid, base: Oid) -> Result<String, OpError> {
    let repo = Repository::open(workdir).map_err(lib)?;
    if checked_out(&repo)? != (branch.to_owned(), head) {
        return Err(error(CHANGED));
    }
    if !valid_branch_name(name) {
        return Err(error("This isn't a valid branch name."));
    }
    // On Windows and macOS `Main` and `main` can be the same file: moving the old branch back would then take the
    // new one along, and no branch would hold the commits any more.
    for b in repo.branches(Some(BranchType::Local)).map_err(lib)? {
        let (b, _) = b.map_err(lib)?;
        if String::from_utf8_lossy(b.name_bytes().map_err(lib)?).to_lowercase() == name.to_lowercase() {
            return Err(error("A branch with this name already exists."));
        }
    }
    let git = |args: &[&str]| Git(workdir, env).run(args, &[], None);
    let (old_ref, new_ref) = (format!("refs/heads/{branch}"), format!("refs/heads/{name}"));
    let (head, base) = (head.to_string(), base.to_string());
    // Another worktree forced onto the same branch would see all these commits as staged changes in reverse.
    if git(&["worktree", "list", "--porcelain"])?.lines().filter(|l| l.strip_prefix("branch ") == Some(old_ref.as_str())).count() > 1 {
        return Err(error("Nothing was changed: the branch is also checked out in another worktree."));
    }

    git(&["branch", "--no-track", "--", name, &head])?;
    let drop_new = || git(&["update-ref", "-d", &new_ref, &head]);
    // Not `git switch`: a failing post-checkout hook would report an error although the branch was switched.
    let message = format!("checkout: moving from {branch} to {name}");
    git(&["symbolic-ref", "-m", &message, "HEAD", &new_ref]).inspect_err(|_| {
        // If this fails too, a second branch on the same commit is left; the error to show is the first one.
        let _ = drop_new();
    })?;
    // Refused by git if the branch moved in the meantime.
    let message = format!("move commits to {name}: back to {}", &base[..7]);
    git(&["update-ref", "-m", &message, &old_ref, &base, &head]).map_err(|e| {
        let message = format!("checkout: moving from {name} to {branch}");
        match git(&["symbolic-ref", "-m", &message, "HEAD", &old_ref]).and_then(|_| drop_new()) {
            Ok(_) => e,
            Err(_) => error(format!("The new branch was created, but the old branch couldn't be moved back. No commit is lost: both have them.\n{}", e.message)),
        }
    })
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use super::*;
    use crate::cli::run;
    use crate::{ref_state, run_op, Op};

    struct Repo {
        dir: PathBuf,
        env: GitEnv,
    }

    impl Repo {
        /// `main` with `one`.
        fn new(name: &str) -> Self {
            let dir = std::env::temp_dir().join(format!("gc-move-{name}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&dir);
            std::fs::create_dir_all(dir.join("work")).unwrap();
            let r = Self { dir: dir.join("work"), env: GitEnv { identity: Some(("t".into(), "t@example.com".into())), ..GitEnv::default() } };
            r.git(&["init", "-q", "-b", "main"]);
            r.git(&["config", "core.autocrlf", "false"]);
            r.git(&["config", "commit.gpgsign", "false"]);
            r.commit("one");
            r
        }

        fn git(&self, args: &[&str]) -> String {
            let mut cmd = self.env.command(&self.dir, false);
            cmd.args(args);
            let out = run(cmd, None).unwrap();
            assert!(out.ok, "{args:?}: {}", out.stderr);
            out.stdout.trim_end().to_owned()
        }

        fn commit(&self, name: &str) -> Oid {
            std::fs::write(self.dir.join(name), name).unwrap();
            self.git(&["add", "--", name]);
            self.git(&["commit", "-q", "-m", name]);
            self.id("HEAD")
        }

        fn id(&self, rev: &str) -> Oid {
            Oid::from_str(&self.git(&["rev-parse", rev])).unwrap()
        }

        fn log(&self, rev: &str) -> String {
            self.git(&["log", "--topo-order", "--format=%s", rev, "--"]).replace('\n', " ")
        }

        fn info(&self, from: Oid) -> CommitMove {
            commit_move(&self.dir, from).unwrap()
        }

        fn op(&self, from: Oid, name: &str) -> Op {
            let CommitMove { branch, head, base, .. } = self.info(from);
            Op::MoveToNewBranch { name: name.into(), branch, head, base }
        }

        /// Refused with this reason, and nothing changed.
        fn refuses(&self, op: &Op, reason: &str) {
            let state = || (self.git(&["for-each-ref"]), self.git(&["rev-parse", "--symbolic-full-name", "HEAD"]), self.git(&["status", "--porcelain"]));
            let before = state();
            let e = run_op(&self.dir, &self.env, op).unwrap_err().message;
            assert!(e.contains(reason), "{e}");
            assert_eq!(state(), before);
        }
    }

    impl Drop for Repo {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(self.dir.parent().unwrap());
        }
    }

    #[test]
    fn moves_commits_and_leaves_the_files_alone() {
        let r = Repo::new("basic");
        let two = r.commit("two");
        r.commit("three");
        std::fs::write(r.dir.join("two"), "staged").unwrap();
        r.git(&["add", "two"]);
        std::fs::write(r.dir.join("two"), "unstaged").unwrap();
        std::fs::write(r.dir.join("new"), "untracked").unwrap();
        let status = r.git(&["status", "--porcelain"]);
        let before = ref_state(&r.dir).unwrap();

        let info = r.info(two);
        assert_eq!((info.branch.as_str(), info.base_summary.as_str(), info.pushed.clone()), ("main", "one", None));
        assert_eq!(info.commits.iter().map(|c| c.1.as_str()).collect::<Vec<_>>(), ["three", "two"]);
        let op = r.op(two, "özellik/yeni-iş");
        run_op(&r.dir, &r.env, &op).unwrap();
        assert_eq!((r.log("main"), r.log("özellik/yeni-iş")), ("one".into(), "three two one".into()));
        assert_eq!(r.git(&["symbolic-ref", "--short", "HEAD"]), "özellik/yeni-iş");
        let after = ref_state(&r.dir).unwrap();
        // `git switch -` goes back to the old branch, as after a checkout.
        assert_eq!(r.git(&["rev-parse", "--abbrev-ref", "@{-1}"]), "main");

        assert!(op.undoable());
        for to in [&before, &after, &before] {
            assert_eq!((r.git(&["status", "--porcelain"]), std::fs::read_to_string(r.dir.join("two")).unwrap()), (status.clone(), "unstaged".into()));
            run_op(&r.dir, &r.env, &Op::Restore { label: String::new(), to: to.clone(), soft: op.soft_undo(), undo: true }).unwrap();
            assert_eq!(&ref_state(&r.dir).unwrap(), to);
        }
        assert_eq!(r.git(&["status", "--porcelain"]), status);
    }

    #[test]
    fn a_merge_moves_with_everything_it_brought_in() {
        let r = Repo::new("merge");
        r.git(&["switch", "-qc", "side"]);
        let side = r.commit("side");
        r.git(&["switch", "-q", "main"]);
        r.commit("two");
        r.git(&["merge", "-q", "--no-ff", "-m", "merge", "side"]);
        let merge = r.id("HEAD");
        assert_eq!(r.info(merge).commits.len(), 2);
        assert!(commit_move(&r.dir, side).unwrap_err().message.starts_with("Only commits made or merged"));
        run_op(&r.dir, &r.env, &r.op(merge, "work")).unwrap();
        assert_eq!((r.log("main"), r.log("side")), ("two one".into(), "side one".into()));
        assert_eq!(r.id("work"), merge);
    }

    #[test]
    fn says_which_commits_are_already_pushed() {
        let r = Repo::new("pushed");
        let two = r.commit("two");
        let server = r.dir.with_file_name("server.git");
        r.git(&["init", "-q", "--bare", server.to_str().unwrap()]);
        r.git(&["remote", "add", "team/origin", server.to_str().unwrap()]);
        // Without an upstream the branch of the same name counts.
        r.git(&["push", "-q", "team/origin", "main"]);
        let three = r.commit("three");
        assert_eq!(r.info(two).pushed, Some(("team/origin/main".into(), 1)));
        assert_eq!(r.info(three).pushed, None);
        r.git(&["branch", "-q", "-u", "team/origin/main"]);
        assert_eq!(r.info(two).pushed, Some(("team/origin/main".into(), 1)));
        // An upstream that was deleted on the server and pruned.
        r.git(&["update-ref", "-d", "refs/remotes/team/origin/main"]);
        assert_eq!(r.info(two).pushed, None);

        // The old branch keeps its upstream; the new one has none, so it is pushed under its own name.
        run_op(&r.dir, &r.env, &r.op(three, "work")).unwrap();
        assert!(configured_upstream(&r.dir, "main").unwrap().is_some());
        assert_eq!(configured_upstream(&r.dir, "work").unwrap(), None);
    }

    #[test]
    fn refuses_what_would_lose_or_mix_up_commits() {
        let r = Repo::new("refuse");
        let one = r.id("HEAD");
        assert!(commit_move(&r.dir, one).unwrap_err().message.starts_with("The first commit"));
        let two = r.commit("two");
        r.git(&["branch", "taken"]);
        r.git(&["pack-refs", "--all"]);
        for name in ["taken", "main", "MAIN", "Taken"] {
            r.refuses(&r.op(two, name), "already exists");
        }
        r.refuses(&r.op(two, "-x"), "valid branch name");
        // `taken` is a branch, so there can't be a folder of that name.
        r.refuses(&r.op(two, "taken/x"), "taken");

        // The branch got another commit, or was left, while the dialog was open.
        let old = r.op(two, "work");
        let three = r.commit("three");
        r.refuses(&old, CHANGED);
        let op = r.op(three, "work");
        r.git(&["switch", "-qc", "elsewhere"]);
        r.refuses(&op, CHANGED);
        r.git(&["switch", "-q", "--detach"]);
        r.refuses(&op, "Check out a branch first");
        assert!(commit_move(&r.dir, three).is_err());
        r.git(&["switch", "-q", "main"]);

        // Another worktree on the same branch; everything goes back to how it was.
        let tree = r.dir.with_file_name("tree");
        r.git(&["worktree", "add", "-q", "--force", tree.to_str().unwrap(), "main"]);
        r.refuses(&op, "another worktree");
        r.git(&["worktree", "remove", tree.to_str().unwrap()]);

        // Another program holds the old branch.
        let lock = r.dir.join(".git/refs/heads/main.lock");
        std::fs::create_dir_all(lock.parent().unwrap()).unwrap();
        std::fs::write(&lock, "").unwrap();
        r.refuses(&op, "main.lock");
        std::fs::remove_file(&lock).unwrap();
        let lock = r.dir.join(".git/HEAD.lock");
        std::fs::write(&lock, "").unwrap();
        r.refuses(&op, "HEAD.lock");
        std::fs::remove_file(&lock).unwrap();

        // A merge in progress.
        std::fs::write(r.dir.join(".git/MERGE_HEAD"), format!("{one}\n")).unwrap();
        r.refuses(&op, BUSY);
        std::fs::remove_file(r.dir.join(".git/MERGE_HEAD")).unwrap();
        run_op(&r.dir, &r.env, &op).unwrap();
        assert_eq!((r.log("main"), r.log("work")), ("two one".into(), "three two one".into()));
    }

    /// Inside a linked worktree HEAD is another file, and the main folder must not notice.
    #[test]
    fn works_in_a_linked_worktree() {
        let r = Repo::new("linked");
        let tree = r.dir.with_file_name("tree");
        r.git(&["worktree", "add", "-q", "-b", "side", tree.to_str().unwrap()]);
        let in_tree = |args: &[&str]| r.git(&[&["-C", tree.to_str().unwrap()], args].concat());
        in_tree(&["commit", "-q", "--allow-empty", "-m", "two"]);
        let CommitMove { branch, head, base, .. } = commit_move(&tree, r.id("side")).unwrap();
        run_op(&tree, &r.env, &Op::MoveToNewBranch { name: "work".into(), branch, head, base }).unwrap();
        assert_eq!((r.log("side"), r.log("work")), ("one".into(), "two one".into()));
        assert_eq!((in_tree(&["symbolic-ref", "HEAD"]), r.git(&["symbolic-ref", "HEAD"])), ("refs/heads/work".into(), "refs/heads/main".into()));
    }
}
