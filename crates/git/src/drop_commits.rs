//! Take commits out of the checked-out branch.
//!
//! An interactive rebase does the work, so that conflicts with later commits are resolved like in any other rebase.
//! What git wouldn't notice is checked first: a history that changed since the user was asked, and ignored files that
//! the rebase would write over.

use std::collections::{BTreeSet, HashSet};
use std::path::Path;

use git2::{Commit, FileMode, Oid, Repository, RepositoryState};

use crate::change_author::any_pushed;
use crate::cli::GitEnv;
use crate::discard::{ignored_in_the_way, stdout};
use crate::fixup::{error, lib, BUSY, NOT_REWRITABLE, SHALLOW};
use crate::move_commits::CHANGED;
use crate::ops::{interactive_rebase, rebased, OpError, TodoAction, TodoItem};

/// What the user needs to know before dropping commits.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CommitDrop {
    /// The checked-out branch (`None` if detached) and its newest commit.
    pub branch: Option<String>,
    pub head: Oid,
    /// The commits to drop, newest first.
    pub commits: Vec<(Oid, String)>,
    /// How many commits are applied again without them.
    pub later: usize,
    /// Some of the commits are in a remote branch, as far as the last fetch knows.
    pub pushed: bool,
}

pub fn commit_drop(workdir: &Path, env: &GitEnv, ids: &[Oid]) -> Result<CommitDrop, OpError> {
    let repo = Repository::open(workdir).map_err(lib)?;
    let (branch, head) = checked_out(&repo)?;
    let ids: HashSet<Oid> = ids.iter().copied().collect();
    let chain = chain(&repo, head, &ids)?;
    refuse_overwriting(workdir, env, &repo, &chain)?;
    let commits: Vec<_> = chain.iter().filter(|c| ids.contains(&c.id())).map(|c| (c.id(), summary(c))).collect();
    let pushed = any_pushed(&repo, &Vec::from_iter(ids)).map_err(lib)?;
    Ok(CommitDrop { branch, head, later: chain.len() - commits.len(), commits, pushed })
}

/// `branch` and `head`: what was checked out when the user was asked.
pub(crate) fn drop_commits(workdir: &Path, env: &GitEnv, ids: &[Oid], branch: Option<&str>, head: Oid) -> Result<String, OpError> {
    let repo = Repository::open(workdir).map_err(lib)?;
    let now = checked_out(&repo)?;
    // The list for git is made from this history; a commit added since then would silently be missing from it.
    if (now.0.as_deref(), now.1) != (branch, head) {
        return Err(error(CHANGED));
    }
    let ids: HashSet<Oid> = ids.iter().copied().collect();
    let chain = chain(&repo, head, &ids)?;
    refuse_overwriting(workdir, env, &repo, &chain)?;
    let Some(oldest) = chain.last() else { return Err(error(NOT_REWRITABLE)) };
    let onto = oldest.parent_id(0).map_err(lib)?.to_string();
    let todo = |c: &Commit| TodoItem {
        action: if ids.contains(&c.id()) { TodoAction::Drop } else { TodoAction::Pick },
        id: c.id(),
        summary: summary(c),
        message: String::new(),
    };
    let items: Vec<TodoItem> = chain.iter().rev().map(todo).collect();
    // `--empty=drop`: a later commit that only undid a dropped one has nothing left to do; git would stop there.
    rebased(interactive_rebase(workdir, env, &onto, &items, &["--autostash", "--empty=drop"])?)
}

/// The checked-out branch and its commit, if nothing is in progress.
fn checked_out(repo: &Repository) -> Result<(Option<String>, Oid), OpError> {
    if repo.state() != RepositoryState::Clean || repo.index().map_err(lib)?.has_conflicts() {
        return Err(error(BUSY));
    }
    let head = repo.head().map_err(lib)?;
    let branch = if head.is_branch() { Some(String::from_utf8_lossy(head.shorthand_bytes()).into_owned()) } else { None };
    Ok((branch, head.peel_to_commit().map_err(lib)?.id()))
}

fn summary(c: &Commit) -> String {
    c.summary_bytes().map(|s| String::from_utf8_lossy(s).into_owned()).unwrap_or_default()
}

/// The commits from `head` back to the oldest of `ids`, newest first. Every one of them has exactly one parent.
fn chain<'r>(repo: &'r Repository, head: Oid, ids: &HashSet<Oid>) -> Result<Vec<Commit<'r>>, OpError> {
    let mut out = Vec::new();
    let mut missing = ids.len();
    let mut c = repo.find_commit(head).map_err(lib)?;
    while missing > 0 {
        let found = ids.contains(&c.id());
        match c.parent_count() {
            1 => {}
            // At the edge of a shallow clone the parent is hidden.
            0 if found && repo.is_shallow() => return Err(error(SHALLOW)),
            0 if found => return Err(error("The first commit can't be dropped: the later ones have nothing else to build on.")),
            _ => return Err(error(NOT_REWRITABLE)),
        }
        missing -= usize::from(found);
        let parent = if missing > 0 { Some(c.parent(0).map_err(lib)?) } else { None };
        out.push(c);
        let Some(parent) = parent else { break };
        c = parent;
    }
    Ok(out)
}

