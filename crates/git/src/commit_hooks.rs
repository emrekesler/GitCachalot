//! Commits that a repository's `pre-commit` or `commit-msg` hook refuses, and making them without these hooks.

use std::path::Path;

use git2::{Oid, Repository};

use crate::cli::GitEnv;
use crate::ops::{git, Op, OpError};

/// What HEAD names (the full ref of a branch, or `HEAD` if detached) and the commit there, if there is one yet.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HeadState {
    name: String,
    pub id: Option<Oid>,
}

pub fn head_state(repo: &Path) -> Option<HeadState> {
    let repo = Repository::open(repo).ok()?;
    let head = repo.find_reference("HEAD").ok()?;
    let name = match head.symbolic_target() {
        Ok(Some(branch)) => branch.to_owned(),
        _ => "HEAD".to_owned(),
    };
    Some(HeadState { name, id: repo.refname_to_id("HEAD").ok() })
}

/// The arguments and the message of the operations that are a single `git commit`.
fn command(op: &Op) -> Option<(Vec<&'static str>, Option<&[u8]>)> {
    Some(match op {
        Op::Commit { message, amend: false, .. } => (vec!["commit", "-F", "-"], Some(message.as_bytes())),
        Op::Commit { message, amend: true, .. } => (vec!["commit", "-F", "-", "--amend"], Some(message.as_bytes())),
        Op::RewordHead(message) => (vec!["commit", "--amend", "--only", "--allow-empty", "-F", "-"], Some(message.as_bytes())),
        Op::MergeContinue | Op::SequenceContinue { .. } => (vec!["commit", "--no-edit"], None),
        _ => return None,
    })
}

fn error(message: &str) -> OpError {
    OpError { message: message.into(), rejected: false }
}

/// Commits what is staged. If a hook refuses it, the error is `rejected`; its first line names the hook and the rest
/// is what the hook wrote.
pub(crate) fn commit(repo: &Path, env: &GitEnv, op: &Op) -> Result<String, OpError> {
    let (args, input) = command(op).ok_or_else(|| error("This operation can't be done without hooks."))?;
    // A refusing hook looks like any other failure of `git commit`, so git writes down what it runs. In git's own
    // folder, not a shared one; the file watcher skips `.lock` files.
    let trace = Repository::open(repo).ok().map(|r| r.path().join(format!("gc-hooks-{}.lock", std::process::id())));
    let trace = trace.filter(|t| std::fs::write(t, "").is_ok());
    let vars: Vec<_> = trace.iter().filter_map(|t| Some(("GIT_TRACE2_EVENT", t.to_str()?.to_owned()))).collect();
    let result = git(repo, env, false, &args, &vars, input);
    let events = trace.map(|t| {
        let events = std::fs::read(&t).unwrap_or_default();
        let _ = std::fs::remove_file(&t);
        String::from_utf8_lossy(&events).into_owned()
    });
    result.map_err(|e| {
        let headline = match events.as_deref().and_then(refusing_hook) {
            Some("pre-commit") => "The pre-commit hook rejected the commit.",
            Some(_) => "The commit-msg hook rejected the commit.",
            None => return OpError { rejected: false, ..e },
        };
        let output = if e.message == NO_REASON { "" } else { &e.message };
        OpError { message: format!("{headline}\n{output}").trim_end().to_owned(), rejected: true }
    })
}

/// What `git` reports for a failure without any output.
pub(crate) const NO_REASON: &str = "Git failed without saying why.";

/// Makes the commit a hook refused, without `pre-commit` and `commit-msg`. `head`: where HEAD was then; amending or
/// committing on top of anything else isn't what the user agreed to. Only what is staged goes in: the refused commit
/// has already staged everything it was asked to.
pub(crate) fn commit_without_hooks(repo: &Path, env: &GitEnv, op: &Op, head: &HeadState) -> Result<String, OpError> {
    let (mut args, input) = command(op).ok_or_else(|| error("This operation can't be done without hooks."))?;
    if head_state(repo).as_ref() != Some(head) {
        return Err(error("The branch changed after the hook rejected the commit, so nothing was committed. Try the commit again."));
    }
    args.push("--no-verify");
    git(repo, env, false, &args, &[], input)
}

