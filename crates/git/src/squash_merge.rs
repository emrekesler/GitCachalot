//! Squash merge: everything a branch adds becomes one new commit on the checked-out branch.
//!
//! All or nothing. `git merge --squash` leaves no trace of a merge in progress, so there would be nothing to
//! continue or abort after a conflict; the changes are taken back instead.

use std::path::Path;

use git2::{Delta, ErrorCode, Index, Oid, Repository, RepositoryState, Sort};

use crate::cli::GitEnv;
use crate::discard::{ignored_in_the_way, stdout};
use crate::fixup::{error, lib, BUSY};
use crate::ops::{git, OpError};
use crate::snapshot::Commit;

/// How many conflicted files the error names.
const NAMED: usize = 8;

#[derive(Debug, Clone)]
pub struct SquashCommit {
    pub commit: Commit,
    /// The whole message.
    pub message: String,
}

/// What a squash merge would bring in.
#[derive(Debug, Clone)]
pub struct SquashInfo {
    pub source: Oid,
    /// The checked-out branch and its commit.
    pub into: String,
    pub onto: Oid,
    /// Newest first, without merge commits.
    pub commits: Vec<SquashCommit>,
    /// Files the branch changed since the two split.
    pub files: usize,
}

/// `source`: the full ref of the branch. The error says why it can't be merged now.
pub fn squash_info(path: &Path, source: &str) -> Result<SquashInfo, String> {
    let lib = |e: git2::Error| e.message().to_owned();
    let repo = Repository::open(path).map_err(lib)?;
    if busy(&repo).map_err(lib)? {
        return Err("Resolve the conflicts or finish the operation in progress first.".into());
    }
    let head = checked_out(&repo).map_err(lib)?;
    let Some((into, onto)) = head else {
        return Err("Check out the branch that should receive the changes first.".into());
    };
    let source = repo.find_reference(source).and_then(|r| r.peel_to_commit()).map_err(lib)?.id();
    let base = match repo.merge_base(onto, source) {
        Ok(base) if base == source => return Err(NOTHING_NEW.into()),
        Ok(base) => base,
        Err(e) if e.code() == ErrorCode::NotFound => return Err("The two branches have no common history, so git won't merge them.".into()),
        Err(e) => return Err(lib(e)),
    };
    let read = || -> Result<_, git2::Error> {
        let mut walk = repo.revwalk()?;
        walk.set_sorting(Sort::TOPOLOGICAL | Sort::TIME)?;
        walk.push(source)?;
        walk.hide(onto)?;
        let mut commits = Vec::new();
        for id in walk {
            let c = repo.find_commit(id?)?;
            if c.parent_count() < 2 {
                commits.push(SquashCommit { commit: Commit::read(&c), message: String::from_utf8_lossy(c.message_bytes()).into_owned() });
            }
        }
        Ok((commits, changed_files(&repo, base, source)?.len()))
    };
    let (commits, files) = read().map_err(lib)?;
    Ok(SquashInfo { source, into, onto, commits, files })
}

const NOTHING_NEW: &str = "Nothing to merge: the checked-out branch already has all the changes of that branch.";

fn busy(repo: &Repository) -> Result<bool, git2::Error> {
    Ok(repo.state() != RepositoryState::Clean || repo.index()?.has_conflicts())
}

/// The checked-out branch and its commit; `None` if there is no branch or no commit yet.
fn checked_out(repo: &Repository) -> Result<Option<(String, Oid)>, git2::Error> {
    match repo.head() {
        Ok(h) if h.is_branch() => Ok(Some((h.shorthand()?.to_owned(), h.peel_to_commit()?.id()))),
        Ok(_) => Ok(None),
        Err(e) if matches!(e.code(), ErrorCode::UnbornBranch | ErrorCode::NotFound) => Ok(None),
        Err(e) => Err(e),
    }
}

/// Files that `to` adds or changes, and those it deletes, compared with `from`.
fn changed_files(repo: &Repository, from: Oid, to: Oid) -> Result<Vec<(String, Delta)>, git2::Error> {
    let tree = |id| repo.find_commit(id)?.tree();
    let diff = repo.diff_tree_to_tree(Some(&tree(from)?), Some(&tree(to)?), None)?;
    let path = |d: git2::DiffDelta| d.new_file().path_bytes().or(d.old_file().path_bytes()).map(|p| (String::from_utf8_lossy(p).into_owned(), d.status()));
    Ok(diff.deltas().filter_map(path).collect())
}