/// The rebase goes back to old versions of the files. Git would write over an ignored file that was tracked then
/// without asking, for example a configuration file that git stopped tracking in one of these commits.
fn refuse_overwriting(workdir: &Path, env: &GitEnv, repo: &Repository, chain: &[Commit]) -> Result<(), OpError> {
    let ignore_case = repo.config().and_then(|c| c.get_bool("core.ignorecase")).unwrap_or(false);
    let key = |p: &str| if ignore_case { p.to_lowercase() } else { p.to_owned() };
    // Files that git stopped tracking without a commit yet: setting the changes aside brings them back as well.
    let head = stdout(workdir, env, &["ls-tree", "-r", "-z", "--name-only", "HEAD"])?;
    let mut written: BTreeSet<String> = head.split('\0').map(str::to_owned).collect();
    for c in chain {
        let trees = c.parent(0).and_then(|p| Ok((p.tree()?, c.tree()?))).map_err(lib)?;
        let diff = repo.diff_tree_to_tree(Some(&trees.0), Some(&trees.1), None).map_err(lib)?;
        for d in diff.deltas() {
            // The folder of a submodule stays as it is.
            let files = [d.old_file(), d.new_file()].into_iter().filter(|f| f.mode() != FileMode::Commit);
            written.extend(files.filter_map(|f| f.path_bytes().map(|p| String::from_utf8_lossy(p).into_owned())));
        }
    }
    let index = stdout(workdir, env, &["ls-files", "-z"])?;
    let tracked: HashSet<String> = index.split('\0').map(key).collect();
    let written: Vec<String> = written.into_iter().filter(|p| !tracked.contains(&key(p))).collect();
    if written.is_empty() {
        return Ok(());
    }
    // Ignored ones too.
    let others = stdout(workdir, env, &["ls-files", "-z", "--others"])?;
    match ignored_in_the_way(&written.join("\0"), &others, ignore_case) {
        Some(path) => Err(error(format!("Nothing was dropped: git doesn't track this file any more, and an older version of it would replace yours. Move it away first.\n{path}"))),
        None => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::path::PathBuf;

    use super::*;
    use crate::cli::run;
    use crate::{ref_state, run_op, Op};

    struct Repo {
        root: PathBuf,
        dir: PathBuf,
        env: GitEnv,
    }

    impl Repo {
        /// `main` with the commits `one`, `two`, `three` and `four`, each adding a file of its name.
        fn new(name: &str) -> Self {
            let root = std::env::temp_dir().join(format!("gc-drop-{name}-{}", std::process::id()));
            let _ = fs::remove_dir_all(&root);
            fs::create_dir_all(root.join("work")).unwrap();
            // Stands in for the app, which git calls to get the list of commits.
            let helper = root.join("helper.sh");
            fs::write(&helper, "#!/bin/sh\ncp \"$GC_REBASE_TODO\" \"$2\"\n").unwrap();
            #[cfg(unix)]
            fs::set_permissions(&helper, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
            let env = GitEnv { identity: Some(("t".into(), "t@example.com".into())), helper_exe: helper, ..GitEnv::default() };
            let r = Self { dir: root.join("work"), root, env };
            r.git(&["init", "-q", "-b", "main"]);
            r.git(&["config", "core.autocrlf", "false"]);
            r.git(&["config", "commit.gpgsign", "false"]);
            for name in ["one", "two", "three", "four"] {
                r.commit(name, name);
            }
            r
        }

        fn try_git(&self, args: &[&str]) -> Result<String, String> {
            let mut cmd = self.env.command(&self.dir, false);
            cmd.args(args);
            let out = run(cmd, None).unwrap();
            if out.ok { Ok(out.stdout.trim_end().to_owned()) } else { Err(out.stderr) }
        }

        fn git(&self, args: &[&str]) -> String {
            self.try_git(args).unwrap_or_else(|e| panic!("{args:?}: {e}"))
        }

        fn write(&self, file: &str, text: &str) {
            fs::write(self.dir.join(file), text).unwrap();
        }

        fn read(&self, file: &str) -> String {
            fs::read_to_string(self.dir.join(file)).unwrap()
        }

        /// The message is the name of the file.
        fn commit(&self, file: &str, text: &str) {
            self.write(file, text);
            self.git(&["add", "-A"]);
            self.git(&["commit", "-q", "-m", file]);
        }

        fn id(&self, rev: &str) -> Oid {
            Oid::from_str(&self.git(&["rev-parse", rev])).unwrap()
        }

        fn ids(&self, revs: &[&str]) -> Vec<Oid> {
            revs.iter().map(|r| self.id(r)).collect()
        }

        fn log(&self) -> String {
            self.git(&["log", "--format=%s"]).replace('\n', " ")
        }

        fn info(&self, revs: &[&str]) -> Result<CommitDrop, String> {
            commit_drop(&self.dir, &self.env, &self.ids(revs)).map_err(|e| e.message)
        }

        fn drop(&self, revs: &[&str]) -> Result<String, String> {
            let ids = self.ids(revs);
            let branch = self.try_git(&["symbolic-ref", "--short", "-q", "HEAD"]).ok();
            run_op(&self.dir, &self.env, &Op::DropCommits { ids, branch, head: self.id("HEAD") }).map_err(|e| e.message)
        }

        /// The dialog doesn't open, and the operation itself refuses as well and changes nothing.
        fn refuses(&self, revs: &[&str], reason: &str) {
            let state = || (self.git(&["rev-parse", "HEAD"]), self.git(&["status", "--porcelain"]), self.git(&["stash", "list"]));
            let before = state();
            for e in [self.info(revs).unwrap_err(), self.drop(revs).unwrap_err()] {
                assert!(e.contains(reason), "{e}");
            }
            assert_eq!(state(), before);
        }
    }

    impl Drop for Repo {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.root);
        }
    }

    #[test]
    fn drops_commits_that_are_not_next_to_each_other() {
        let r = Repo::new("scattered");
        r.write("one", "not committed");
        r.write("untracked", "mine");
        r.git(&["branch", "other"]);
        let info = r.info(&["HEAD~2", "HEAD"]).unwrap();
        assert_eq!((info.branch.as_deref(), info.later, info.pushed), (Some("main"), 1, false));
        assert_eq!(info.commits.iter().map(|c| c.1.as_str()).collect::<Vec<_>>(), ["four", "two"]);
        let before = ref_state(&r.dir).unwrap();
        r.drop(&["HEAD~2", "HEAD"]).unwrap();
        assert_eq!(r.log(), "three one");
        assert!(!r.dir.join("two").exists() && !r.dir.join("four").exists());
        assert_eq!((r.read("one").as_str(), r.read("untracked").as_str()), ("not committed", "mine"));
        assert_eq!(r.git(&["log", "--format=%s", "other"]).lines().count(), 4);

        r.git(&["checkout", "-q", "one"]);
        let op = Op::Restore { label: String::new(), to: before, soft: false, undo: true };
        run_op(&r.dir, &r.env, &op).unwrap();
        assert_eq!(r.log(), "four three two one");
    }

    #[test]
    fn drops_only_the_newest_or_on_a_detached_head() {
        let r = Repo::new("newest");
        r.drop(&["HEAD"]).unwrap();
        assert_eq!(r.log(), "three two one");
        r.git(&["switch", "-q", "--detach"]);
        assert_eq!(r.info(&["HEAD~1"]).unwrap().branch, None);
        r.drop(&["HEAD~1"]).unwrap();
        assert_eq!(r.log(), "three one");
        assert_eq!(r.git(&["log", "--format=%s", "main"]).lines().count(), 3);
    }

    #[test]
    fn a_commit_that_only_undid_the_dropped_one_goes_too() {
        let r = Repo::new("undone");
        r.git(&["revert", "--no-edit", "HEAD~1"]);
        r.git(&["commit", "-q", "--allow-empty", "-m", "empty on purpose"]);
        r.drop(&["HEAD~3"]).unwrap();
        assert_eq!(r.log(), "empty on purpose four two one");
        assert_eq!(Repository::open(&r.dir).unwrap().state(), RepositoryState::Clean);
    }

    #[test]
    fn conflicts_stop_like_in_a_rebase() {
        let r = Repo::new("conflict");
        r.commit("one", "second version");
        r.commit("one", "third version");
        r.write("two", "not committed");
        let head = r.id("HEAD");
        assert!(r.drop(&["HEAD~1"]).unwrap_err().contains("CONFLICT"));
        assert_ne!(Repository::open(&r.dir).unwrap().state(), RepositoryState::Clean);
        run_op(&r.dir, &r.env, &Op::RebaseAbort).unwrap();
        assert_eq!((r.id("HEAD"), r.read("two").as_str()), (head, "not committed"));
    }

    #[test]
    fn refuses_what_cannot_be_rewritten() {
        let r = Repo::new("refuse");
        r.refuses(&["HEAD~3"], "The first commit can't be dropped");
        r.git(&["switch", "-qc", "side", "HEAD~1"]);
        r.commit("side", "side");
        r.git(&["switch", "-q", "main"]);
        r.refuses(&["side"], NOT_REWRITABLE);
        r.git(&["merge", "-q", "--no-edit", "side"]);
        r.refuses(&["HEAD"], NOT_REWRITABLE);
        r.refuses(&["HEAD~1"], NOT_REWRITABLE);
        // Above the merge it works.
        r.commit("five", "five");
        r.commit("six", "six");
        r.drop(&["HEAD~1"]).unwrap();
        assert!(r.log().starts_with("six Merge branch 'side'"), "{}", r.log());
    }

    #[test]
    fn refuses_when_something_else_is_checked_out_now() {
        let r = Repo::new("moved");
        let op = |r: &Repo| Op::DropCommits { ids: r.ids(&["HEAD~1"]), branch: Some("main".into()), head: r.id("HEAD") };
        let asked = op(&r);
        r.commit("five", "five");
        assert_eq!(run_op(&r.dir, &r.env, &asked).unwrap_err().message, CHANGED);
        let asked = op(&r);
        // The same commit, but another branch.
        r.git(&["switch", "-qc", "other"]);
        assert_eq!(run_op(&r.dir, &r.env, &asked).unwrap_err().message, CHANGED);
        assert_eq!(r.log(), "five four three two one");
    }

    #[test]
    fn never_writes_over_a_file_git_stopped_tracking() {
        let r = Repo::new("ignored");
        r.commit("config [1].ini", "old");
        r.git(&["rm", "-q", "--cached", "config [1].ini"]);
        r.commit(".gitignore", "*.ini\n");
        r.write("config [1].ini", "my password");
        let reason = "Nothing was dropped: git doesn't track this file any more";
        r.refuses(&["HEAD"], reason);
        // Kept out of both ends, but tracked in between.
        r.refuses(&["HEAD~2"], reason);
        assert_eq!(r.read("config [1].ini"), "my password");
        // Not committed yet: setting the changes aside would bring the old version back.
        r.git(&["rm", "-q", "--cached", "one"]);
        fs::remove_file(r.dir.join("config [1].ini")).unwrap();
        r.write("one", "mine");
        r.refuses(&["HEAD"], reason);
        // Out of the way.
        fs::rename(r.dir.join("one"), r.dir.join("elsewhere")).unwrap();
        r.drop(&["HEAD"]).unwrap();
        assert_eq!((r.read("elsewhere").as_str(), r.read("config [1].ini").as_str()), ("mine", "old"));
    }

    /// Settings that would add to git's own list or reorder it, and a branch with an awkward name.
    #[test]
    fn works_in_a_linked_worktree_whatever_the_rebase_settings() {
        let mut r = Repo::new("worktree");
        for key in ["rebase.updateRefs", "rebase.autoSquash", "rebase.rebaseMerges"] {
            r.git(&["config", key, "true"]);
        }
        let tree = r.root.join("linked");
        r.git(&["branch", "other", "HEAD~1"]);
        r.git(&["worktree", "add", "-q", "-b", "özel/dal", tree.to_str().unwrap()]);
        r.dir = tree;
        r.write("one", "not committed");
        r.drop(&["HEAD~2"]).unwrap();
        assert_eq!((r.log().as_str(), r.read("one").as_str()), ("four three one", "not committed"));
        assert_eq!(r.git(&["symbolic-ref", "--short", "HEAD"]), "özel/dal");
        for (branch, commits) in [("main", 4), ("other", 3)] {
            assert_eq!(r.git(&["log", "--format=%s", branch]).lines().count(), commits, "{branch}");
        }
    }

    #[test]
    fn the_oldest_commit_of_a_shallow_clone_stays() {
        let mut r = Repo::new("shallow");
        let url = format!("file://{}{}", if cfg!(windows) { "/" } else { "" }, crate::cli::slash(&r.dir));
        let clone = r.root.join("clone");
        r.git(&["clone", "-q", "--depth=2", &url, clone.to_str().unwrap()]);
        r.dir = clone;
        r.git(&["config", "commit.gpgsign", "false"]);
        r.refuses(&["HEAD~1"], SHALLOW);
        r.drop(&["HEAD"]).unwrap();
        assert_eq!(r.log(), "three");
    }

    #[test]
    fn knows_what_is_pushed() {
        let r = Repo::new("pushed");
        r.git(&["update-ref", "refs/remotes/origin/main", "HEAD~1"]);
        assert!(!r.info(&["HEAD"]).unwrap().pushed);
        assert!(r.info(&["HEAD", "HEAD~1"]).unwrap().pushed);
    }
}
