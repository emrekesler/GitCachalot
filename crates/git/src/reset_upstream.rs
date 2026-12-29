//! Make a local branch the same as its remote branch again, for example after someone rewrote that one and force pushed.
//!
//! Unlike `git reset --hard`, uncommitted changes and files git doesn't track are kept: if any of them is in the way,
//! nothing changes.

use std::collections::HashSet;
use std::path::Path;

use git2::{Oid, Repository, RepositoryState};

use crate::cli::GitEnv;
use crate::discard::{ignored_in_the_way, stdout};
use crate::fixup::{error, lib, BUSY};
use crate::ops::{git, OpError};
use crate::upstream::configured_upstream;

const CHANGED: &str = "The branch changed in the meantime, so nothing was done. Try again.";
const UNCOMMITTED: &str = "Nothing was changed: your uncommitted changes in these files are in the way. Commit, stash or discard them first.";
const UNTRACKED: &str = "Nothing was changed: an untracked or ignored file would be overwritten. Move it away first.";

/// A commit that leaves the branch.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LeavingCommit {
    pub id: Oid,
    pub summary: String,
    /// Another branch or a tag has it, or the remote branch has a commit with the same changes (after a rebase).
    pub kept: bool,
}

/// What the user needs to know before `branch` goes to its upstream, as it was at the last fetch.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UpstreamReset {
    pub branch: String,
    /// The newest commit of `branch`.
    pub from: Oid,
    /// Full ref, `refs/remotes/origin/x`.
    pub upstream: String,
    /// The newest commit of `upstream`.
    pub to: Oid,
    /// Newest first.
    pub commits: Vec<LeavingCommit>,
}

pub fn upstream_reset(workdir: &Path, env: &GitEnv, branch: &str) -> Result<UpstreamReset, OpError> {
    let repo = Repository::open(workdir).map_err(lib)?;
    let upstream = configured_upstream(workdir, branch).map_err(lib)?.filter(|u| u.exists && u.name.starts_with("refs/remotes/"));
    let upstream = upstream.ok_or_else(|| error("This branch doesn't track a remote branch."))?.name;
    let full = format!("refs/heads/{branch}");
    let (from, to) = (repo.refname_to_id(&full).map_err(lib)?, repo.refname_to_id(&upstream).map_err(lib)?);

    let elsewhere_missing = (|| {
        let mut walk = repo.revwalk()?;
        walk.push(from)?;
        for r in repo.references()? {
            let r = r?;
            let name = r.name_bytes();
            if name != full.as_bytes()
                && [&b"refs/heads/"[..], b"refs/remotes/", b"refs/tags/"].iter().any(|p| name.starts_with(p))
                // A tag may also hold a file.
                && let Ok(c) = r.peel_to_commit()
            {
                walk.hide(c.id())?;
            }
        }
        walk.collect::<Result<HashSet<Oid>, _>>()
    })()
    .map_err(lib)?;

    // `=`: the other side has a commit with the same changes.
    let list = stdout(workdir, env, &["rev-list", "--topo-order", "--cherry-mark", "--right-only", &format!("{to}...{from}"), "--"])?;
    let mut commits = Vec::new();
    for line in list.lines() {
        let id = Oid::from_str(line.trim_start_matches(['=', '+'])).map_err(lib)?;
        let c = repo.find_commit(id).map_err(lib)?;
        let summary = c.summary_bytes().map(|s| String::from_utf8_lossy(s).into_owned()).unwrap_or_default();
        commits.push(LeavingCommit { id, summary, kept: line.starts_with('=') || !elsewhere_missing.contains(&id) });
    }
    Ok(UpstreamReset { branch: branch.to_owned(), from, upstream, to, commits })
}