/// Does the index differ from HEAD? Reads the index from the disk again, because git changes it between calls.
pub(crate) fn has_staged(repo: &Repository) -> Result<bool, git2::Error> {
    let mut index = repo.index()?;
    index.read(true)?;
    let head = repo.head()?.peel_to_tree()?;
    Ok(index.has_conflicts() || repo.diff_tree_to_index(Some(&head), Some(&index), None)?.deltas().len() > 0)
}

/// `into` and `onto` are what the user was shown; `source` is a commit, so later commits on that branch stay out.
pub(crate) fn squash_merge(workdir: &Path, env: &GitEnv, source: Oid, into: &str, onto: Oid, message: &str) -> Result<String, OpError> {
    let repo = Repository::open(workdir).map_err(lib)?;
    if busy(&repo).map_err(lib)? {
        return Err(error(BUSY));
    }
    if checked_out(&repo).map_err(lib)?.is_none_or(|(name, id)| (name.as_str(), id) != (into, onto)) {
        return Err(error("Nothing was changed: the checked-out branch is no longer the one you were shown. Close the window and start again."));
    }
    if has_staged(&repo).map_err(lib)? {
        return Err(error("Nothing was changed: your staged changes would end up in the new commit. Commit, stash or unstage them first."));
    }
    // Git writes over ignored files without asking, and taking the merge back would then delete them.
    let base = repo.merge_base(onto, source).map_err(lib)?;
    let written: Vec<String> = changed_files(&repo, base, source).map_err(lib)?.into_iter().filter(|(_, d)| *d != Delta::Deleted).map(|(p, _)| p).collect();
    if !written.is_empty() {
        let others = stdout(workdir, env, &["ls-files", "-z", "--others"])?;
        let ignore_case = repo.config().and_then(|c| c.get_bool("core.ignorecase")).unwrap_or(false);
        if let Some(path) = ignored_in_the_way(&written.join("\0"), &others, ignore_case) {
            return Err(error(format!("Nothing was changed: an untracked or ignored file would be overwritten. Move it away first.\n{path}")));
        }
    }

    // `--ff`: `merge.ff = false` in the config can't be combined with `--squash`.
    if let Err(e) = git(workdir, env, false, &["merge", "--squash", "--ff", "--no-autostash", &source.to_string()], &[], None) {
        if !has_staged(&repo).map_err(lib)? {
            return Err(e); // Git didn't start, e.g. because of uncommitted changes in the same files.
        }
        let files = repo.index().and_then(|i| conflicted(&i)).map_err(lib)?;
        take_back(&repo, workdir, env, &e.message)?;
        return Err(if files.is_empty() {
            error(format!("Nothing was changed: git couldn't finish the merge.\n{}", e.message))
        } else {
            let more = if files.len() > NAMED { "\n…" } else { "" };
            let named = files[..files.len().min(NAMED)].join("\n");
            error(format!("Nothing was changed: these files conflict. Merge the checked-out branch into the other one, resolve the conflicts there, then try again.\n{named}{more}"))
        });
    }
    if !has_staged(&repo).map_err(lib)? {
        forget_message(&repo);
        return Err(error(NOTHING_NEW));
    }
    git(workdir, env, false, &["commit", "-F", "-"], &[], Some(message.as_bytes())).or_else(|e| {
        take_back(&repo, workdir, env, &e.message)?;
        Err(error(format!("Nothing was changed: git refused the commit.\n{}", e.message)))
    })
}

/// The conflicted files, each once.
pub(crate) fn conflicted(index: &Index) -> Result<Vec<String>, git2::Error> {
    let mut files = Vec::new();
    for c in index.conflicts()? {
        let c = c?;
        files.extend(c.our.or(c.their).or(c.ancestor).map(|e| String::from_utf8_lossy(&e.path).into_owned()));
    }
    files.sort_unstable();
    files.dedup();
    Ok(files)
}

