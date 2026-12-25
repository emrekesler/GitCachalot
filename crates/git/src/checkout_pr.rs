//! Checking out a pull request, also one whose branch is in someone else's repository.

use std::path::Path;

use git2::{BranchType, Oid, Repository};

use crate::cli::GitEnv;
use crate::ops::{git, switch, valid_branch_name, OpError};

/// Where the pull request's commits are put while its local branch is prepared; not shown anywhere and removed
/// at the end. `FETCH_HEAD` won't do: a background fetch may write it at the same time.
const FETCHED: &str = "refs/gitcachalot/pull-request";

fn fail(message: &str) -> OpError {
    OpError { message: message.into(), rejected: false }
}

fn lib(e: git2::Error) -> OpError {
    fail(e.message())
}

/// Whether Pull brings `branch` commits that no remote-tracking branch shows: GitHub's `refs/pull/7/head`, or a
/// branch of a repository that isn't one of the remotes.
pub(crate) fn follows_elsewhere(repo: &Repository, branch: &str) -> Result<bool, git2::Error> {
    let config = repo.config()?.snapshot()?;
    let get = |key: &str| config.get_string(&format!("branch.{branch}.{key}")).ok().filter(|v| !v.is_empty());
    let (Some(remote), Some(merge)) = (get("remote"), get("merge")) else { return Ok(false) };
    // The name of a remote that no longer exists is not a repository of its own.
    let address = remote.contains([':', '/', '\\']) && repo.find_remote(&remote).is_err();
    Ok(remote != "." && (!merge.starts_with("refs/heads/") || address))
}

/// Refuses to push the checked-out branch to a new branch of the same name if it follows a pull request from
/// another repository: the pull request wouldn't change.
pub(crate) fn check_push(path: &Path) -> Result<(), OpError> {
    let repo = Repository::open(path).map_err(lib)?;
    let Some(branch) = current(&repo) else { return Ok(()) };
    if follows_elsewhere(&repo, &branch).map_err(lib)? {
        return Err(fail("This branch follows a pull request from another repository, so it wasn't pushed. To push your own version, create a new branch from it."));
    }
    Ok(())
}

fn current(repo: &Repository) -> Option<String> {
    let head = repo.head().ok().filter(|h| h.is_branch())?;
    head.shorthand().ok().map(str::to_owned)
}

/// Fetches `head` (a full ref) from `source` (a remote or a URL) and switches to it as `branch`. An existing
/// `branch` is only ever moved forward; one with commits of its own is left alone.
pub(crate) fn checkout(path: &Path, env: &GitEnv, branch: &str, source: &str, head: &str) -> Result<String, OpError> {
    if !valid_branch_name(branch) {
        return Err(fail("This isn't a valid branch name."));
    }
    // `--no-prune`: only this one ref is asked for.
    let refspec = format!("+{head}:{FETCHED}");
    git(path, env, true, &["fetch", "--no-tags", "--no-prune", "--", source, &refspec], &[], None)?;
    let result = switch_to_fetched(path, env, branch, source, head);
    let cleaned = git(path, env, false, &["update-ref", "-d", FETCHED], &[], None);
    result.and_then(|out| cleaned.map(|_| out))
}

fn switch_to_fetched(path: &Path, env: &GitEnv, branch: &str, source: &str, head: &str) -> Result<String, OpError> {
    let git = |args: &[&str]| git(path, env, false, args, &[], None);
    let repo = Repository::open(path).map_err(lib)?;
    let tip = repo.find_reference(FETCHED).and_then(|r| r.peel_to_commit()).map_err(lib)?.id();
    let new = tip.to_string();
    let result = match local(&repo, branch)? {
        None => switch(path, env, &["--no-track", "-c", branch, &new]),
        Some(old) if old == tip || repo.graph_descendant_of(old, tip).map_err(lib)? => switch(path, env, &[branch]),
        Some(old) if repo.graph_descendant_of(tip, old).map_err(lib)? => {
            if current(&repo).as_deref() == Some(branch) {
                git(&["merge", "--ff-only", &new])
            } else {
                // Git refuses this if another worktree is on the branch.
                git(&["branch", "--no-track", "-f", branch, &new])?;
                let switched = switch(path, env, &[branch]);
                // A failure can also come after the switch (a hook, the user's changes not going back).
                if switched.is_err() && current(&repo).as_deref() != Some(branch) {
                    git(&["branch", "--no-track", "-f", branch, &old.to_string()])?;
                }
                switched
            }
        }
        Some(_) => {
            return Err(fail("Nothing was changed: your branch for this pull request has commits of its own, or the pull request was rewritten. Rename or delete that branch, then check out the pull request again."));
        }
    };
    // Pull brings later commits of the pull request. An upstream chosen by the user stays.
    let merge = format!("branch.{branch}.merge");
    if current(&repo).as_deref() == Some(branch) && repo.config().map_err(lib)?.get_string(&merge).is_err() {
        git(&["config", &format!("branch.{branch}.remote"), source])?;
        git(&["config", &merge, head])?;
    }
    result
}

