//! Pull and push a local branch without checking it out; HEAD and the working directory stay as they are.

use std::path::Path;

use git2::Repository;

use crate::cli::GitEnv;
use crate::ops::{git, OpError};

fn fail(message: &str) -> OpError {
    OpError { message: message.into(), rejected: false }
}

/// A `git config` value of the repository (including global and system config).
fn config(repo: &Path, key: &str) -> Option<String> {
    Repository::discover(repo).ok()?.config().ok()?.get_string(key).ok().filter(|v| !v.is_empty())
}

/// Fast-forwards `branch` to its upstream. Git refuses if the branches have diverged or if `branch`
/// is checked out in any worktree.
pub(crate) fn update_branch(repo: &Path, env: &GitEnv, branch: &str) -> Result<String, OpError> {
    let remote = config(repo, &format!("branch.{branch}.remote")).filter(|r| r != ".");
    let merge = config(repo, &format!("branch.{branch}.merge"));
    let (Some(remote), Some(merge)) = (remote, merge) else {
        return Err(fail("This branch doesn't track a remote branch."));
    };
    // No `+`, so only a fast-forward is accepted. `--no-prune`: the destination is a local branch.
    let refspec = format!("{merge}:refs/heads/{branch}");
    git(repo, env, true, &["fetch", "--no-prune", "--", &remote, &refspec], &[], None).map_err(|e| {
        if e.rejected {
            fail("The branch and its upstream have diverged; check it out to merge or rebase.")
        } else {
            e
        }
    })
}

/// Pushes `branch` to the branch of the same name, and starts tracking it if it tracks nothing yet.
/// Never forces.
pub(crate) fn push_branch(repo: &Path, env: &GitEnv, branch: &str) -> Result<String, OpError> {
    let tracked = config(repo, &format!("branch.{branch}.remote"));
    let merge = config(repo, &format!("branch.{branch}.merge"));
    let full = format!("refs/heads/{branch}");
    let chosen = config(repo, &format!("branch.{branch}.pushRemote"))
        .or_else(|| config(repo, "remote.pushDefault"))
        .or_else(|| tracked.clone().filter(|r| r != "."));
    let remote = match chosen {
        Some(remote) => remote,
        None => {
            let remotes = git(repo, env, false, &["remote"], &[], None)?;
            let mut names = remotes.lines();
            let first = names.next().ok_or_else(|| fail("There is no remote to push to."))?;
            if remotes.lines().any(|r| r == "origin") { "origin" } else { first }.to_owned()
        }
    };
    // Like git's `push.default=simple`: a branch that tracks another name (e.g. `origin/main`) isn't pushed.
    if tracked.as_deref() == Some(remote.as_str()) && merge.as_ref().is_some_and(|m| *m != full) {
        return Err(fail("This branch tracks a branch with another name, so it wasn't pushed."));
    }
    let refspec = format!("{full}:{full}");
    let mut args = vec!["push"];
    if tracked.is_none() || merge.is_none() {
        args.push("-u");
    }
    args.extend(["--", &remote, &refspec]);
    git(repo, env, true, &args, &[], None).map_err(|e| {
        if e.rejected {
            fail("The remote branch has commits this branch doesn't have; check it out and pull first.")
        } else {
            e
        }
    })
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use git2::Repository;

    use crate::{ref_state, run_op, GitEnv, Op};

    #[test]
    fn pulls_and_pushes_a_branch_that_is_not_checked_out() {
        let root = std::env::temp_dir().join(format!("gc-sync-branch-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let (server, dir, other) = (root.join("server.git"), root.join("work"), root.join("other"));
        Repository::init_bare(&server).unwrap();
        Repository::init(&dir).unwrap();
        let env = GitEnv { identity: Some(("t".into(), "t@example.com".into())), ..GitEnv::default() };
        let out = |repo: &Path, args: &[&str]| super::git(repo, &env, false, args, &[], None).unwrap().trim().to_owned();
        let commit = |repo: &Path, name: &str| {
            std::fs::write(repo.join(name), name).unwrap();
            run_op(repo, &env, &Op::Commit { message: name.into(), amend: false, all: true }).unwrap();
        };
        let pull = |name: &str| run_op(&dir, &env, &Op::UpdateBranch(name.into()));
        let push = |name: &str| run_op(&dir, &env, &Op::PushBranch(name.into()));
        let url = server.to_str().unwrap();

        commit(&dir, "one");
        out(&dir, &["remote", "add", "origin", url]);
        out(&dir, &["switch", "-c", "feature/x"]);
        commit(&dir, "two");
        out(&dir, &["switch", "-c", "work"]);
        std::fs::write(dir.join("dirty"), "kept").unwrap();
        let head = out(&dir, &["rev-parse", "HEAD"]);

        // No upstream yet: nothing to pull; push creates the branch and tracks it.
        assert!(pull("feature/x").unwrap_err().message.contains("doesn't track"));
        push("feature/x").unwrap();
        assert_eq!(out(&dir, &["rev-parse", "--abbrev-ref", "feature/x@{upstream}"]), "origin/feature/x");
        assert_eq!(out(&server, &["rev-parse", "feature/x"]), out(&dir, &["rev-parse", "feature/x"]));

        // Someone else pushes; pulling moves only that branch and its tracking ref.
        out(&root, &["clone", "--branch", "feature/x", "--", url, "other"]);
        commit(&other, "theirs");
        out(&other, &["push"]);
        let before = ref_state(&dir).unwrap();
        pull("feature/x").unwrap();
        let theirs = out(&other, &["rev-parse", "HEAD"]);
        assert_eq!(out(&dir, &["rev-parse", "feature/x"]), theirs);
        assert_eq!(out(&dir, &["rev-parse", "origin/feature/x"]), theirs);
        assert_eq!(out(&dir, &["rev-parse", "HEAD"]), head);
        assert!(dir.join("dirty").exists());
        // Undo puts the branch back.
        assert!(Op::UpdateBranch("feature/x".into()).undoable());
        run_op(&dir, &env, &Op::Restore { label: String::new(), to: before.clone(), soft: false, undo: true }).unwrap();
        assert_eq!(ref_state(&dir).unwrap(), before);

        // Diverged: neither pull nor push changes anything.
        out(&dir, &["switch", "feature/x"]);
        commit(&dir, "mine");
        let mine = out(&dir, &["rev-parse", "HEAD"]);
        // Checked out branches are left to the normal Pull.
        assert!(pull("feature/x").is_err());
        out(&dir, &["switch", "work"]);
        assert!(pull("feature/x").unwrap_err().message.contains("diverged"));
        assert!(push("feature/x").unwrap_err().message.contains("check it out and pull"));
        assert_eq!(out(&dir, &["rev-parse", "feature/x"]), mine);
        assert_eq!(out(&server, &["rev-parse", "feature/x"]), theirs);

        // A branch that tracks another name is not pushed there.
        out(&dir, &["branch", "--track", "topic", "origin/feature/x"]);
        assert!(push("topic").unwrap_err().message.contains("another name"));
        assert_eq!(out(&server, &["for-each-ref", "--format=%(refname)"]), "refs/heads/feature/x");
        let _ = std::fs::remove_dir_all(&root);
    }
}