/// Back to how it was before the merge. Unlike `--hard`, `--merge` keeps uncommitted changes in other files, and
/// refuses if one of the merged files was edited since. `why`: the failure that led here.
fn take_back(repo: &Repository, workdir: &Path, env: &GitEnv, why: &str) -> Result<(), OpError> {
    let reset = git(workdir, env, false, &["reset", "--merge"], &[], None);
    if reset.is_err() || has_staged(repo).unwrap_or(true) {
        let reset = reset.err().map(|e| e.message).unwrap_or_default();
        return Err(error(format!("The squash merge failed halfway and couldn't be taken back. The changes of the other branch are still staged: commit or discard them.\n{why}\n{reset}").trim_end()));
    }
    forget_message(repo);
    Ok(())
}

/// Git prepares a message for the next commit, which would turn up in an unrelated one.
fn forget_message(repo: &Repository) {
    let _ = std::fs::remove_file(repo.path().join("SQUASH_MSG"));
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use super::*;
    use crate::{init_repo, load, ref_state, run_op, Op, RepoOp};

    struct Fixture {
        dir: PathBuf,
        env: GitEnv,
    }

    impl Drop for Fixture {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.dir);
        }
    }

    impl Fixture {
        /// `main` with `base.txt` and `main.txt`; `feature/x` split before the second and has two commits.
        fn new(name: &str) -> Self {
            let dir = std::env::temp_dir().join(format!("gc-squash-merge-{name}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&dir);
            std::fs::create_dir_all(&dir).unwrap();
            let env = GitEnv { identity: Some(("t".into(), "t@example.com".into())), ..GitEnv::default() };
            init_repo(&dir, &env).unwrap();
            let f = Self { dir, env };
            f.git(&["symbolic-ref", "HEAD", "refs/heads/main"]);
            f.git(&["config", "core.autocrlf", "false"]);
            f.commit("base.txt", "base\n");
            f.git(&["switch", "-qc", "feature/x"]);
            f.commit("one.txt", "one\n");
            f.commit("two.txt", "two\n");
            f.git(&["switch", "-q", "main"]);
            f.commit("main.txt", "main\n");
            f
        }

        fn git(&self, args: &[&str]) -> String {
            git(&self.dir, &self.env, false, args, &[], None).unwrap_or_else(|e| panic!("{args:?}: {}", e.message))
        }

        fn write(&self, file: &str, text: &str) {
            std::fs::write(self.dir.join(file), text).unwrap();
        }

        fn read(&self, file: &str) -> String {
            std::fs::read_to_string(self.dir.join(file)).unwrap_or_default()
        }

        fn commit(&self, file: &str, text: &str) {
            self.write(file, text);
            self.git(&["add", "-f", file]);
            self.git(&["commit", "-qm", &format!("Add {file}")]);
        }

        fn info(&self) -> Result<SquashInfo, String> {
            squash_info(&self.dir, "refs/heads/feature/x")
        }

        fn op(&self) -> Op {
            let i = self.info().unwrap();
            Op::SquashMerge { source: i.source, name: "feature/x".into(), into: i.into, onto: i.onto, message: "All of it\n\n# not a comment".into() }
        }

        fn squash(&self, op: &Op) -> Result<String, String> {
            run_op(&self.dir, &self.env, op).map_err(|e| e.message)
        }

        /// Branches, files and the index.
        fn state(&self) -> (String, String) {
            (self.git(&["for-each-ref"]), self.git(&["status", "--porcelain", "--ignored"]))
        }

        /// The merge must fail with this text and leave everything as it was.
        #[track_caller]
        fn refused(&self, op: &Op, why: &str) {
            let before = self.state();
            let message = self.squash(op).unwrap_err();
            assert!(message.contains(why), "{message}");
            assert_eq!(self.state(), before);
            assert!(!self.dir.join(".git/SQUASH_MSG").exists());
        }
    }

    #[test]
    fn the_branch_becomes_one_commit_that_can_be_undone() {
        let f = Fixture::new("one-commit");
        // Settings that would stop or change a plain `merge --squash`.
        f.git(&["config", "merge.ff", "false"]);
        f.git(&["config", "branch.main.mergeOptions", "--no-ff"]);
        let info = f.info().unwrap();
        let names: Vec<_> = info.commits.iter().map(|c| c.commit.summary.as_str()).collect();
        assert_eq!((names, info.files, info.into.as_str()), (vec!["Add two.txt", "Add one.txt"], 2, "main"));

        // Uncommitted work elsewhere stays out of the commit.
        f.write("base.txt", "edited\n");
        f.write("new.txt", "new\n");
        let (op, before) = (f.op(), ref_state(&f.dir).unwrap());
        // A commit made on the branch after the user looked isn't brought in.
        f.git(&["branch", "-f", "feature/x", "main"]);
        f.squash(&op).unwrap();
        assert_eq!(f.git(&["log", "--format=%P|%B", "-1"]), format!("{}|All of it\n\n# not a comment", info.onto));
        assert_eq!(f.git(&["show", "--name-only", "--format=", "HEAD"]), "one.txt\ntwo.txt");
        assert_eq!(f.git(&["status", "--porcelain"]), "M base.txt\n?? new.txt");
        assert!(!f.dir.join(".git/SQUASH_MSG").exists());

        f.write("base.txt", "base\n");
        assert!(op.undoable() && !op.soft_undo());
        f.git(&["branch", "-f", "feature/x", &info.source.to_string()]);
        run_op(&f.dir, &f.env, &Op::Restore { label: String::new(), to: before.clone(), soft: false, undo: true }).unwrap();
        assert_eq!(ref_state(&f.dir).unwrap(), before);
        assert!(!f.dir.join("one.txt").exists());
    }

    #[test]
    fn works_when_the_checked_out_branch_has_nothing_new() {
        let f = Fixture::new("fast-forward");
        f.git(&["reset", "-q", "--hard", "HEAD~1"]);
        f.squash(&f.op()).unwrap();
        assert_eq!(f.git(&["rev-list", "--count", "HEAD"]), "2");
        assert_eq!(f.read("two.txt"), "two\n");
        // Squashed already: git knows nothing of it, but there is nothing left to commit.
        f.refused(&f.op(), "Nothing to merge");
    }

    #[test]
    fn a_conflict_is_taken_back() {
        let f = Fixture::new("conflict");
        f.commit("one.txt", "ours\n");
        f.write("base.txt", "edited\n");
        f.refused(&f.op(), "these files conflict");
        assert!(f.squash(&f.op()).unwrap_err().ends_with("\none.txt"));
        assert_eq!((f.read("one.txt"), f.read("base.txt"), f.read("two.txt")), ("ours\n".into(), "edited\n".into(), String::new()));
        let snap = load(&f.dir, 10).unwrap();
        assert_eq!((snap.op, snap.conflicts()), (RepoOp::None, 0));
    }

    /// Conflicts that leave more behind than markers in one file.
    #[test]
    fn deleted_renamed_and_replaced_files_are_taken_back_too() {
        let f = Fixture::new("conflict-kinds");
        f.git(&["switch", "-q", "feature/x"]);
        f.commit("base.txt", "theirs\n");
        f.commit("both", "a file\n");
        f.git(&["mv", "one.txt", "their name.txt"]);
        f.git(&["commit", "-qm", "Rename"]);
        f.git(&["switch", "-q", "main"]);
        f.git(&["rm", "-q", "base.txt"]);
        std::fs::create_dir(f.dir.join("both")).unwrap();
        f.commit("both/inner.txt", "a folder\n");
        let before = f.git(&["ls-files"]);
        f.refused(&f.op(), "these files conflict");
        assert_eq!(f.git(&["ls-files"]), before);
        assert_eq!(f.read("both/inner.txt"), "a folder\n");
    }

    /// `rerere.autoUpdate` stages remembered resolutions, but git still reports a failure.
    #[test]
    fn a_remembered_resolution_is_not_committed_unseen() {
        let f = Fixture::new("rerere");
        f.git(&["config", "rerere.enabled", "true"]);
        f.git(&["config", "rerere.autoUpdate", "true"]);
        f.commit("one.txt", "ours\n");
        assert!(git(&f.dir, &f.env, false, &["merge", "feature/x"], &[], None).is_err());
        f.commit("one.txt", "resolved\n");
        f.git(&["reset", "-q", "--hard", "HEAD~1"]);
        f.refused(&f.op(), "git couldn't finish the merge");
        assert_eq!(f.read("one.txt"), "ours\n");
    }

    #[test]
    fn uncommitted_and_ignored_files_are_never_overwritten() {
        let f = Fixture::new("in-the-way");
        let op = f.op();
        f.write("one.txt", "mine\n");
        f.refused(&op, "would be overwritten");
        f.write(".git/info/exclude", "one.txt\n");
        f.refused(&op, "\none.txt");
        assert_eq!(f.read("one.txt"), "mine\n");
        std::fs::remove_file(f.dir.join("one.txt")).unwrap();

        // `main` stopped tracking a file that the branch changed: git would write the branch's version over it.
        f.git(&["switch", "-q", "feature/x"]);
        f.commit("base.txt", "theirs\n");
        f.git(&["switch", "-q", "main"]);
        f.git(&["rm", "-q", "--cached", "base.txt"]);
        f.git(&["commit", "-qm", "Untrack"]);
        f.write(".git/info/exclude", "base.txt\n");
        f.write("base.txt", "mine\n");
        f.refused(&f.op(), "\nbase.txt");
        assert_eq!(f.read("base.txt"), "mine\n");
    }

    #[test]
    fn staged_changes_and_changes_in_the_same_files_stop_it() {
        let f = Fixture::new("staged");
        f.write("base.txt", "staged\n");
        f.git(&["add", "base.txt"]);
        f.refused(&f.op(), "your staged changes");

        f.git(&["reset", "-q", "--hard"]);
        f.git(&["switch", "-q", "feature/x"]);
        f.commit("base.txt", "theirs\n");
        f.git(&["switch", "-q", "main"]);
        f.write("base.txt", "edited\n");
        f.refused(&f.op(), "base.txt");
        assert_eq!(f.read("base.txt"), "edited\n");
    }

    #[test]
    fn refuses_when_the_checked_out_branch_changed_meanwhile() {
        let f = Fixture::new("moved");
        let op = f.op();
        f.git(&["switch", "-qc", "other"]);
        f.refused(&op, "no longer the one you were shown");
        f.git(&["switch", "-q", "main"]);
        f.commit("later.txt", "later\n");
        f.refused(&op, "no longer the one you were shown");
    }

    #[cfg(unix)]
    #[test]
    fn a_commit_refused_by_a_hook_is_taken_back() {
        use std::os::unix::fs::PermissionsExt;
        let f = Fixture::new("hook");
        let hook = f.dir.join(".git/hooks/pre-commit");
        let set = |script: &str| {
            std::fs::create_dir_all(hook.parent().unwrap()).unwrap();
            std::fs::write(&hook, format!("#!/bin/sh\n{script}\nexit 1\n")).unwrap();
            std::fs::set_permissions(&hook, std::fs::Permissions::from_mode(0o755)).unwrap();
        };
        set("echo lint failed");
        f.refused(&f.op(), "lint failed");
        assert!(!f.dir.join("one.txt").exists());

        // A hook that also edits a merged file: its edit isn't thrown away, and the message doesn't claim it was.
        set("echo formatted >> one.txt");
        let message = f.squash(&f.op()).unwrap_err();
        assert!(message.contains("still staged"), "{message}");
        assert_eq!(f.read("one.txt"), "one\nformatted\n");
    }

    #[test]
    fn says_why_there_is_nothing_to_merge_or_nowhere_to_merge_to() {
        let f = Fixture::new("info");
        let why = |part: &str| {
            let e = f.info().unwrap_err();
            assert!(e.contains(part), "{e}");
        };
        f.git(&["switch", "-q", "--detach"]);
        why("Check out the branch");
        f.git(&["switch", "-q", "--orphan", "empty"]);
        why("Check out the branch");
        f.commit("alone.txt", "alone\n");
        why("no common history");
        f.git(&["switch", "-q", "main"]);
        f.git(&["merge", "-q", "--no-edit", "feature/x"]);
        why("Nothing to merge");
        f.git(&["reset", "-q", "--hard", "HEAD~1"]);
        f.commit("one.txt", "ours\n");
        assert!(git(&f.dir, &f.env, false, &["merge", "feature/x"], &[], None).is_err());
        why("Resolve the conflicts");
    }

    #[test]
    fn works_in_a_linked_worktree() {
        let f = Fixture::new("worktree");
        let dir = f.dir.join("linked");
        f.git(&["worktree", "add", "-q", "-b", "release", "linked", "main"]);
        let w = squash_info(&dir, "refs/heads/feature/x").unwrap();
        let op = Op::SquashMerge { source: w.source, name: String::new(), into: w.into, onto: w.onto, message: "m".into() };
        run_op(&dir, &f.env, &op).unwrap();
        assert_eq!(f.git(&["log", "--format=%s", "-1", "release"]), "m");
        assert_eq!(f.git(&["log", "--format=%s", "-1", "main"]), "Add main.txt");
    }
}
