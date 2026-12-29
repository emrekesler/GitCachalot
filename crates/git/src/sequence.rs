//! Cherry-picking and reverting several commits in one go. Git keeps the commits that are still to come in
//! `.git/sequencer`. A plain `git commit` after a conflict finishes only the commit git stopped at, and libgit2 then
//! calls the repository clean, so the rest has to be looked up and carried on here.

use std::fs;
use std::path::Path;

use git2::{Oid, Repository};

use crate::cli::GitEnv;
use crate::commit_hooks::{commit, commit_without_hooks, HeadState};
use crate::fixup::{error, lib, BUSY};
use crate::ops::{git, Op, OpError};
use crate::squash_merge::has_staged;

const NOTHING_LEFT: &str = "Nothing to revert: these changes are no longer in the checked-out branch.";

/// Several commits being cherry-picked or reverted, stopped at one of them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Sequence {
    pub revert: bool,
    /// Commits that come after the one git stopped at.
    pub left: usize,
    /// The one git stopped at has been committed by hand; only the later ones are missing.
    pub committed: bool,
    /// The commit git stopped at, as written in git's list.
    current: String,
}

/// `None` if nothing is in progress, or only a single commit.
pub(crate) fn sequence(repo: &Repository) -> Option<Sequence> {
    let dir = repo.path().join("sequencer");
    let todo = fs::read(dir.join("todo")).ok()?;
    let todo = String::from_utf8_lossy(&todo);
    let mut lines = todo.lines().map(str::trim).filter(|l| !l.is_empty() && !l.starts_with('#'));
    let mut first = lines.next()?.split_whitespace();
    let revert = match first.next()? {
        "revert" => true,
        "pick" => false,
        _ => return None,
    };
    let current = first.next()?.to_owned();
    // Git writes down where HEAD was after the last commit it made itself.
    let committed = !stopped(repo) && head(repo) != saved(repo, "abort-safety");
    Some(Sequence { revert, left: lines.count(), committed, current })
}

/// Git waits for the commit it couldn't apply to be finished.
fn stopped(repo: &Repository) -> bool {
    ["CHERRY_PICK_HEAD", "REVERT_HEAD"].iter().any(|f| repo.path().join(f).exists())
}

fn head(repo: &Repository) -> Option<Oid> {
    repo.refname_to_id("HEAD").ok()
}

fn saved(repo: &Repository, file: &str) -> Option<Oid> {
    Oid::from_str(fs::read_to_string(repo.path().join("sequencer").join(file)).ok()?.trim()).ok()
}

fn command(revert: bool) -> &'static str {
    if revert { "revert" } else { "cherry-pick" }
}

/// `ids`: in the order in which they are applied or taken back.
pub(crate) fn start(workdir: &Path, env: &GitEnv, revert: bool, ids: &[Oid]) -> Result<String, OpError> {
    let repo = Repository::open(workdir).map_err(lib)?;
    if sequence(&repo).is_some() {
        return Err(error(BUSY));
    }
    let before = head(&repo);
    let ids: Vec<String> = ids.iter().map(Oid::to_string).collect();
    let mut args = vec![command(revert)];
    if revert {
        args.push("--no-edit");
    }
    args.extend(ids.iter().map(String::as_str));
    let out = pass_empty(&repo, workdir, env, step(&repo, workdir, env, &args)).map_err(|e| {
        // Uncommitted changes are in the way of one of the commits: rather none of them than half.
        if !stopped(&repo) && sequence(&repo).is_some() && take_back(&repo, workdir, env).is_ok() {
            return error(format!("Nothing was changed: git couldn't go through all of the commits.\n{}", e.message));
        }
        e
    })?;
    if revert && head(&repo) == before {
        return Err(error(NOTHING_LEFT));
    }
    Ok(out)
}