/// The tip of the local branch. Refuses if only one with other upper and lower case exists: on Windows and
/// macOS both would be the same file.
fn local(repo: &Repository, branch: &str) -> Result<Option<Oid>, OpError> {
    let mut taken = false;
    for item in repo.branches(Some(BranchType::Local)).map_err(lib)? {
        let (b, _) = item.map_err(lib)?;
        let Some(name) = b.name().map_err(lib)? else { continue };
        if name == branch {
            return Ok(b.get().target());
        }
        taken |= name.to_lowercase() == branch.to_lowercase();
    }
    if taken { Err(fail("A branch with this name already exists.")) } else { Ok(None) }
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use super::*;
    use crate::{load, ref_state, run_op, stale_branches, suggest_rebase, Me, Op};

    /// `base.git` with `main`; `fork.git`, someone else's copy; `work`, our clone of `base.git`.
    struct Setup {
        root: PathBuf,
        work: PathBuf,
        fork: PathBuf,
        env: GitEnv,
    }

    impl Setup {
        fn new(name: &str) -> Self {
            let root = std::env::temp_dir().join(format!("gc-pr-{name}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&root);
            std::fs::create_dir_all(&root).unwrap();
            let s = Self {
                work: root.join("work"),
                fork: root.join("fork"),
                env: GitEnv { identity: Some(("t".into(), "t@example.com".into())), ..GitEnv::default() },
                root,
            };
            s.git(&s.root, &["init", "-q", "--bare", "-b", "main", "base.git"]);
            s.git(&s.root, &["clone", "-q", "base.git", "work"]);
            s.git(&s.work, &["switch", "-qc", "main"]);
            s.commit(&s.work, "one", "1\n");
            s.git(&s.work, &["push", "-q", "-u", "origin", "main"]);
            s.git(&s.root, &["clone", "-q", "base.git", "fork"]);
            s
        }

        fn git(&self, dir: &Path, args: &[&str]) -> String {
            super::git(dir, &self.env, false, args, &[], None).unwrap_or_else(|e| panic!("{args:?}: {}", e.message))
        }

        fn commit(&self, dir: &Path, file: &str, text: &str) -> String {
            std::fs::write(dir.join(file), text).unwrap();
            run_op(dir, &self.env, &Op::Commit { message: file.into(), amend: false, all: true }).unwrap();
            self.git(dir, &["rev-parse", "HEAD"])
        }

        /// The server's view of the fork's current commit as pull request 7.
        fn publish(&self) {
            self.git(&self.fork, &["push", "-q", "-f", "origin", "HEAD:refs/pull/7/head"]);
        }

        fn op(&self) -> Op {
            Op::CheckoutPullRequest { branch: "pr/7".into(), source: "origin".into(), head: "refs/pull/7/head".into() }
        }

        fn run(&self, op: &Op) -> Result<String, OpError> {
            let result = run_op(&self.work, &self.env, op);
            assert!(!self.git(&self.work, &["for-each-ref"]).contains("gitcachalot"), "the temporary ref is gone");
            result
        }

        fn head(&self) -> (String, String) {
            (self.git(&self.work, &["rev-parse", "--abbrev-ref", "HEAD"]), self.git(&self.work, &["rev-parse", "HEAD"]))
        }
    }

    impl Drop for Setup {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.root);
        }
    }

    #[test]
    fn a_pull_request_from_a_fork() {
        let s = Setup::new("fork");
        let first = s.commit(&s.fork, "theirs", "a\n");
        s.publish();
        let before = ref_state(&s.work).unwrap();
        s.run(&s.op()).unwrap();
        assert_eq!(s.head(), ("pr/7".into(), first.clone()));
        assert!(s.op().undoable() && s.op().network());
        assert_eq!(s.git(&s.work, &["branch", "-r"]), "origin/main", "no other branch appears");

        // Pull brings what is added later.
        let second = s.commit(&s.fork, "theirs", "b\n");
        s.publish();
        s.run(&Op::Pull { rebase: false }).unwrap();
        assert_eq!(s.head().1, second);

        // From another branch, checking it out again brings it up to date; own changes come along.
        s.git(&s.work, &["switch", "-q", "main"]);
        std::fs::write(s.work.join("one"), "mine\n").unwrap();
        let third = s.commit(&s.fork, "theirs", "c\n");
        s.publish();
        s.run(&s.op()).unwrap();
        assert_eq!(s.head(), ("pr/7".into(), third));
        assert_eq!(std::fs::read_to_string(s.work.join("one")).unwrap(), "mine\n");
        s.git(&s.work, &["checkout", "-q", "--", "one"]);

        run_op(&s.work, &s.env, &Op::Restore { label: String::new(), to: before.clone(), soft: false, undo: true }).unwrap();
        assert_eq!(ref_state(&s.work).unwrap(), before);
    }

    #[test]
    fn own_commits_are_never_dropped() {
        let s = Setup::new("own");
        s.commit(&s.fork, "theirs", "a\n");
        s.publish();
        s.run(&s.op()).unwrap();
        let mine = s.commit(&s.work, "mine", "m\n");
        s.git(&s.work, &["switch", "-q", "main"]);
        // Nothing new there: just switch.
        s.run(&s.op()).unwrap();
        assert_eq!(s.head(), ("pr/7".into(), mine.clone()));
        s.git(&s.work, &["switch", "-q", "main"]);
        let on_main = s.head();

        s.git(&s.fork, &["commit", "-q", "--amend", "-m", "rewritten"]);
        s.publish();
        assert!(s.run(&s.op()).unwrap_err().message.starts_with("Nothing was changed"));
        assert_eq!(s.head(), on_main);
        assert_eq!(s.git(&s.work, &["rev-parse", "pr/7"]), mine);
    }

    #[test]
    fn a_checkout_that_fails_moves_nothing() {
        let s = Setup::new("fails");
        let first = s.commit(&s.fork, "theirs", "a\n");
        s.publish();
        s.run(&s.op()).unwrap();
        s.git(&s.work, &["switch", "-q", "main"]);
        let on_main = s.head();
        s.commit(&s.fork, "in-the-way", "theirs\n");
        s.publish();
        // An untracked file would be overwritten.
        std::fs::write(s.work.join("in-the-way"), "mine\n").unwrap();
        assert!(s.run(&s.op()).is_err());
        assert_eq!((s.head(), s.git(&s.work, &["rev-parse", "pr/7"])), (on_main.clone(), first));
        assert_eq!(std::fs::read_to_string(s.work.join("in-the-way")).unwrap(), "mine\n");
        // The same without a branch yet.
        s.git(&s.work, &["branch", "-D", "pr/7"]);
        assert!(s.run(&s.op()).is_err());
        assert_eq!((s.head(), s.git(&s.work, &["branch", "--list", "pr/7"])), (on_main.clone(), String::new()));

        // A pull request that isn't there, a taken name, and a name git doesn't accept.
        let gone = Op::CheckoutPullRequest { branch: "pr/8".into(), source: "origin".into(), head: "refs/pull/8/head".into() };
        assert!(s.run(&gone).is_err());
        s.git(&s.work, &["branch", "PR/7"]);
        assert_eq!(s.run(&s.op()).unwrap_err().message, "A branch with this name already exists.");
        let odd = Op::CheckoutPullRequest { branch: "--detach".into(), source: "origin".into(), head: "refs/pull/7/head".into() };
        assert_eq!(s.run(&odd).unwrap_err().message, "This isn't a valid branch name.");
        assert_eq!(s.head(), on_main);
    }

    #[test]
    fn a_branch_in_another_worktree_stays() {
        let s = Setup::new("worktree");
        let first = s.commit(&s.fork, "theirs", "a\n");
        s.publish();
        s.run(&s.op()).unwrap();
        s.git(&s.work, &["switch", "-q", "main"]);
        s.git(&s.work, &["worktree", "add", "-q", "../second", "pr/7"]);
        s.commit(&s.fork, "theirs", "b\n");
        s.publish();
        assert!(s.run(&s.op()).is_err());
        assert_eq!((s.head().0, s.git(&s.work, &["rev-parse", "pr/7"])), ("main".into(), first));
    }

    #[test]
    fn a_branch_of_the_same_repository_that_was_not_fetched() {
        let s = Setup::new("same");
        // Fetched by name although this clone only follows `main`.
        s.git(&s.work, &["config", "remote.origin.fetch", "+refs/heads/main:refs/remotes/origin/main"]);
        s.git(&s.fork, &["switch", "-qc", "fix/çay"]);
        let first = s.commit(&s.fork, "theirs", "a\n");
        s.git(&s.fork, &["push", "-q", "origin", "HEAD"]);
        s.run(&Op::CheckoutPullRequest { branch: "fix/çay".into(), source: "origin".into(), head: "refs/heads/fix/çay".into() }).unwrap();
        assert_eq!(s.head(), ("fix/çay".into(), first));
        // It is an ordinary branch: own commits can be pushed to the pull request.
        s.git(&s.work, &["config", "remote.origin.fetch", "+refs/heads/*:refs/remotes/origin/*"]);
        s.git(&s.work, &["fetch", "-q"]);
        assert_eq!(s.git(&s.work, &["rev-parse", "--abbrev-ref", "@{upstream}"]), "origin/fix/çay");
        let mine = s.commit(&s.work, "mine", "m\n");
        s.run(&Op::Push { force: false, set_upstream: None }).unwrap();
        assert!(s.git(&s.work, &["ls-remote", "origin", "refs/heads/fix/çay"]).starts_with(&mine));
    }

    #[test]
    fn a_branch_of_a_repository_that_is_no_remote() {
        let s = Setup::new("url");
        s.git(&s.fork, &["switch", "-qc", "fix"]);
        let first = s.commit(&s.fork, "theirs", "a\n");
        let url = s.fork.to_str().unwrap().to_owned();
        s.run(&Op::CheckoutPullRequest { branch: "pr/7".into(), source: url, head: "refs/heads/fix".into() }).unwrap();
        assert_eq!(s.head(), ("pr/7".into(), first));
        let second = s.commit(&s.fork, "theirs", "b\n");
        s.run(&Op::Pull { rebase: false }).unwrap();
        assert_eq!(s.head().1, second);
        assert!(check_push(&s.work).is_err());
    }

    #[test]
    fn the_branch_is_not_taken_for_an_own_one() {
        let s = Setup::new("other-features");
        s.commit(&s.fork, "theirs", "a\n");
        s.publish();
        for n in 0..60 {
            s.commit(&s.work, "one", &format!("{n}\n"));
        }
        s.git(&s.work, &["push", "-q"]);
        s.run(&s.op()).unwrap();

        // A push would create a branch that the pull request knows nothing about.
        let push = Op::Push { force: false, set_upstream: Some(("origin".into(), "pr/7".into())) };
        assert!(s.run(&push).unwrap_err().message.starts_with("This branch follows a pull request"));
        assert_eq!(s.git(&s.work, &["ls-remote", "--heads", "origin"]).lines().count(), 1);

        // The commits are someone else's: no rebase is suggested, and the branch doesn't count as deleted.
        let me = Me::default();
        assert!(suggest_rebase(&s.work, &me).unwrap().is_none());
        s.git(&s.work, &["config", "--unset", "branch.pr/7.merge"]);
        assert!(suggest_rebase(&s.work, &me).unwrap().is_some(), "only what it follows makes the difference");
        s.git(&s.work, &["config", "branch.pr/7.merge", "refs/pull/7/head"]);
        s.git(&s.work, &["switch", "-q", "main"]);
        assert_eq!(stale_branches(&s.work).unwrap(), []);
        let up = crate::configured_upstream(&s.work, "pr/7").unwrap().unwrap();
        assert_eq!((up.name.as_str(), up.exists), ("origin/refs/pull/7/head", true));
        assert!(load(&s.work, 10).unwrap().branches.iter().any(|b| b.name == "pr/7" && b.upstream.is_none()));

        // A remote that was removed by hand is something else.
        s.git(&s.work, &["config", "branch.main.remote", "removed"]);
        assert!(!follows_elsewhere(&Repository::open(&s.work).unwrap(), "main").unwrap());

        // A new branch from it can be pushed.
        s.git(&s.work, &["switch", "-qc", "mine", "pr/7"]);
        s.run(&Op::Push { force: false, set_upstream: Some(("origin".into(), "mine".into())) }).unwrap();
    }
}
