//! Taking a merge back with a new commit. Git has to be told which parent stays (`-m`); `merge_sides`
//! says what each choice would undo.

use std::path::Path;

use git2::{Commit as GitCommit, ErrorCode, Oid, Repository, RepositoryState};

use crate::cli::GitEnv;
use crate::ops::{git, OpError};
use crate::snapshot::Commit;
use crate::squash_merge::conflicted;

/// A parent of the merge, and what is undone if this one stays.
#[derive(Debug, Clone)]
pub struct MergeSide {
    pub parent: Oid,
    pub summary: String,
    /// Commits the merge added to this side.
    pub commits: usize,
    /// Files the merge changed on this side.
    pub files: usize,
    /// Reverting would change nothing: the merge didn't change this side, or it was already reverted.
    pub nothing: bool,
    /// Files that were changed again after the merge, so that git can't undo them alone.
    pub conflicts: Vec<String>,
}

/// One entry per parent, in git's order: the first one is the branch that received the merge.
/// The error says why the merge can't be reverted now.
pub fn merge_sides(path: &Path, id: Oid) -> Result<Vec<MergeSide>, String> {
    let lib = |e: git2::Error| e.message().to_owned();
    let repo = Repository::open(path).map_err(lib)?;
    // A revert in the middle of a merge could end up as the merge commit itself.
    if repo.state() != RepositoryState::Clean || repo.index().map_err(lib)?.has_conflicts() {
        return Err("Resolve the conflicts or finish the operation in progress first.".into());
    }
    let head = match repo.head() {
        Ok(h) => Some(h.peel_to_commit().map_err(lib)?),
        Err(e) if matches!(e.code(), ErrorCode::UnbornBranch | ErrorCode::NotFound) => None,
        Err(e) => return Err(lib(e)),
    };
    let contains = |h: &GitCommit| Ok(h.id() == id || repo.graph_descendant_of(h.id(), id)?);
    let Some(head) = head.map(|h| contains(&h).map(|c| c.then_some(h))).transpose().map_err(lib)?.flatten() else {
        return Err("This merge isn't in the history of the checked-out branch, so there is nothing to revert here.".into());
    };
    let merge = repo.find_commit(id).map_err(lib)?;
    (0..merge.parent_count()).map(|i| side(&repo, &merge, &head, i)).collect::<Result<_, _>>().map_err(lib)
}

fn side(repo: &Repository, merge: &GitCommit, head: &GitCommit, i: usize) -> Result<MergeSide, git2::Error> {
    let parent = merge.parent(i)?;
    let mut walk = repo.revwalk()?;
    walk.push(merge.id())?;
    walk.hide(parent.id())?;
    let mut commits = 0;
    for c in walk {
        commits += usize::from(c? != merge.id());
    }
    let files = repo.diff_tree_to_tree(Some(&parent.tree()?), Some(&merge.tree()?), None)?.deltas().len();
    // A trial run in memory. If it fails (a partial clone may lack some files), git itself decides.
    let trial = || -> Result<(bool, Vec<String>), git2::Error> {
        let index = repo.revert_commit(merge, head, i as u32 + 1, None)?;
        let conflicts = conflicted(&index)?;
        let nothing = conflicts.is_empty() && repo.diff_tree_to_index(Some(&head.tree()?), Some(&index), None)?.deltas().len() == 0;
        Ok((nothing, conflicts))
    };
    let (nothing, conflicts) = if files == 0 { (true, Vec::new()) } else { trial().unwrap_or_default() };
    Ok(MergeSide { parent: parent.id(), summary: Commit::read(&parent).summary, commits, files, nothing, conflicts })
}