/// Finishes the commit git stopped at and goes on with the later ones. `without_hooks`: where HEAD was when a hook
/// refused that commit.
pub(crate) fn proceed(workdir: &Path, env: &GitEnv, op: &Op, without_hooks: Option<&HeadState>) -> Result<String, OpError> {
    let repo = Repository::open(workdir).map_err(lib)?;
    let mut out = String::new();
    if stopped(&repo) {
        out = match without_hooks {
            Some(head) => commit_without_hooks(workdir, env, op, head),
            None => commit(workdir, env, op),
        }?;
    } else if sequence(&repo).is_none() {
        return Err(error("The operation is already finished."));
    } else if let Some(s) = sequence(&repo)
        && !s.committed
        && !is_empty(&repo, &s)
    {
        // Uncommitted changes were in its way. `--continue` would leave it out without a word.
        let mut args = vec![command(s.revert)];
        if s.revert {
            args.push("--no-edit");
        }
        args.push(&s.current);
        out = step(&repo, workdir, env, &args)?;
    }
    rest(&repo, workdir, env).map(|o| o.unwrap_or(out))
}

/// Leaves out the commit git stopped at and goes on with the later ones.
pub(crate) fn skip(workdir: &Path, env: &GitEnv) -> Result<String, OpError> {
    let repo = Repository::open(workdir).map_err(lib)?;
    let s = sequence(&repo).filter(|s| !s.committed).ok_or_else(|| error("There is no commit to skip any more."))?;
    if stopped(&repo) {
        return pass_empty(&repo, workdir, env, step(&repo, workdir, env, &[command(s.revert), "--skip"]));
    }
    // Not `--skip`: it would throw away staged changes that have nothing to do with the commit.
    rest(&repo, workdir, env).map(Option::unwrap_or_default)
}

/// Back to where it started. Commits made by hand in between stay, together with the ones before them.
pub(crate) fn abort(workdir: &Path, env: &GitEnv, revert: bool) -> Result<String, OpError> {
    let repo = Repository::open(workdir).map_err(lib)?;
    match sequence(&repo) {
        Some(s) if s.committed => run(workdir, env, &[command(s.revert), "--quit"]),
        // Not `--abort`: it would throw away staged changes that were there before.
        Some(_) if !stopped(&repo) => take_back(&repo, workdir, env),
        _ => run(workdir, env, &[command(revert), "--abort"]),
    }
}

/// Removes the commits made so far; refuses if that would touch a file with uncommitted changes.
fn take_back(repo: &Repository, workdir: &Path, env: &GitEnv) -> Result<String, OpError> {
    let revert = sequence(repo).is_some_and(|s| s.revert);
    if let Some(start) = saved(repo, "head").filter(|id| !id.is_zero() && head(repo) != Some(*id)) {
        run(workdir, env, &["reset", "--keep", &start.to_string()])?;
    }
    run(workdir, env, &[command(revert), "--quit"])
}

/// The commits after the current one, which is done or left out; `None` if there is nothing to go on with.
fn rest(repo: &Repository, workdir: &Path, env: &GitEnv) -> Result<Option<String>, OpError> {
    let Some(s) = sequence(repo) else { return Ok(None) };
    pass_empty(repo, workdir, env, step(repo, workdir, env, &[command(s.revert), "--continue"])).map(Some)
}

/// Git stops at a commit whose changes are already gone, with nothing to resolve; goes on after it.
fn pass_empty(repo: &Repository, workdir: &Path, env: &GitEnv, mut result: Result<String, OpError>) -> Result<String, OpError> {
    while result.is_err()
        && !stopped(repo)
        && let Some(s) = sequence(repo)
        && !s.committed
        && is_empty(repo, &s)
    {
        result = step(repo, workdir, env, &[command(s.revert), "--continue"]);
        // Still at the same commit: something else is in the way.
        if sequence(repo).is_some_and(|now| now.left == s.left) {
            break;
        }
    }
    result
}