/// The hook that made `git commit` fail, from git's own events (one JSON object per line).
fn refusing_hook(events: &str) -> Option<&'static str> {
    let field = |line: &str, name: &str| -> Option<String> {
        let rest = line.split_once(&format!("\"{name}\":"))?.1;
        Some(rest.split([',', '}']).next()?.trim_matches('"').to_owned())
    };
    // Git commands run by a hook write here too, under an id of their own.
    let ours = field(events.lines().next()?, "sid")?;
    let of_kind = |line: &str, kind: &str| field(line, "event").as_deref() == Some(kind) && field(line, "sid").as_ref() == Some(&ours);
    let mut running = None;
    for line in events.lines() {
        if of_kind(line, "child_start") {
            let hook = field(line, "hook_name");
            running = ["pre-commit", "commit-msg"].into_iter().find(|h| hook.as_deref() == Some(h)).zip(field(line, "child_id"));
        } else if of_kind(line, "child_exit")
            && let Some((hook, id)) = &running
            && field(line, "child_id").as_ref() == Some(id)
            && field(line, "code").is_some_and(|c| c != "0")
        {
            return Some(hook);
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::run_op;
    use std::fs;
    use std::path::PathBuf;

    struct Repo(PathBuf, GitEnv);

    impl Repo {
        fn new(name: &str) -> Self {
            let dir = std::env::temp_dir().join(format!("gc-commit-hooks-{name}-{}", std::process::id()));
            let _ = fs::remove_dir_all(&dir);
            fs::create_dir_all(&dir).unwrap();
            let r = Self(dir, GitEnv { identity: Some(("t".into(), "t@example.com".into())), ..GitEnv::default() });
            r.git(&["init", "-q", "-b", "main"]);
            r.git(&["config", "commit.gpgsign", "false"]);
            r.git(&["config", "core.autocrlf", "false"]);
            // A hooks folder set for the whole computer would be used instead.
            r.git(&["config", "core.hooksPath", ".git/hooks"]);
            r
        }

        fn git(&self, args: &[&str]) -> String {
            git(&self.0, &self.1, false, args, &[], None).unwrap()
        }

        fn write(&self, path: &str, text: &str) {
            fs::write(self.0.join(path), text).unwrap();
        }

        fn hook(&self, name: &str, script: &str) {
            let path = self.0.join(".git/hooks").join(name);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(&path, format!("#!/bin/sh\n{script}\n")).unwrap();
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                fs::set_permissions(&path, fs::Permissions::from_mode(0o755)).unwrap();
            }
        }

        fn run(&self, op: &Op) -> Result<String, OpError> {
            let result = run_op(&self.0, &self.1, op);
            let left = fs::read_dir(self.0.join(".git")).unwrap().flatten().any(|e| e.file_name().to_string_lossy().starts_with("gc-hooks"));
            assert!(!left, "the list of events is still there");
            result
        }

        fn skip(&self, op: &Op) -> Result<String, OpError> {
            self.run(&Op::WithoutHooks { op: Box::new(op.clone()), head: head_state(&self.0).unwrap() })
        }

        fn log(&self) -> String {
            self.git(&["log", "--format=%s"]).replace('\n', " ")
        }
    }

    impl Drop for Repo {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn commit_op(message: &str, amend: bool, all: bool) -> Op {
        Op::Commit { message: message.into(), amend, all }
    }

    #[test]
    fn a_refused_commit_names_the_hook_and_can_be_made_without_it() {
        let r = Repo::new("refused");
        r.write("a.txt", "one\n");
        // The hook runs git itself, and that command fails too.
        r.hook("pre-commit", "git rev-parse --verify -q nothing\necho 'fetch first: lint failed' >&2\nexit 1");
        let first = commit_op("First", false, true);
        let e = r.run(&first).unwrap_err();
        assert!(e.rejected);
        assert_eq!(e.message, "The pre-commit hook rejected the commit.\nfetch first: lint failed");
        assert_eq!(head_state(&r.0).unwrap(), HeadState { name: "refs/heads/main".into(), id: None });

        // Written after the refusal: not part of what was asked for.
        r.write("later.txt", "x\n");
        r.skip(&first).unwrap();
        assert_eq!((r.log().as_str(), r.git(&["status", "--porcelain"]).as_str()), ("First", "?? later.txt"));

        r.hook("pre-commit", "exit 0");
        r.hook("commit-msg", "exit 7");
        let amend = commit_op("Better", true, false);
        let e = r.run(&amend).unwrap_err();
        assert_eq!((e.message.as_str(), e.rejected), ("The commit-msg hook rejected the commit.", true));
        r.skip(&amend).unwrap();
        assert_eq!(r.log(), "Better");

        // Changing only the message leaves staged files out, with and without the hooks.
        r.git(&["add", "-A"]);
        let reword = Op::RewordHead("Best".into());
        assert!(r.run(&reword).unwrap_err().rejected);
        r.skip(&reword).unwrap();
        assert_eq!((r.log().as_str(), r.git(&["status", "--porcelain"]).as_str()), ("Best", "A  later.txt"));
    }

    #[test]
    fn other_failures_are_not_blamed_on_a_hook() {
        let r = Repo::new("other");
        r.hook("pre-commit", "exit 0");
        r.hook("post-commit", "exit 1");
        r.write("a.txt", "one\n");
        r.run(&commit_op("First", false, true)).unwrap();
        let e = r.run(&commit_op("Nothing", false, false)).unwrap_err();
        assert!(!e.rejected && e.message.contains("nothing to commit"), "{}", e.message);
        // `--no-verify` doesn't skip this one, so skipping isn't offered.
        r.hook("prepare-commit-msg", "echo no >&2; exit 1");
        r.write("a.txt", "two\n");
        assert!(!r.run(&commit_op("Second", false, true)).unwrap_err().rejected);
    }

    #[test]
    fn refuses_when_head_moved_in_the_meantime() {
        let r = Repo::new("moved");
        r.write("a.txt", "one\n");
        r.run(&commit_op("First", false, true)).unwrap();
        let head = head_state(&r.0).unwrap();
        let skip = Op::WithoutHooks { op: Box::new(commit_op("Mine", true, false)), head };
        let refused = |r: &Repo| r.run(&skip).unwrap_err().message.starts_with("The branch changed after");
        // Another branch at the same commit, then the same branch at another commit.
        r.git(&["switch", "-q", "-c", "other"]);
        assert!(refused(&r));
        r.git(&["switch", "-q", "main"]);
        r.git(&["commit", "-q", "--allow-empty", "-m", "Theirs"]);
        assert!(refused(&r));
        assert_eq!(r.log(), "Theirs First");
        r.git(&["reset", "-q", "--hard", "HEAD~1"]);
        r.git(&["switch", "-q", "--detach"]);
        assert!(refused(&r));
        assert_eq!(r.log(), "First");
    }

    #[test]
    fn finishes_a_merge_the_hook_refused_in_a_linked_worktree() {
        let r = Repo::new("merge");
        r.write("a.txt", "one\n");
        r.run(&commit_op("First", false, true)).unwrap();
        r.git(&["switch", "-q", "-c", "side"]);
        r.write("b.txt", "b\n");
        r.run(&commit_op("Side", false, true)).unwrap();
        let tree = r.0.join(".git/tree ü");
        r.git(&["worktree", "add", "-q", tree.to_str().unwrap(), "main"]);
        r.git(&["config", "core.hooksPath", r.0.join(".git/hooks").to_str().unwrap()]);
        r.hook("pre-commit", "exit 1");
        let git = |args: &[&str]| git(&tree, &r.1, false, args, &[], None).unwrap();
        git(&["merge", "-q", "--no-ff", "--no-commit", "side"]);
        assert!(run_op(&tree, &r.1, &Op::MergeContinue).unwrap_err().rejected);
        let head = head_state(&tree).unwrap();
        run_op(&tree, &r.1, &Op::WithoutHooks { op: Box::new(Op::MergeContinue), head }).unwrap();
        assert_eq!(git(&["log", "-1", "--format=%s|%p"]).split(' ').count(), 4, "Merge branch 'side'|two parents");
    }
}