/// Checks again first: the repository may have changed since the user was asked.
pub(crate) fn revert_merge(repo: &Path, env: &GitEnv, id: Oid, keep: Oid) -> Result<String, OpError> {
    let error = |message: String| OpError { message, rejected: false };
    let sides = merge_sides(repo, id).map_err(error)?;
    let (i, side) = sides.iter().enumerate().find(|(_, s)| s.parent == keep).ok_or_else(|| error(format!("{keep} is not a parent of {id}")))?;
    if side.nothing {
        return Err(error("Nothing to revert: these changes are no longer in the checked-out branch.".into()));
    }
    git(repo, env, false, &["revert", "--no-edit", "-m", &(i + 1).to_string(), &id.to_string()], &[], None)
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use super::*;
    use crate::{init_repo, load, ref_state, run_op, Op, RepoOp};

    struct Fixture {
        dir: PathBuf,
        env: GitEnv,
        main: String,
    }

    impl Drop for Fixture {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.dir);
        }
    }

    impl Fixture {
        /// `feature` (two commits, two files) merged into the main branch, which also moved on.
        fn new(name: &str) -> (Self, Oid) {
            let dir = std::env::temp_dir().join(format!("gc-revert-merge-{name}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&dir);
            std::fs::create_dir_all(&dir).unwrap();
            let env = GitEnv { identity: Some(("t".into(), "t@example.com".into())), ..GitEnv::default() };
            init_repo(&dir, &env).unwrap();
            let mut f = Self { dir, env, main: String::new() };
            f.commit("base.txt", "base");
            f.main = ref_state(&f.dir).unwrap().head.unwrap();
            f.run(Op::CreateBranch { name: "feature".into(), at: "HEAD".into(), checkout: true });
            f.commit("one.txt", "one");
            f.commit("two.txt", "two");
            f.run(Op::Checkout(f.main.clone()));
            f.commit("main.txt", "main");
            f.run(Op::Merge("feature".into()));
            let id = f.head();
            (f, id)
        }

        fn try_run(&self, op: Op) -> Result<String, OpError> {
            run_op(&self.dir, &self.env, &op)
        }

        fn run(&self, op: Op) {
            self.try_run(op).unwrap();
        }

        fn commit(&self, file: &str, text: &str) {
            std::fs::write(self.dir.join(file), text).unwrap();
            self.run(Op::Commit { message: file.into(), amend: false, all: true });
        }

        fn head(&self) -> Oid {
            ref_state(&self.dir).unwrap().head_oid
        }

        fn has(&self, file: &str) -> bool {
            self.dir.join(file).exists()
        }

        fn sides(&self, id: Oid) -> Vec<(String, usize, usize, bool)> {
            merge_sides(&self.dir, id).unwrap().into_iter().map(|s| (s.summary, s.commits, s.files, s.nothing)).collect()
        }

        fn revert(&self, id: Oid, side: usize) -> Result<String, OpError> {
            let keep = Repository::open(&self.dir).unwrap().find_commit(id).unwrap().parent_id(side).unwrap();
            self.try_run(Op::RevertMerge { id, keep })
        }
    }

    #[test]
    fn takes_out_what_the_merge_brought_in_and_can_be_undone() {
        let (f, id) = Fixture::new("first");
        assert_eq!(f.sides(id), [("main.txt".into(), 2, 2, false), ("two.txt".into(), 1, 1, false)]);
        f.commit("later.txt", "later");
        let before = ref_state(&f.dir).unwrap();
        // Unrelated uncommitted work stays.
        std::fs::write(f.dir.join("base.txt"), "edited").unwrap();
        f.revert(id, 0).unwrap();
        assert_eq!(["one.txt", "two.txt", "main.txt", "later.txt"].map(|n| f.has(n)), [false, false, true, true]);
        assert_eq!(std::fs::read_to_string(f.dir.join("base.txt")).unwrap(), "edited");

        // A second time there is nothing left to undo, also with other changes around.
        assert!(f.sides(id)[0].3);
        assert!(f.revert(id, 0).unwrap_err().message.starts_with("Nothing to revert"));

        std::fs::write(f.dir.join("base.txt"), "base").unwrap();
        assert!(Op::RevertMerge { id, keep: id }.undoable());
        f.run(Op::Restore { label: String::new(), to: before.clone(), soft: false, undo: true });
        assert_eq!(ref_state(&f.dir).unwrap(), before);
        assert!(f.has("one.txt"));
    }

    #[test]
    fn can_keep_the_other_side() {
        let (f, id) = Fixture::new("second");
        f.revert(id, 1).unwrap();
        assert_eq!(["one.txt", "two.txt", "main.txt"].map(|n| f.has(n)), [true, true, false]);
        assert!(f.revert(id, 0).is_ok());
        assert!(f.try_run(Op::RevertMerge { id, keep: id }).is_err());
    }

    /// The usual pull request: the main branch had nothing new, so only one side has something to undo.
    #[test]
    fn a_side_the_merge_did_not_change_has_nothing_to_undo() {
        let (f, first) = Fixture::new("up-to-date");
        f.run(Op::CreateBranch { name: "next".into(), at: "HEAD".into(), checkout: true });
        f.commit("next.txt", "next");
        f.run(Op::Checkout(f.main.clone()));
        f.run(Op::Merge("next".into()));
        let sides = f.sides(f.head());
        assert_eq!((sides[0].1, sides[0].2, sides[0].3), (1, 1, false));
        assert_eq!((sides[1].1, sides[1].2, sides[1].3), (0, 0, true));
        assert_ne!(first, f.head());
    }

    #[test]
    fn refuses_outside_the_history_and_during_another_operation() {
        let (f, id) = Fixture::new("refuse");
        f.run(Op::Checkout("feature".into()));
        let tip = f.head();
        assert!(f.revert(id, 0).unwrap_err().message.contains("isn't in the history"));
        assert_eq!(f.head(), tip);

        // A conflict leaves the revert open; it can be aborted.
        f.run(Op::Checkout(f.main.clone()));
        f.commit("one.txt", "changed later");
        let tip = f.head();
        let sides = merge_sides(&f.dir, id).unwrap();
        assert_eq!((sides[0].conflicts.as_slice(), sides[1].conflicts.len()), (["one.txt".to_owned()].as_slice(), 0));
        assert!(!sides[0].nothing);
        let e = f.revert(id, 0).unwrap_err().message;
        assert!(e.contains("one.txt") && !e.contains("hint:"), "{e}");
        let snap = load(&f.dir, 10).unwrap();
        assert_eq!((snap.op, snap.conflicts()), (RepoOp::Revert, 1));
        assert!(f.revert(id, 0).unwrap_err().message.starts_with("Resolve the conflicts"));
        f.run(Op::SequenceAbort { revert: true });
        assert_eq!((f.head(), f.has("two.txt")), (tip, true));
        assert_eq!(std::fs::read_to_string(f.dir.join("one.txt")).unwrap(), "changed later");

        // No commit yet on the checked-out branch.
        git(&f.dir, &f.env, false, &["switch", "--orphan", "empty"], &[], None).unwrap();
        assert!(merge_sides(&f.dir, id).unwrap_err().contains("isn't in the history"));
    }
}