/// Whether reverting the commit git stopped at would change nothing. (An empty cherry-pick waits like a conflict.)
fn is_empty(repo: &Repository, s: &Sequence) -> bool {
    let trial = || -> Result<bool, git2::Error> {
        let commit = repo.revparse_single(&s.current)?.peel_to_commit()?;
        let head = repo.head()?.peel_to_commit()?;
        let index = repo.revert_commit(&commit, &head, 0, None)?;
        Ok(!index.has_conflicts() && repo.diff_tree_to_index(Some(&head.tree()?), Some(&index), None)?.deltas().len() == 0)
    };
    s.revert && trial().unwrap_or(false)
}

/// Cherry-picks or reverts. If the commit itself fails (it can't be signed, a hook refuses it), git leaves a revert staged
/// without a trace of what it is; that is cleared away, so that the commit can be tried again.
fn step(repo: &Repository, workdir: &Path, env: &GitEnv, args: &[&str]) -> Result<String, OpError> {
    let ours = stopped(repo) || !has_staged(repo).unwrap_or(true);
    let result = run(workdir, env, args);
    // Git refuses to start next to staged changes, so what is staged now comes from git.
    if result.is_err() && ours && !stopped(repo) && has_staged(repo).unwrap_or(false) {
        run(workdir, env, &["reset", "--merge"])?;
    }
    result
}

