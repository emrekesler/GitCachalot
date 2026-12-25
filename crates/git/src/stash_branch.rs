//! A new branch from a stash, for a stash that no longer fits the branch it was made on.
//!
//! `git stash branch` does this too, but it switches first and applies afterwards: when a file is in the way it stops
//! in between, and it silently overwrites ignored files. So the checks come first here.

use std::path::Path;

use git2::{Oid, Repository, RepositoryState};

use crate::cli::GitEnv;
use crate::discard::{ignored_in_the_way, stdout};
use crate::ops::{git, OpError};

fn error(message: impl Into<String>) -> OpError {
    OpError { message: message.into(), rejected: false }
}

/// Creates `name` at the commit the stash was made on, checks it out and applies the stash; staged changes come back
/// staged. The entry stays in the list. If anything is in the way, nothing changes.
pub(crate) fn stash_to_branch(workdir: &Path, env: &GitEnv, id: Oid, name: &str) -> Result<String, OpError> {
    let repo = Repository::open(workdir).map_err(|e| error(e.message()))?;
    if repo.state() != RepositoryState::Clean {
        return Err(error("Nothing was changed: resolve the conflicts or finish the operation in progress first."));
    }
    let git = |args: &[&str]| git(workdir, env, false, args, &[], None);
    // Mixed with other changes the stash could conflict again. Untracked files may stay if they aren't in its way.
    if !stdout(workdir, env, &["status", "--porcelain", "--untracked-files=no"])?.is_empty() {
        return Err(error("There are uncommitted changes in the working directory; commit or stash them first."));
    }

    let (base, untracked) = (format!("{id}^1"), format!("{id}^3"));
    // Files that the stash adds. The ones it changes are in its base commit; `git switch` looks after those.
    let mut added = stdout(workdir, env, &["diff-tree", "-r", "-z", "--name-only", "--no-renames", "--diff-filter=A", &base, &id.to_string()])?;
    if git(&["rev-parse", "--quiet", "--verify", &untracked]).is_ok() {
        added += &stdout(workdir, env, &["ls-tree", "-r", "-z", "--name-only", &untracked])?;
    }
    let others = stdout(workdir, env, &["ls-files", "-z", "--others"])?;
    let ignore_case = repo.config().and_then(|c| c.get_bool("core.ignorecase")).unwrap_or(false);
    if let Some(path) = ignored_in_the_way(&added, &others, ignore_case) {
        return Err(error(format!("Nothing was changed: the stash would overwrite a file that git doesn't track. Move it away first.\n{path}")));
    }

    let unapplied = |e: OpError| error(format!("The new branch is checked out, but the stash couldn't be applied completely. It is still in the stash list.\n{}", e.message));
    // The branch first: `git switch -c` changes the files before it finds out that the name can't be used.
    git(&["branch", "--no-track", name, &base])?;
    if let Err(e) = git(&["switch", "--no-overwrite-ignore", name]) {
        // Git doesn't delete the branch we are on: then the switch itself worked and a hook failed after it.
        return Err(if git(&["branch", "-D", "--", name]).is_ok() { e } else { unapplied(e) });
    }
    git(&["stash", "apply", "--index", &id.to_string()]).map_err(unapplied)
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::path::PathBuf;

    use super::*;
    use crate::{load, run_op, Op};

    struct Fixture {
        dir: PathBuf,
        env: GitEnv,
    }

    impl Fixture {
        /// `a.txt` and `b.txt` on `main`, then a stash that changes both (`b.txt` staged) and adds `new/u.txt`, then a
        /// commit that conflicts with it.
        fn new(name: &str) -> Self {
            let dir = std::env::temp_dir().join(format!("gc-stash-branch-{name}-{}", std::process::id()));
            let _ = fs::remove_dir_all(&dir);
            fs::create_dir_all(&dir).unwrap();
            let env = GitEnv { identity: Some(("t".into(), "t@example.com".into())), ..GitEnv::default() };
            let f = Fixture { dir, env };
            f.git(&["init", "-q", "-b", "main"]);
            f.git(&["config", "core.autocrlf", "false"]);
            f.write("a.txt", "one\n");
            f.write("b.txt", "one\n");
            f.commit("first");
            f.write("b.txt", "stashed\n");
            f.git(&["add", "b.txt"]);
            f.write("a.txt", "stashed\n");
            f.write("new/u.txt", "untracked\n");
            f.op(Op::StashPush(Some("work".into()))).unwrap();
            f.write("a.txt", "two\n");
            f.commit("second");
            f
        }

        fn write(&self, path: &str, text: &str) {
            fs::create_dir_all(self.dir.join(path).parent().unwrap()).unwrap();
            fs::write(self.dir.join(path), text).unwrap();
        }

        fn read(&self, path: &str) -> String {
            fs::read_to_string(self.dir.join(path)).unwrap()
        }

        fn op(&self, op: Op) -> Result<String, String> {
            run_op(&self.dir, &self.env, &op).map_err(|e| e.message)
        }

        fn commit(&self, message: &str) {
            self.op(Op::Commit { message: message.into(), amend: false, all: true }).unwrap();
        }

        fn git(&self, args: &[&str]) -> String {
            stdout(&self.dir, &self.env, args).unwrap_or_else(|e| panic!("git {args:?}: {}", e.message))
        }

        fn status(&self) -> String {
            self.git(&["status", "--porcelain", "--untracked-files=all"])
        }

        fn branch(&self, name: &str) -> Result<String, String> {
            let s = load(&self.dir, 100).unwrap().stashes[0].clone();
            self.op(Op::StashBranch { index: s.index, id: s.id, name: name.into() })
        }

        /// Creating the branch fails with `why` and leaves everything as it was.
        #[track_caller]
        fn refuses(&self, name: &str, why: &str) {
            let state = || (self.status(), self.read("a.txt"), self.git(&["for-each-ref"]), self.git(&["rev-parse", "HEAD"]), self.git(&["symbolic-ref", "HEAD"]), self.git(&["stash", "list"]));
            let before = state();
            let e = self.branch(name).unwrap_err();
            assert!(e.contains(why), "{e}");
            assert_eq!(state(), before);
        }
    }

    impl Drop for Fixture {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.dir);
        }
    }

    #[test]
    fn puts_a_stash_that_would_conflict_on_its_own_branch() {
        let f = Fixture::new("works");
        // Tracked on `main` now, not on the stash's commit: the switch takes it away before the stash brings its own.
        f.write("new/u.txt", "on main\n");
        f.commit("third");
        f.write("mine.txt", "untracked\n");
        f.git(&["config", "branch.autoSetupMerge", "always"]);

        f.branch("fix/iş").unwrap();
        assert_eq!(f.git(&["symbolic-ref", "HEAD"]).trim(), "refs/heads/fix/iş");
        assert_eq!(f.git(&["log", "--format=%s"]).trim(), "first");
        assert_eq!(f.status(), " M a.txt\nM  b.txt\n?? mine.txt\n?? new/u.txt\n");
        assert_eq!((f.read("a.txt"), f.read("new/u.txt")), ("stashed\n".into(), "untracked\n".into()));
        assert_eq!(f.git(&["stash", "list"]), "");
        assert_eq!(f.git(&["show", "main:a.txt"]), "two\n");
        assert!(load(&f.dir, 100).unwrap().current_branch().unwrap().upstream.is_none());
    }

    #[test]
    fn works_from_a_detached_head_and_in_a_linked_worktree() {
        let f = Fixture::new("detached");
        f.git(&["switch", "-q", "--detach"]);
        let side = f.dir.with_extension("side");
        let _ = fs::remove_dir_all(&side);
        f.git(&["worktree", "add", "-q", side.to_str().unwrap(), "main"]);
        let s = load(&side, 100).unwrap().stashes[0].clone();
        run_op(&side, &f.env, &Op::StashBranch { index: 0, id: s.id, name: "topic".into() }).unwrap();
        let (applied, status) = (fs::read_to_string(side.join("a.txt")).unwrap(), f.status());
        let _ = fs::remove_dir_all(&side);
        assert_eq!((applied.as_str(), status.as_str()), ("stashed\n", ""));
        assert_eq!(f.read("a.txt"), "two\n");
    }

    #[test]
    fn refuses_while_something_is_in_the_way() {
        let f = Fixture::new("refuses");
        f.refuses("main", "already exists");
        // A folder and a file of the same name in git's own storage.
        f.refuses("main/x", "main");

        f.write("a.txt", "edited\n");
        f.refuses("x", "uncommitted changes");
        f.git(&["add", "a.txt"]);
        f.refuses("x", "uncommitted changes");
        f.git(&["reset", "-q", "--hard"]);

        f.write("new/u.txt", "mine\n");
        f.refuses("x", "new/u.txt");
        assert_eq!(f.read("new/u.txt"), "mine\n");
        // Ignored files too: git itself would overwrite those without a word.
        f.write(".git/info/exclude", "new/\n");
        f.refuses("x", "new/u.txt");
        assert_eq!(f.read("new/u.txt"), "mine\n");
        fs::remove_dir_all(f.dir.join("new")).unwrap();
        f.write("new", "a file where the stash has a folder\n");
        f.refuses("x", "\nnew");
        fs::remove_file(f.dir.join("new")).unwrap();

        // The stash's commit has a file that is ignored and different by now.
        f.git(&["rm", "-q", "--cached", "b.txt"]);
        f.op(Op::Commit { message: "untrack".into(), amend: false, all: false }).unwrap();
        f.write(".git/info/exclude", "b.txt\n");
        f.write("b.txt", "local settings\n");
        f.refuses("x", "b.txt");
        assert_eq!(f.read("b.txt"), "local settings\n");
        fs::remove_file(f.dir.join("b.txt")).unwrap();
        f.branch("x").unwrap();
    }

    /// Stopped halfway, the stash must still be in the list and the message must say where the user is now.
    #[cfg(unix)]
    #[test]
    fn keeps_the_stash_when_a_hook_gets_in_between() {
        use std::os::unix::fs::PermissionsExt;
        for (i, script) in ["exit 1", "mkdir -p new && echo hook > new/u.txt"].into_iter().enumerate() {
            let f = Fixture::new(&format!("hook-{i}"));
            f.write(".git/hooks/post-checkout", &format!("#!/bin/sh\n{script}\n"));
            fs::set_permissions(f.dir.join(".git/hooks/post-checkout"), fs::Permissions::from_mode(0o755)).unwrap();
            let e = f.branch("topic").unwrap_err();
            assert!(e.starts_with("The new branch is checked out, but"), "{script}: {e}");
            assert_eq!(f.git(&["symbolic-ref", "--short", "HEAD"]).trim(), "topic");
            assert!(f.git(&["stash", "list"]).contains("work"), "{script}");
        }
    }

    #[test]
    fn refuses_during_a_merge_and_when_the_list_moved() {
        let f = Fixture::new("merge");
        f.git(&["switch", "-q", "-c", "side", "HEAD~1"]);
        f.write("c.txt", "c\n");
        f.commit("side");
        f.git(&["merge", "-q", "--no-commit", "--no-ff", "main"]);
        f.refuses("x", "finish the operation in progress");
        f.git(&["merge", "--abort"]);

        let old = load(&f.dir, 100).unwrap().stashes[0].clone();
        f.write("c.txt", "newer\n");
        f.op(Op::StashPush(None)).unwrap();
        let e = f.op(Op::StashBranch { index: 0, id: old.id, name: "x".into() }).unwrap_err();
        assert!(e.contains("stash list changed"), "{e}");
        assert_eq!(f.git(&["branch", "--list", "x"]), "");
    }
}
