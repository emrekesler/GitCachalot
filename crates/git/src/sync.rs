//! Pull and push a local branch without checking it out, or push only part of it; HEAD and the working directory stay
//! as they are.

use std::path::Path;

use git2::{Oid, Repository};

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

/// Where a push of a branch goes: always to the branch of the same name on `remote`.
struct Destination {
    remote: String,
    /// The branch tracks nothing yet, so the push makes it track its destination.
    start_tracking: bool,
}

fn destination(repo: &Path, branch: &str) -> Result<Destination, OpError> {
    let tracked = config(repo, &format!("branch.{branch}.remote"));
    let merge = config(repo, &format!("branch.{branch}.merge"));
    let chosen = config(repo, &format!("branch.{branch}.pushRemote"))
        .or_else(|| config(repo, "remote.pushDefault"))
        .or_else(|| tracked.clone().filter(|r| r != "."));
    let remote = match chosen {
        Some(remote) => remote,
        None => {
            let remotes = Repository::discover(repo).and_then(|r| r.remotes()).map_err(|e| fail(e.message()))?;
            let mut names: Vec<&str> = remotes.iter().filter_map(|n| n.ok().flatten()).collect();
            names.sort_unstable();
            let first = names.first().ok_or_else(|| fail("There is no remote to push to."))?;
            if names.contains(&"origin") { "origin" } else { first }.to_owned()
        }
    };
    // Like git's `push.default=simple`: a branch that tracks another name (e.g. `origin/main`) isn't pushed.
    if tracked.as_deref() == Some(remote.as_str()) && merge.as_ref().is_some_and(|m| *m != format!("refs/heads/{branch}")) {
        return Err(fail("This branch tracks a branch with another name, so it wasn't pushed."));
    }
    Ok(Destination { remote, start_tracking: tracked.is_none() || merge.is_none() })
}

