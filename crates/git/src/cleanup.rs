//! Local branches that have probably served their purpose.

use std::collections::HashSet;
use std::path::Path;

use git2::{BranchType, Oid, Repository};

/// A local branch offered for cleanup: merged, or tracking a remote branch that no longer exists.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StaleBranch {
    pub name: String,
    pub target: Oid,
    /// Its upstream is configured but the tracking branch is gone (deleted on the server, then pruned).
    pub gone: bool,
    /// Every commit is in the main branch.
    pub merged: bool,
    /// Commits that are neither in the main branch nor on any remote.
    pub only_here: usize,
    /// Safe to tick by default: nothing would be lost and it is not a branch that was just started.
    pub suggested: bool,
}

/// Never offers a checked-out branch (in any worktree) or a main branch (`origin/HEAD`, `main`,
/// `master`, `develop`). "Merged" is measured against the main branch, local or on `origin`;
/// a repository without one falls back to HEAD.
pub fn stale_branches(path: &Path) -> Result<Vec<StaleBranch>, git2::Error> {
    let repo = Repository::open(path)?;
    let default = repo.find_reference("refs/remotes/origin/HEAD").ok().and_then(|r| {
        let target = r.symbolic_target().ok().flatten()?;
        target.strip_prefix("refs/remotes/origin/").map(str::to_owned)
    });
    let mains: Vec<&str> = default.as_deref().into_iter().chain(["main", "master", "develop"]).collect();
    let mut bases: Vec<Oid> = mains
        .iter()
        .flat_map(|n| [format!("refs/heads/{n}"), format!("refs/remotes/origin/{n}")])
        .filter_map(|r| repo.refname_to_id(&r).ok())
        .collect();
    if bases.is_empty() {
        bases.extend(repo.head().ok().and_then(|h| h.target()));
    }
    let busy = checked_out(&repo)?;
    let config = repo.config()?.snapshot()?;

    let mut out = Vec::new();
    for item in repo.branches(Some(BranchType::Local))? {
        let (b, _) = item?;
        let (Some(name), Some(target)) = (b.name()?, b.get().target()) else { continue };
        if mains.contains(&name) || busy.contains(&format!("refs/heads/{name}")) {
            continue;
        }
        let gone = b.upstream().is_err()
            && config.get_string(&format!("branch.{name}.merge")).is_ok()
            && !crate::checkout_pr::follows_elsewhere(&repo, name)?;
        let mut merged = false;
        for &base in &bases {
            merged |= base == target || repo.graph_descendant_of(base, target)?;
        }
        if !gone && !merged {
            continue;
        }
        let only_here = if merged {
            0
        } else {
            let mut walk = repo.revwalk()?;
            walk.push(target)?;
            walk.hide_glob("refs/remotes")?;
            for &base in &bases {
                walk.hide(base)?;
            }
            walk.count()
        };
        // A branch without commits of its own is most likely new work. Its upstream says nothing:
        // git sets one by itself when the branch starts from `origin/main`.
        let fresh = !gone && bases.contains(&target);
        out.push(StaleBranch { name: name.to_owned(), target, gone, merged, only_here, suggested: only_here == 0 && !fresh });
    }
    out.sort_by(|a, b| a.name.cmp(&b.name));
    Ok(out)
}

/// Full ref names that some worktree has checked out; git refuses to delete those.
fn checked_out(repo: &Repository) -> Result<HashSet<String>, git2::Error> {
    let head_of = |r: Repository| {
        let head = r.find_reference("HEAD").ok()?;
        head.symbolic_target().ok().flatten().map(str::to_owned)
    };
    let mut out = HashSet::new();
    // `commondir` is the main worktree's git directory, even when `repo` is a linked worktree.
    out.extend(Repository::open(repo.commondir()).ok().and_then(head_of));
    for name in repo.worktrees()?.iter().flatten().flatten() {
        let worktree = repo.find_worktree(name)?;
        out.extend(Repository::open_from_worktree(&worktree).ok().and_then(head_of));
    }
    out.extend(repo.find_reference("HEAD").ok().and_then(|h| h.symbolic_target().ok().flatten().map(str::to_owned)));
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{run_op, GitEnv, Op};

    #[test]
    fn finds_merged_and_gone_branches() {
        let root = std::env::temp_dir().join(format!("gc-cleanup-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let dir = root.join("repo");
        std::fs::create_dir_all(&dir).unwrap();
        let env = GitEnv { identity: Some(("t".into(), "t@example.com".into())), ..GitEnv::default() };
        crate::init_repo(&dir, &env).unwrap();
        let git = |args: &[&str]| {
            let mut cmd = env.command(&dir, false);
            cmd.args(args);
            let out = crate::run(cmd, None).unwrap();
            assert!(out.ok, "{args:?}: {}", out.stderr);
        };
        let commit = |file: &str| {
            std::fs::write(dir.join(file), file).unwrap();
            run_op(&dir, &env, &Op::StageAll).unwrap();
            run_op(&dir, &env, &Op::Commit { message: file.into(), amend: false, all: false }).unwrap();
        };

        git(&["symbolic-ref", "HEAD", "refs/heads/main"]);
        commit("a");
        git(&["branch", "done"]);
        commit("b");
        git(&["branch", "fresh"]);
        git(&["branch", "--track", "tracked", "main"]);
        git(&["remote", "add", "origin", "nowhere"]);
        // `squashed` and `pushed` lose their remote branch; only `pushed`'s commit survives elsewhere.
        for name in ["squashed", "pushed", "open"] {
            git(&["checkout", "-q", "-b", name, "main"]);
            commit(name);
        }
        git(&["update-ref", "refs/remotes/origin/keep", "pushed"]);
        for name in ["squashed", "pushed"] {
            git(&["config", &format!("branch.{name}.remote"), "origin"]);
            git(&["config", &format!("branch.{name}.merge"), &format!("refs/heads/{name}")]);
        }
        git(&["checkout", "-q", "-b", "current", "done"]);
        git(&["worktree", "add", "-q", "-b", "elsewhere", "../linked", "done"]);

        let found = stale_branches(&dir).unwrap();
        let summary: Vec<_> = found.iter().map(|b| (b.name.as_str(), b.gone, b.merged, b.only_here, b.suggested)).collect();
        assert_eq!(
            summary,
            [
                ("done", false, true, 0, true),
                ("fresh", false, true, 0, false),
                ("pushed", true, false, 0, true),
                ("squashed", true, false, 1, false),
                ("tracked", false, true, 0, false),
            ]
        );
        // Seen from the linked worktree, the main worktree's branch stays protected.
        assert_eq!(stale_branches(&root.join("linked")).unwrap(), found);
        let _ = std::fs::remove_dir_all(&root);
    }
}