/// `from`, `upstream` and `to`: as in the `UpstreamReset` the user agreed to; refused if that has changed.
pub(crate) fn reset_to_upstream(workdir: &Path, env: &GitEnv, branch: &str, from: Oid, upstream: &str, to: Oid) -> Result<String, OpError> {
    let repo = Repository::open(workdir).map_err(lib)?;
    if repo.state() != RepositoryState::Clean || repo.index().map_err(lib)?.has_conflicts() {
        return Err(error(BUSY));
    }
    let full = format!("refs/heads/{branch}");
    let tip = |name: &str| repo.refname_to_id(name).ok();
    if tip(&full) != Some(from) || tip(upstream) != Some(to) {
        return Err(error(CHANGED));
    }
    let git = |args: &[&str]| git(workdir, env, false, args, &[], None);
    let (old, new) = (from.to_string(), to.to_string());
    let ignore_case = repo.config().and_then(|c| c.get_bool("core.ignorecase")).unwrap_or(false);
    // On Windows and macOS `git switch Topic` checks out `topic`, but HEAD then says `Topic`. Git wouldn't notice that
    // `branch -f` moves the checked-out branch.
    let checked_out = repo.find_reference("HEAD").is_ok_and(|h| {
        let head = h.symbolic_target_bytes().map(String::from_utf8_lossy).unwrap_or_default();
        head == full || (ignore_case && head.to_lowercase() == full.to_lowercase())
    });
    if !checked_out {
        // Git refuses this if another worktree has the branch checked out.
        return git(&["branch", "--no-track", "-f", "--", branch, &new]);
    }
    // Another worktree forced onto the same branch would see the difference as staged changes in reverse.
    if git(&["worktree", "list", "--porcelain"])?.lines().filter(|l| l.strip_prefix("branch ") == Some(full.as_str())).count() > 1 {
        return Err(error("Nothing was changed: the branch is also checked out in another worktree."));
    }

    // Git itself writes over ignored files, and misses names that differ only in letter case.
    let added = stdout(workdir, env, &["diff-tree", "-r", "-z", "--name-only", "--no-renames", "--diff-filter=A", &old, &new])?;
    let others = stdout(workdir, env, &["ls-files", "-z", "--others"])?;
    if let Some(path) = ignored_in_the_way(&added, &others, ignore_case) {
        return Err(error(format!("{UNTRACKED}\n{path}")));
    }
    // `switch` and not `reset`: it keeps staged and unstaged changes, and stops if a file it has to change has any.
    git(&["switch", "--no-track", "--no-overwrite-ignore", "-C", branch, &new]).map_err(|e| {
        if tip(&full) == Some(to) {
            return error(format!("The branch was reset, but the post-checkout hook failed afterwards.\n{}", e.message));
        }
        // Git lists the files on lines of their own, each after a tab.
        let files: Vec<&str> = e.message.lines().filter_map(|l| l.strip_prefix('\t')).collect();
        let reason = if e.message.contains("local changes") {
            UNCOMMITTED
        } else if e.message.contains("untracked") {
            UNTRACKED
        } else {
            return e;
        };
        error(format!("{reason}\n{}", files.join("\n")))
    })
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::path::PathBuf;

    use super::*;
    use crate::{load, ref_state, run_op, Op};

    struct Fixture {
        dir: PathBuf,
        env: GitEnv,
    }

    impl Fixture {
        /// `topic` and `origin/topic` split after `First`. `origin/topic` has a rebased copy of `Shared` and `Theirs`;
        /// `topic` has `Shared` and `Mine`, and is checked out.
        fn new(name: &str) -> Self {
            let dir = std::env::temp_dir().join(format!("gc-reset-upstream-{name}-{}", std::process::id()));
            let _ = fs::remove_dir_all(&dir);
            fs::create_dir_all(&dir).unwrap();
            let env = GitEnv { identity: Some(("t".into(), "t@example.com".into())), ..GitEnv::default() };
            let f = Fixture { dir, env };
            f.git(&["init", "-q", "-b", "main"]);
            f.git(&["config", "core.autocrlf", "false"]);
            f.git(&["remote", "add", "origin", "nowhere"]);
            f.commit("a.txt", "one\n", "First");
            f.git(&["switch", "-qc", "server"]);
            f.commit("theirs.txt", "theirs\n", "Theirs");
            f.commit("shared.txt", "shared\n", "Shared");
            f.git(&["switch", "-qc", "topic", "main"]);
            f.commit("shared.txt", "shared\n", "Shared");
            f.commit("a.txt", "mine\n", "Mine");
            f.git(&["update-ref", "refs/remotes/origin/topic", "server"]);
            f.git(&["branch", "-qD", "server"]);
            f.git(&["branch", "-q", "--set-upstream-to=origin/topic", "topic"]);
            f
        }

        fn git(&self, args: &[&str]) -> String {
            stdout(&self.dir, &self.env, args).unwrap().trim_end().to_owned()
        }

        fn write(&self, path: &str, text: &str) {
            let path = self.dir.join(path);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, text).unwrap();
        }

        fn read(&self, path: &str) -> String {
            fs::read_to_string(self.dir.join(path)).unwrap()
        }

        fn commit(&self, path: &str, text: &str, message: &str) {
            self.write(path, text);
            self.git(&["add", "-A"]);
            self.git(&["commit", "-qm", message]);
        }

        fn info(&self) -> UpstreamReset {
            upstream_reset(&self.dir, &self.env, "topic").unwrap()
        }

        fn reset(&self, i: &UpstreamReset) -> Result<String, OpError> {
            let op = Op::ResetToUpstream { branch: i.branch.clone(), from: i.from, upstream: i.upstream.clone(), to: i.to };
            assert!(op.undoable());
            run_op(&self.dir, &self.env, &op)
        }

        fn state(&self) -> (String, String) {
            (self.git(&["for-each-ref"]), self.git(&["status", "--porcelain", "--ignored"]))
        }

        /// Refused with this message, and nothing changed.
        #[track_caller]
        fn refuses(&self, i: &UpstreamReset, message: &str) {
            let before = self.state();
            assert_eq!(self.reset(i).unwrap_err().message, message);
            assert_eq!(self.state(), before);
        }
    }

    impl Drop for Fixture {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.dir);
        }
    }

    fn kept(i: &UpstreamReset) -> Vec<(&str, bool)> {
        i.commits.iter().map(|c| (c.summary.as_str(), c.kept)).collect()
    }

    #[test]
    fn tells_which_commits_would_be_gone() {
        let f = Fixture::new("info");
        assert_eq!(kept(&f.info()), [("Mine", false), ("Shared", true)]);
        // A tag for something that isn't a commit doesn't stand in the way.
        f.git(&["tag", "file", "HEAD:a.txt"]);
        assert_eq!(kept(&f.info()), [("Mine", false), ("Shared", true)]);
        f.git(&["tag", "-a", "-m", "x", "v1"]);
        assert_eq!(kept(&f.info()), [("Mine", true), ("Shared", true)]);

        f.git(&["branch", "--unset-upstream", "topic"]);
        assert!(upstream_reset(&f.dir, &f.env, "topic").unwrap_err().message.contains("doesn't track"));
    }

    #[test]
    fn resets_the_checked_out_branch_and_keeps_uncommitted_changes() {
        let f = Fixture::new("current");
        f.commit("b.txt", "b\n", "Another");
        f.git(&["update-ref", "refs/remotes/origin/topic", &f.git(&["commit-tree", "-p", "origin/topic", "-m", "Theirs too", "HEAD^{tree}"])]);
        f.write("b.txt", "staged\n");
        f.git(&["add", "b.txt"]);
        f.write("b.txt", "unstaged\n");
        f.write("new.txt", "new\n");
        let (i, before) = (f.info(), ref_state(&f.dir).unwrap());
        f.reset(&i).unwrap();
        assert_eq!(f.git(&["rev-parse", "topic"]), i.to.to_string());
        assert_eq!(f.git(&["symbolic-ref", "HEAD"]), "refs/heads/topic");
        assert_eq!(f.git(&["rev-parse", "--abbrev-ref", "topic@{upstream}"]), "origin/topic");
        assert_eq!(f.git(&["status", "--porcelain"]), "MM b.txt\n?? new.txt");
        assert_eq!((f.git(&["show", ":b.txt"]), f.read("b.txt")), ("staged".into(), "unstaged\n".into()));

        f.git(&["checkout", "-q", "HEAD", "--", "b.txt"]);
        run_op(&f.dir, &f.env, &Op::Restore { label: String::new(), to: before.clone(), soft: false, undo: true }).unwrap();
        assert_eq!(ref_state(&f.dir).unwrap(), before);
    }

    #[test]
    fn resets_a_branch_that_is_not_checked_out() {
        let f = Fixture::new("other");
        f.git(&["switch", "-q", "main"]);
        f.write("a.txt", "dirty\n");
        let i = f.info();
        f.reset(&i).unwrap();
        assert_eq!(f.git(&["rev-parse", "topic"]), i.to.to_string());
        assert_eq!((f.git(&["symbolic-ref", "HEAD"]), f.read("a.txt")), ("refs/heads/main".into(), "dirty\n".into()));
        let snap = load(&f.dir, 10).unwrap();
        let topic = snap.branches.iter().find(|b| b.name == "topic").unwrap();
        assert_eq!((topic.upstream.as_deref(), topic.ahead, topic.behind), (Some("origin/topic"), 0, 0));
    }

    #[test]
    fn changes_and_files_in_the_way_are_kept() {
        let f = Fixture::new("in-the-way");
        let i = f.info();
        // `a.txt` differs between the two.
        f.write("a.txt", "not committed\n");
        f.refuses(&i, &format!("{UNCOMMITTED}\na.txt"));
        f.git(&["add", "a.txt"]);
        f.refuses(&i, &format!("{UNCOMMITTED}\na.txt"));
        f.git(&["checkout", "-q", "HEAD", "--", "a.txt"]);

        f.write("theirs.txt", "untracked\n");
        f.refuses(&i, &format!("{UNTRACKED}\ntheirs.txt"));
        f.write(".git/info/exclude", "theirs.txt\n");
        f.refuses(&i, &format!("{UNTRACKED}\ntheirs.txt"));
        assert_eq!(f.read("theirs.txt"), "untracked\n");
    }

    #[test]
    fn refuses_if_something_changed_or_is_going_on() {
        let f = Fixture::new("changed");
        let i = f.info();
        let tip = i.to.to_string();
        f.git(&["update-ref", "refs/remotes/origin/topic", "main"]);
        f.refuses(&i, CHANGED);
        f.git(&["update-ref", "refs/remotes/origin/topic", &tip]);
        f.commit("late.txt", "late\n", "Late");
        f.refuses(&i, CHANGED);

        let i = f.info();
        // Another worktree on the same branch.
        let tree = f.dir.with_extension("tree");
        let _ = fs::remove_dir_all(&tree);
        f.git(&["worktree", "add", "-qf", tree.to_str().unwrap(), "topic"]);
        f.refuses(&i, "Nothing was changed: the branch is also checked out in another worktree.");
        f.git(&["switch", "-q", "main"]);
        assert!(f.reset(&i).is_err());
        assert_eq!(f.git(&["rev-parse", "topic"]), i.from.to_string());
        f.git(&["worktree", "remove", "--force", tree.to_str().unwrap()]);

        f.git(&["switch", "-q", "topic"]);
        f.write(".git/MERGE_HEAD", &format!("{tip}\n"));
        f.refuses(&i, BUSY);
    }

    #[test]
    fn a_branch_checked_out_in_other_letter_case_takes_its_files_along() {
        let f = Fixture::new("case");
        f.git(&["config", "core.ignorecase", "true"]);
        // On a disk that ignores case this is the same branch.
        f.git(&["update-ref", "refs/heads/Topic", "topic"]);
        f.git(&["symbolic-ref", "HEAD", "refs/heads/Topic"]);
        let i = f.info();
        f.reset(&i).unwrap();
        assert_eq!((f.git(&["rev-parse", "HEAD"]), f.git(&["status", "--porcelain"])), (i.to.to_string(), String::new()));
        assert_eq!(f.read("theirs.txt"), "theirs\n");
    }

    #[cfg(unix)]
    #[test]
    fn a_failing_hook_is_reported_as_such() {
        use std::os::unix::fs::PermissionsExt;
        let f = Fixture::new("hook");
        f.write(".git/hooks/post-checkout", "#!/bin/sh\necho no luck\nexit 1\n");
        fs::set_permissions(f.dir.join(".git/hooks/post-checkout"), fs::Permissions::from_mode(0o755)).unwrap();
        let i = f.info();
        let e = f.reset(&i).unwrap_err().message;
        assert!(e.starts_with("The branch was reset, but") && e.contains("no luck"), "{e}");
        assert_eq!((f.git(&["rev-parse", "HEAD"]), f.git(&["status", "--porcelain"])), (i.to.to_string(), String::new()));
    }
}