/// `rejected` stands for a refused push or commit here; the text of a commit message must not be taken for one.
fn run(workdir: &Path, env: &GitEnv, args: &[&str]) -> Result<String, OpError> {
    git(workdir, env, false, args, &[], None).map_err(|e| OpError { rejected: false, ..e })
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use super::*;
    use crate::{head_state, init_repo, load, ref_state, run_op, RepoOp};

    struct Fixture {
        dir: PathBuf,
        env: GitEnv,
    }

    impl Drop for Fixture {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.dir);
        }
    }

    impl Fixture {
        /// Commits `one` to `four`, each adding a file of that name, after `base`.
        fn new(name: &str) -> Self {
            let dir = std::env::temp_dir().join(format!("gc-sequence-{name}-{}", std::process::id()));
            let _ = fs::remove_dir_all(&dir);
            fs::create_dir_all(&dir).unwrap();
            let env = GitEnv { identity: Some(("t".into(), "t@example.com".into())), ..GitEnv::default() };
            init_repo(&dir, &env).unwrap();
            let f = Self { dir, env };
            f.git(&["config", "core.autocrlf", "false"]);
            f.git(&["config", "commit.gpgsign", "false"]);
            for name in ["base", "one", "two", "three", "four"] {
                f.commit(name, name, name);
            }
            f
        }

        fn git(&self, args: &[&str]) -> String {
            git(&self.dir, &self.env, false, args, &[], None).unwrap()
        }

        fn write(&self, file: &str, text: &str) {
            fs::write(self.dir.join(file), format!("{text}\n")).unwrap();
        }

        fn read(&self, file: &str) -> Option<String> {
            fs::read_to_string(self.dir.join(file)).ok().map(|t| t.trim_end().to_owned())
        }

        fn commit(&self, file: &str, text: &str, message: &str) -> Oid {
            self.write(file, text);
            self.git(&["add", "-A"]);
            self.git(&["commit", "-qm", message]);
            self.id("HEAD")
        }

        fn id(&self, rev: &str) -> Oid {
            Oid::from_str(&self.git(&["rev-parse", rev])).unwrap()
        }

        /// The commits with these messages.
        fn ids(&self, messages: &[&str]) -> Vec<Oid> {
            let log = self.git(&["log", "--format=%H %s"]);
            let find = |m: &&str| log.lines().find_map(|l| l.split_once(' ').filter(|(_, s)| s == m));
            messages.iter().map(|m| Oid::from_str(find(m).unwrap().0).unwrap()).collect()
        }

        fn run(&self, op: Op) -> Result<String, OpError> {
            run_op(&self.dir, &self.env, &op)
        }

        fn revert(&self, revs: &[&str]) -> Result<String, OpError> {
            self.run(Op::Revert(self.ids(revs)))
        }

        /// The newest commits, newest first.
        fn log(&self, n: usize) -> Vec<String> {
            self.git(&["log", &format!("-{n}"), "--format=%s"]).lines().map(str::to_owned).collect()
        }

        fn status(&self) -> String {
            self.git(&["status", "--porcelain"])
        }

        fn sequence(&self) -> Option<(RepoOp, usize, bool)> {
            let snap = load(&self.dir, 100).unwrap();
            snap.sequence.map(|s| (snap.op, s.left, s.committed))
        }

        /// Reverting `four`, `two` and `one` stops at `two`.
        fn stop_at_two(&self) {
            self.commit("two", "changed", "later");
            assert!(self.revert(&["four", "two", "one"]).unwrap_err().message.contains("two"));
            assert_eq!(self.sequence(), Some((RepoOp::Revert, 1, false)));
        }
    }

    #[test]
    fn reverts_several_commits_in_the_given_order() {
        let f = Fixture::new("order");
        // Both changed the same line: only newest first works.
        f.commit("base", "b", "b");
        f.commit("base", "c", "c");
        f.write("new", "untracked");
        let before = ref_state(&f.dir).unwrap();
        f.revert(&["c", "b", "two"]).unwrap();
        assert_eq!(f.log(4), ["Revert \"two\"", "Revert \"b\"", "Revert \"c\"", "c"]);
        assert_eq!((f.read("base").as_deref(), f.read("two"), f.sequence()), (Some("base"), None, None));
        let op = Op::Revert(vec![]);
        assert!(op.undoable() && !op.soft_undo());
        f.run(Op::Restore { label: String::new(), to: before.clone(), soft: false, undo: true }).unwrap();
        assert_eq!(ref_state(&f.dir).unwrap(), before);
        assert_eq!(f.status(), "?? new");
    }

    #[test]
    fn goes_on_with_the_later_commits_after_a_conflict() {
        let f = Fixture::new("continue");
        f.stop_at_two();
        f.git(&["rm", "-q", "two"]);
        f.run(Op::SequenceContinue { revert: true }).unwrap();
        assert_eq!(f.log(3), ["Revert \"one\"", "Revert \"two\"", "Revert \"four\""]);
        assert_eq!((f.sequence(), f.status()), (None, String::new()));

        // The same for a cherry-pick.
        let base = f.ids(&["base"])[0].to_string();
        let picks = f.ids(&["two", "three", "four"]);
        f.git(&["switch", "-qc", "side", &base]);
        f.commit("two", "mine", "mine");
        assert!(f.run(Op::CherryPick(picks)).is_err());
        assert_eq!(f.sequence(), Some((RepoOp::CherryPick, 2, false)));
        f.write("two", "both");
        f.git(&["add", "two"]);
        f.run(Op::SequenceContinue { revert: false }).unwrap();
        assert_eq!(f.log(4), ["four", "three", "two", "mine"]);
        assert_eq!(f.sequence(), None);
    }

    #[test]
    fn a_commit_made_by_hand_leaves_the_rest_waiting() {
        let f = Fixture::new("by-hand");
        f.stop_at_two();
        f.git(&["rm", "-q", "two"]);
        f.run(Op::Commit { message: "My revert".into(), amend: false, all: false }).unwrap();
        assert_eq!(f.sequence(), Some((RepoOp::Revert, 1, true)));
        assert!(ref_state(&f.dir).is_none(), "no undo in the middle");
        assert!(f.revert(&["three"]).unwrap_err().message.contains("in progress"));
        assert!(f.run(Op::SequenceSkip).unwrap_err().message.contains("skip"));
        f.run(Op::SequenceContinue { revert: true }).unwrap();
        assert_eq!(f.log(2), ["Revert \"one\"", "My revert"]);
        assert_eq!(f.sequence(), None);
    }

    #[test]
    fn aborting_keeps_commits_made_by_hand() {
        let f = Fixture::new("abort-by-hand");
        f.stop_at_two();
        f.git(&["rm", "-q", "two"]);
        f.run(Op::Commit { message: "My revert".into(), amend: false, all: false }).unwrap();
        f.write("three", "staged");
        f.git(&["add", "three"]);
        f.run(Op::SequenceAbort { revert: true }).unwrap();
        assert_eq!((f.sequence(), f.log(1), f.status()), (None, vec!["My revert".into()], "M  three".into()));
    }

    #[test]
    fn skips_or_aborts_at_a_conflict() {
        let f = Fixture::new("skip");
        f.stop_at_two();
        f.run(Op::SequenceSkip).unwrap();
        assert_eq!(f.log(3), ["Revert \"one\"", "Revert \"four\"", "later"]);
        assert_eq!((f.read("two").as_deref(), f.sequence()), (Some("changed"), None));

        let f = Fixture::new("abort");
        f.stop_at_two();
        f.run(Op::SequenceAbort { revert: true }).unwrap();
        assert_eq!((f.log(1), f.sequence(), f.status()), (vec!["later".into()], None, String::new()));
    }

    #[test]
    fn passes_over_commits_that_are_already_reverted() {
        let f = Fixture::new("empty");
        f.revert(&["two"]).unwrap();
        f.revert(&["three", "two", "one"]).unwrap();
        assert_eq!(f.log(3), ["Revert \"one\"", "Revert \"three\"", "Revert \"two\""]);
        // The last one of the list, and all of them.
        f.revert(&["four", "one"]).unwrap();
        assert_eq!(f.log(2), ["Revert \"four\"", "Revert \"one\""]);
        assert_eq!(f.revert(&["three", "two"]).unwrap_err().message, NOTHING_LEFT);
        assert_eq!((f.sequence(), f.status()), (None, String::new()));
    }

    #[test]
    fn uncommitted_changes_in_the_way_leave_everything_as_it_was() {
        let f = Fixture::new("dirty");
        let head = f.id("HEAD");
        f.write("two", "edited");
        f.write("base", "edited");
        // `four` could be reverted, `two` can't.
        for op in [Op::Revert(f.ids(&["four", "two", "one"])), Op::Revert(f.ids(&["two", "one"]))] {
            let e = f.run(op).unwrap_err().message;
            assert!(e.starts_with("Nothing was changed") && e.contains("two"), "{e}");
            assert_eq!((f.id("HEAD"), f.status(), f.sequence()), (head, "M base\n M two".into(), None));
        }
        // Staged changes, which git doesn't accept at all.
        f.git(&["add", "base"]);
        assert!(f.revert(&["four", "three"]).unwrap_err().message.starts_with("Nothing was changed"));
        assert_eq!((f.id("HEAD"), f.sequence()), (head, None));
        assert_eq!((f.git(&["diff", "--cached", "--name-only"]), f.read("two").as_deref()), ("base".into(), Some("edited")));
    }

    #[test]
    fn a_commit_that_was_blocked_later_is_tried_again() {
        let blocked = |name: &str| {
            let f = Fixture::new(name);
            f.stop_at_two();
            f.git(&["rm", "-q", "two"]);
            f.write("one", "edited");
            assert!(f.run(Op::SequenceContinue { revert: true }).unwrap_err().message.contains("one"));
            assert_eq!(f.sequence(), Some((RepoOp::Revert, 0, false)));
            f
        };
        let f = blocked("retry");
        assert!(f.run(Op::SequenceContinue { revert: true }).is_err(), "still in the way");
        assert_eq!(f.sequence(), Some((RepoOp::Revert, 0, false)));
        f.git(&["checkout", "one"]);
        f.run(Op::SequenceContinue { revert: true }).unwrap();
        assert_eq!(f.log(3), ["Revert \"one\"", "Revert \"two\"", "Revert \"four\""]);
        assert_eq!(f.sequence(), None);

        let f = blocked("blocked-skip");
        f.run(Op::SequenceSkip).unwrap();
        assert_eq!((f.log(1), f.read("one").as_deref(), f.sequence()), (vec!["Revert \"two\"".into()], Some("edited"), None));

        // Aborting goes back all the way, but keeps what isn't committed, staged or not.
        let f = blocked("blocked-abort");
        f.git(&["add", "one"]);
        assert!(f.run(Op::SequenceSkip).is_err());
        f.run(Op::SequenceAbort { revert: true }).unwrap();
        assert_eq!((f.log(1), f.read("one").as_deref(), f.sequence()), (vec!["later".into()], Some("edited"), None));
    }

    #[test]
    fn a_refused_commit_can_go_on_without_hooks() {
        let f = Fixture::new("hook");
        f.stop_at_two();
        f.git(&["rm", "-q", "two"]);
        let hook = f.dir.join(".git/hooks/pre-commit");
        fs::create_dir_all(hook.parent().unwrap()).unwrap();
        fs::write(&hook, "#!/bin/sh\necho no\nexit 1\n").unwrap();
        #[cfg(unix)]
        fs::set_permissions(&hook, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
        let op = Op::SequenceContinue { revert: true };
        assert!(f.run(op.clone()).unwrap_err().rejected);
        assert_eq!(f.sequence(), Some((RepoOp::Revert, 1, false)));
        let head = head_state(&f.dir).unwrap();
        f.run(Op::WithoutHooks { op: Box::new(op), head }).unwrap();
        assert_eq!(f.log(2), ["Revert \"one\"", "Revert \"two\""]);
    }

    #[test]
    fn a_revert_that_cant_be_committed_leaves_nothing_behind() {
        let f = Fixture::new("sign");
        let head = f.id("HEAD");
        f.write("base", "edited");
        f.git(&["config", "gpg.format", "openpgp"]);
        f.git(&["config", "gpg.program", "no-such-program"]);
        f.git(&["config", "commit.gpgsign", "true"]);
        for revs in [&["four", "two"][..], &["four"]] {
            assert!(f.revert(revs).is_err());
            assert_eq!((f.id("HEAD"), f.status(), f.sequence()), (head, "M base".into(), None));
        }
        f.git(&["config", "commit.gpgsign", "false"]);
        f.stop_at_two();
        f.git(&["rm", "-q", "two"]);
        f.git(&["commit", "-qm", "By hand"]);
        f.git(&["config", "commit.gpgsign", "true"]);
        let go_on = || f.run(Op::SequenceContinue { revert: true });
        assert!(go_on().is_err());
        assert_eq!((f.sequence(), f.status()), (Some((RepoOp::Revert, 0, false)), String::new()));
        f.git(&["config", "commit.gpgsign", "false"]);
        go_on().unwrap();
        assert_eq!(f.log(2), ["Revert \"one\"", "By hand"]);
    }

    #[test]
    fn works_in_a_linked_worktree() {
        let f = Fixture::new("worktree");
        let tree = f.dir.with_extension("tree");
        let _ = fs::remove_dir_all(&tree);
        f.commit("two", "changed", "later");
        f.git(&["worktree", "add", "-q", "-b", "other", tree.to_str().unwrap()]);
        let linked = Fixture { dir: tree, env: f.env.clone() };
        assert!(linked.revert(&["two", "one"]).is_err());
        assert_eq!((linked.sequence(), f.sequence()), (Some((RepoOp::Revert, 1, false)), None));
        linked.git(&["rm", "-q", "two"]);
        linked.run(Op::SequenceContinue { revert: true }).unwrap();
        assert_eq!(linked.log(1), ["Revert \"one\""]);
    }
}