/// Pushes `branch` to the branch of the same name, and starts tracking it if it tracks nothing yet.
/// Never forces.
pub(crate) fn push_branch(repo: &Path, env: &GitEnv, branch: &str) -> Result<String, OpError> {
    let Destination { remote, start_tracking } = destination(repo, branch)?;
    let refspec = format!("refs/heads/{branch}:refs/heads/{branch}");
    let mut args = vec!["push"];
    if start_tracking {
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

const NOT_AHEAD: &str = "The remote branch has commits that aren't in this commit's history. Pull first, or pick a later commit.";

/// What pushing a branch only up to one of its commits would do, as far as is known without asking the remote.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PartialPush {
    /// `commits` go to the branch `to` (`origin/feature/x`).
    Ready { to: String, commits: usize },
    /// Git would refuse it, for this reason.
    Blocked(&'static str),
}

/// `None` if there is nothing to offer: `id` is the tip of `branch` (a normal push does it) or not in its history, it
/// is already on the remote, there is no remote, or the branch follows a pull request from another repository.
pub fn partial_push(path: &Path, branch: &str, id: Oid) -> Result<Option<PartialPush>, git2::Error> {
    let repo = Repository::discover(path)?;
    let tip = repo.refname_to_id(&format!("refs/heads/{branch}"))?;
    if !repo.graph_descendant_of(tip, id)? || repo.remotes()?.is_empty() {
        return Ok(None);
    }
    // The commits of someone else's pull request; pushing them would only make a new branch.
    if crate::checkout_pr::follows_elsewhere(&repo, branch)? {
        return Ok(None);
    }
    let Ok(Destination { remote, .. }) = destination(path, branch) else {
        return Ok(Some(PartialPush::Blocked("This branch tracks a branch with another name. Choose its upstream first.")));
    };
    let to = format!("{remote}/{branch}");
    let commits = match repo.refname_to_id(&format!("refs/remotes/{to}")) {
        Ok(there) => {
            let (commits, missing) = repo.graph_ahead_behind(id, there)?;
            if commits > 0 && missing > 0 {
                return Ok(Some(PartialPush::Blocked(NOT_AHEAD)));
            }
            commits
        }
        // The branch isn't on the remote yet; commits that are on its other branches don't count.
        Err(_) => {
            let mut walk = repo.revwalk()?;
            walk.push(id)?;
            for r in repo.references()? {
                let r = r?;
                if r.name_bytes().starts_with(format!("refs/remotes/{remote}/").as_bytes())
                    && let Some(there) = r.target()
                {
                    walk.hide(there)?;
                }
            }
            walk.count()
        }
    };
    Ok((commits > 0).then_some(PartialPush::Ready { to, commits }))
}

/// Pushes `branch` only up to its commit `id`; the later commits stay local. Otherwise like `push_branch`.
pub(crate) fn push_up_to(repo: &Path, env: &GitEnv, branch: &str, id: Oid) -> Result<String, OpError> {
    let Destination { remote, start_tracking } = destination(repo, branch)?;
    let full = format!("refs/heads/{branch}");
    let still_there = Repository::discover(repo).and_then(|r| {
        let tip = r.refname_to_id(&full)?;
        Ok(tip == id || r.graph_descendant_of(tip, id)?)
    });
    // The branch may have been rewritten since the menu was opened.
    if !still_there.unwrap_or(false) {
        return Err(fail("The branch changed in the meantime, so nothing was done. Try again."));
    }
    let out = git(repo, env, true, &["push", "--", &remote, &format!("{id}:{full}")], &[], None)
        .map_err(|e| if e.rejected { fail(NOT_AHEAD) } else { e })?;
    if start_tracking {
        // `push -u` works only when a branch is pushed, not a commit.
        git(repo, env, false, &["config", &format!("branch.{branch}.remote"), &remote], &[], None)?;
        git(repo, env, false, &["config", &format!("branch.{branch}.merge"), &full], &[], None)?;
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use git2::Repository;

    use crate::{partial_push, ref_state, run_op, GitEnv, Oid, Op, PartialPush};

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

    #[test]
    fn pushes_a_branch_only_up_to_a_commit() {
        let root = std::env::temp_dir().join(format!("gc-push-up-to-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let (server, dir) = (root.join("server.git"), root.join("work"));
        Repository::init_bare(&server).unwrap();
        Repository::init(&dir).unwrap();
        let env = GitEnv { identity: Some(("t".into(), "t@example.com".into())), ..GitEnv::default() };
        let out = |repo: &Path, args: &[&str]| super::git(repo, &env, false, args, &[], None).unwrap().trim().to_owned();
        let commit = |name: &str| -> Oid {
            std::fs::write(dir.join(name), name).unwrap();
            run_op(&dir, &env, &Op::Commit { message: name.into(), amend: false, all: true }).unwrap();
            out(&dir, &["rev-parse", "HEAD"]).parse().unwrap()
        };
        let branch = "özellik/a.b";
        let push = |id| run_op(&dir, &env, &Op::PushUpTo { branch: branch.into(), id });
        let plan = |id| partial_push(&dir, branch, id).unwrap();
        let ready = |remote: &str, commits| Some(PartialPush::Ready { to: format!("{remote}/{branch}"), commits });
        let blocked = |id, why: &str| matches!(plan(id), Some(PartialPush::Blocked(w)) if w.contains(why));
        let on_server = || out(&server, &["rev-parse", &format!("refs/heads/{branch}")]);

        let base = commit("base");
        out(&dir, &["branch", "-M", "main"]);
        out(&dir, &["switch", "-c", branch]);
        let (one, two, three) = (commit("one"), commit("two"), commit("three"));
        assert_eq!(plan(one), None, "no remote");
        assert!(push(one).unwrap_err().message.contains("no remote"));

        // Not on the remote yet: the push creates the branch there and starts tracking it.
        out(&dir, &["remote", "add", "origin", server.to_str().unwrap()]);
        assert_eq!(plan(one), ready("origin", 2));
        out(&dir, &["push", "origin", "main"]);
        assert_eq!((plan(base), plan(one), plan(two), plan(three)), (None, ready("origin", 1), ready("origin", 2), None));
        std::fs::write(dir.join("dirty"), "kept").unwrap();
        let before = ref_state(&dir).unwrap();
        push(one).unwrap();
        assert_eq!(on_server(), one.to_string());
        assert_eq!(out(&dir, &["rev-parse", "--abbrev-ref", "@{upstream}"]), format!("origin/{branch}"));
        assert_eq!(ref_state(&dir).unwrap(), before);
        assert!(dir.join("dirty").exists());
        std::fs::remove_file(dir.join("dirty")).unwrap();
        assert_eq!((plan(one), plan(two)), (None, ready("origin", 1)));

        // The remote moved on: nothing is overwritten, whether the app has fetched that yet or not.
        out(&dir, &["branch", "theirs", &one.to_string()]);
        out(&dir, &["switch", "theirs"]);
        let theirs = commit("theirs");
        out(&dir, &["push", server.to_str().unwrap(), &format!("theirs:refs/heads/{branch}")]);
        let e = push(two).unwrap_err();
        assert!(e.message.contains("aren't in this commit's history") && !e.rejected);
        out(&dir, &["fetch", "origin"]);
        assert!(blocked(two, "aren't in this commit's history"));
        assert_eq!(on_server(), theirs.to_string());

        // A commit that is not (or no longer) in the branch isn't pushed.
        assert_eq!(plan(theirs), None);
        assert!(push(theirs).unwrap_err().message.contains("changed in the meantime"));

        // Deleted on the remote: the upstream is only a setting now, and the push brings the branch back.
        out(&server, &["update-ref", "-d", &format!("refs/heads/{branch}")]);
        out(&dir, &["fetch", "--prune", "origin"]);
        assert_eq!(plan(two), ready("origin", 2));
        push(two).unwrap();
        assert_eq!(on_server(), two.to_string());

        // As with `git switch -c x origin/main`: the upstream has another name.
        out(&dir, &["branch", "--set-upstream-to=origin/main", branch]);
        assert!(blocked(two, "another name"));
        assert!(push(two).unwrap_err().message.contains("another name"));
        assert_eq!(out(&server, &["rev-parse", "main"]), base.to_string());

        // A fork as the push remote: that is where it goes, and the upstream stays.
        let fork = root.join("fork.git");
        Repository::init_bare(&fork).unwrap();
        out(&dir, &["remote", "add", "fork", fork.to_str().unwrap()]);
        out(&dir, &["config", "remote.pushDefault", "fork"]);
        assert_eq!(plan(two), ready("fork", 3));
        push(two).unwrap();
        assert_eq!(out(&fork, &["rev-parse", &format!("refs/heads/{branch}")]), two.to_string());
        assert_eq!(out(&dir, &["rev-parse", "--abbrev-ref", &format!("{branch}@{{upstream}}")]), "origin/main");

        // Someone else's pull request, checked out to look at it.
        out(&dir, &["config", &format!("branch.{branch}.merge"), "refs/pull/8/head"]);
        assert_eq!(plan(two), None);
        let _ = std::fs::remove_dir_all(&root);
    }
}
