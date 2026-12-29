//! Add the staged changes to an earlier commit (a "fixup") without touching the working directory.
//!
//! `git commit --fixup` followed by an autosquash rebase is not used on purpose: the rebase checks out
//! old versions of the files, which can overwrite ignored files, fails on files another program keeps
//! open, and needs unstaged changes to be stashed. The new commits are built from trees instead, so the
//! files and the index stay as they are and only the branch moves, in one step, once everything succeeded.

use std::path::Path;

use git2::{Commit, MergeOptions, Oid, Repository, RepositoryState, Tree};

use crate::cli::{run, GitEnv};
use crate::ops::{short, OpError};

pub(crate) fn error(message: impl Into<String>) -> OpError {
    OpError { message: message.into(), rejected: false }
}

pub(crate) fn lib(e: git2::Error) -> OpError {
    error(e.message())
}

pub(crate) const BUSY: &str = "Nothing was changed: resolve the conflicts or finish the operation in progress first.";

pub(crate) const SHALLOW: &str = "Nothing was changed: this is the oldest commit of a shallow clone.";

const CONFLICT: &str = "Nothing was changed: later commits changed the same or neighbouring lines as the staged changes. Commit them separately instead.";

pub(crate) const NOT_REWRITABLE: &str = "Only commits in the checked-out branch's history, with no merge commit after them, can be changed.";

/// Git in this folder, with the identity of the profile.
pub(crate) struct Git<'a>(pub &'a Path, pub &'a GitEnv);

impl Git<'_> {
    /// Runs git with these extra environment variables and returns what it printed, without the last line ending.
    pub(crate) fn run(&self, args: &[&str], vars: &[(&str, &str)], input: Option<&str>) -> Result<String, OpError> {
        let mut cmd = self.1.command(self.0, false);
        cmd.args(args).envs(vars.iter().copied());
        let out = run(cmd, input.map(str::as_bytes)).map_err(|e| error(format!("Couldn't run git: {e}")))?;
        if out.ok {
            Ok(out.stdout.trim_end_matches(['\r', '\n']).to_owned())
        } else {
            Err(error(format!("{}{}", out.stdout, out.stderr).trim()))
        }
    }

    /// Whether new commits are to be signed: `commit-tree` ignores commit.gpgSign.
    pub(crate) fn signs(&self) -> bool {
        self.run(&["config", "--type=bool", "--get", "commit.gpgsign"], &[], None).is_ok_and(|v| v == "true")
    }
}

pub(crate) fn add_to_commit(workdir: &Path, env: &GitEnv, target: Oid) -> Result<String, OpError> {
    let git = Git(workdir, env);
    let repo = Repository::open(workdir).map_err(lib)?;
    if repo.state() != RepositoryState::Clean || repo.index().map_err(lib)?.has_conflicts() {
        return Err(error(BUSY));
    }
    let head = repo.head().and_then(|h| h.peel_to_commit()).map_err(lib)?;
    let chain = chain(&repo, &head, target)?;

    // Same check a normal commit gets. It may also change what is staged, so it runs first.
    if workdir.join(git.run(&["rev-parse", "--git-path", "hooks/pre-commit"], &[], None)?).exists() {
        git.run(&["hook", "run", "--ignore-missing", "pre-commit"], &[], None)?;
    }
    let staged = Oid::from_str(&git.run(&["write-tree"], &[], None)?).map_err(lib)?;
    let staged = repo.find_tree(staged).map_err(lib)?;
    let head_tree = head.tree().map_err(lib)?;
    if staged.id() == head_tree.id() {
        return Err(error("There are no staged changes."));
    }

    let sign = git.signs();
    let mut parent: Option<Commit> = None;
    for c in &chain {
        let old = c.tree().map_err(lib)?;
        // Not `parents().next()`: that hides an unreadable parent, and the history before it would be cut off.
        let old_parent = if c.parent_count() == 0 { None } else { Some(c.parent(0).map_err(lib)?) };
        let tree = match (&parent, &old_parent) {
            (Some(new), Some(base)) => merge(&repo, &base.tree().map_err(lib)?, &new.tree().map_err(lib)?, &old)?,
            _ => merge(&repo, &head_tree, &old, &staged)?,
        };
        let is_empty = |tree: &Tree, parent: Option<&Commit>| parent.map_or(tree.is_empty(), |p| p.tree_id() == tree.id());
        if is_empty(&tree, parent.as_ref().or(old_parent.as_ref())) && !is_empty(&old, old_parent.as_ref()) {
            return Err(error("Nothing was changed: a commit would be left empty. To remove it, use an interactive rebase."));
        }
        let new_parent = parent.as_ref().map(Commit::id).or(old_parent.map(|p| p.id()));
        let id = write_commit(&git, c, tree.id(), new_parent.as_slice(), None, sign)?;
        parent = Some(repo.find_commit(id).map_err(lib)?);
    }
    let new = parent.ok_or_else(|| error(NOT_REWRITABLE))?;
    // Otherwise part of the change would silently end up staged in reverse.
    if new.tree_id() != staged.id() {
        return Err(error(CONFLICT));
    }
    // Refused by git if HEAD moved in the meantime.
    let message = format!("fixup: {}", short(target));
    git.run(&["update-ref", "-m", &message, "HEAD", &new.id().to_string(), &head.id().to_string()], &[], None)
}

/// Commits from `target` to `head`, oldest first.
fn chain<'r>(repo: &Repository, head: &Commit<'r>, target: Oid) -> Result<Vec<Commit<'r>>, OpError> {
    let mut out = vec![head.clone()];
    loop {
        let c = &out[out.len() - 1];
        let found = c.id() == target;
        if c.parent_count() > 1 || (c.parent_count() == 0 && !found) {
            return Err(error(NOT_REWRITABLE));
        }
        if found {
            // At the edge of a shallow clone the parent is hidden; rewriting would cut the history there.
            if c.parent_count() == 0 && repo.is_shallow() {
                return Err(error(SHALLOW));
            }
            out.reverse();
            return Ok(out);
        }
        let parent = c.parent(0).map_err(lib)?;
        out.push(parent);
    }
}

fn merge<'r>(repo: &'r Repository, base: &Tree, ours: &Tree, theirs: &Tree) -> Result<Tree<'r>, OpError> {
    let mut index = repo.merge_trees(base, ours, theirs, Some(MergeOptions::new().find_renames(true))).map_err(lib)?;
    if index.has_conflicts() {
        return Err(error(CONFLICT));
    }
    index.write_tree_to(repo).and_then(|id| repo.find_tree(id)).map_err(lib)
}

/// Copy of `c` (same author date and message) with this tree and these parents. `author`: another name and email.
pub(crate) fn write_commit(
    git: &Git,
    c: &Commit,
    tree: Oid,
    parents: &[Oid],
    author: Option<(&str, &str)>,
    sign: bool,
) -> Result<Oid, OpError> {
    let old = c.author();
    let who = author.map_or_else(|| old.name().and_then(|name| Ok((name, old.email()?))), Ok);
    let utf8 = c.message_encoding().is_ok_and(|e| e.is_none_or(|e| e.eq_ignore_ascii_case("utf-8")));
    let (true, Ok(message), Ok((name, email))) = (utf8, c.message_raw(), who) else {
        return Err(error(format!("Nothing was changed: the text of a commit isn't stored as UTF-8.\n{}", short(c.id()))));
    };
    let when = old.when();
    let offset = when.offset_minutes().abs();
    let date = format!("@{} {}{:02}{:02}", when.seconds(), when.sign(), offset / 60, offset % 60);
    let (tree, parents) = (tree.to_string(), parents.iter().map(Oid::to_string).collect::<Vec<_>>());
    // The message is passed as UTF-8, whatever encoding the repository is set to write.
    let mut args = vec!["-c", "i18n.commitEncoding=UTF-8", "commit-tree"];
    if sign {
        args.push("-S");
    }
    for p in &parents {
        args.extend(["-p", p]);
    }
    args.extend(["-F", "-", &tree]);
    let vars = [("GIT_AUTHOR_NAME", name), ("GIT_AUTHOR_EMAIL", email), ("GIT_AUTHOR_DATE", date.as_str())];
    Oid::from_str(&git.run(&args, &vars, Some(message))?).map_err(lib)
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::path::PathBuf;

    use super::*;
    use crate::{ref_state, run_op, Op};

    struct Repo {
        dir: PathBuf,
        env: GitEnv,
    }

    impl Repo {
        fn new(name: &str) -> Self {
            let dir = std::env::temp_dir().join(format!("gc-fixup-{name}-{}", std::process::id()));
            let _ = fs::remove_dir_all(&dir);
            Repository::init(&dir).unwrap().config().unwrap().set_bool("core.autocrlf", false).unwrap();
            Self { dir, env: GitEnv { identity: Some(("t".into(), "t@example.com".into())), ..GitEnv::default() } }
        }

        fn git(&self, args: &[&str]) -> String {
            let mut cmd = self.env.command(&self.dir, false);
            cmd.args(args);
            let out = run(cmd, None).unwrap();
            assert!(out.ok, "{args:?}: {}", out.stderr);
            out.stdout.trim_end().to_owned()
        }

        fn write(&self, file: &str, text: &str) {
            fs::write(self.dir.join(file), text).unwrap();
        }

        fn read(&self, file: &str) -> String {
            fs::read_to_string(self.dir.join(file)).unwrap()
        }

        fn commit(&self, file: &str, text: &str, message: &str) -> Oid {
            self.write(file, text);
            self.git(&["add", "-A"]);
            self.git(&["commit", "-q", "--date=@1000000000 -0330", "--author=Ayşe Ö <a@example.com>", "-m", message]);
            self.id("HEAD")
        }

        fn id(&self, rev: &str) -> Oid {
            Oid::from_str(&self.git(&["rev-parse", rev])).unwrap()
        }

        fn fixup(&self, target: Oid) -> Result<String, OpError> {
            run_op(&self.dir, &self.env, &Op::AddToCommit(target))
        }

        /// The change is refused and neither the branch nor the index moves.
        fn refuses(&self, target: Oid, reason: &str) {
            let state = || (self.id("HEAD"), self.git(&["write-tree"]), self.git(&["status", "--porcelain"]));
            let before = state();
            let e = self.fixup(target).unwrap_err().message;
            assert!(e.contains(reason), "{e}");
            assert_eq!(state(), before);
        }
    }

    impl Drop for Repo {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.dir);
        }
    }

    #[test]
    fn adds_staged_changes_to_an_earlier_commit() {
        let r = Repo::new("basic");
        r.commit("base.txt", "base\n", "base");
        let target = r.commit("a [1].txt", "one\n", "# target\n\nbody ğ");
        r.commit("b.txt", "b\n", "later");
        r.git(&["commit", "-q", "--allow-empty", "-m", "empty"]);

        r.write("a [1].txt", "ONE\n");
        r.write("new.txt", "new\n");
        r.git(&["add", "-A"]);
        r.write("b.txt", "unstaged\n");
        r.write("untracked.txt", "u\n");
        let before = ref_state(&r.dir).unwrap();
        r.fixup(target).unwrap();

        assert_eq!(r.git(&["log", "--format=%s"]), "empty\nlater\n# target\nbase");
        assert_eq!(r.git(&["log", "-1", "--format=%an|%ae|%ad|%B", "--date=raw", "HEAD~2"]), "Ayşe Ö|a@example.com|1000000000 -0330|# target\n\nbody ğ");
        assert_eq!(r.git(&["show", "HEAD~2:a [1].txt"]), "ONE");
        assert_eq!(r.git(&["show", "HEAD~2:new.txt"]), "new");
        assert_eq!(r.git(&["show", "--name-only", "--format=", "HEAD~1"]), "b.txt");
        assert_eq!(r.git(&["status", "--porcelain"]), " M b.txt\n?? untracked.txt");
        assert_eq!(r.read("b.txt"), "unstaged\n");
        assert_eq!(r.git(&["fsck", "--strict"]), "");

        // Undo puts the changes back in the index, next to the unstaged ones; redo takes them again.
        let after = ref_state(&r.dir).unwrap();
        let op = Op::AddToCommit(target);
        assert!(op.undoable() && op.soft_undo());
        let restore = |to: &crate::RefState, undo| run_op(&r.dir, &r.env, &Op::Restore { label: String::new(), to: to.clone(), soft: op.soft_undo(), undo }).unwrap();
        restore(&before, true);
        assert_eq!(ref_state(&r.dir).unwrap(), before);
        assert_eq!(r.git(&["diff", "--cached", "--name-only"]), "a [1].txt\nnew.txt");
        assert_eq!(r.read("b.txt"), "unstaged\n");
        restore(&after, false);
        assert_eq!(r.git(&["diff", "--cached", "--name-only"]), "");
    }

    #[test]
    fn works_on_the_last_the_first_and_a_detached_commit() {
        let r = Repo::new("ends");
        let first = r.commit("a.txt", "a\n", "first");
        r.commit("b.txt", "b\n", "second");
        let stage = |text: &str| {
            r.write("c.txt", text);
            r.git(&["add", "-A"]);
        };
        stage("1\n");
        r.fixup(first).unwrap();
        assert_eq!(r.git(&["log", "--format=%s"]), "second\nfirst");
        assert_eq!(r.git(&["show", "HEAD~1:c.txt"]), "1");
        let branch = r.git(&["branch", "--show-current"]);
        let tip = r.id("HEAD");
        r.git(&["switch", "-q", "--detach"]);
        stage("2\n");
        r.fixup(tip).unwrap();
        assert_eq!(r.git(&["show", "HEAD:c.txt"]), "2");
        assert_eq!(r.id(&branch), tip, "the branch isn't checked out, so it stays");
        assert_eq!(r.id("HEAD~1"), r.id(&format!("{branch}~1")));
    }

    #[test]
    fn follows_a_file_renamed_later() {
        let r = Repo::new("rename");
        let text = |first: &str| format!("{first}\n2\n3\n4\n5\n6\n7\n8\n");
        let target = r.commit("old.txt", &text("1"), "target");
        r.git(&["mv", "old.txt", "new.txt"]);
        r.git(&["commit", "-q", "-m", "rename"]);
        r.write("new.txt", &text("one"));
        r.git(&["add", "-A"]);
        r.fixup(target).unwrap();
        assert_eq!(r.git(&["show", "HEAD~1:old.txt"]), text("one").trim_end());
        assert_eq!(r.git(&["status", "--porcelain"]), "");
    }

    #[test]
    fn refuses_without_changing_anything() {
        let r = Repo::new("refuse");
        let base = r.commit("a.txt", "a\n", "base");
        let one = r.commit("f.txt", "1\n", "one");
        r.refuses(one, "no staged changes");
        r.commit("f.txt", "2\n", "two");
        r.write("f.txt", "3\n");
        r.git(&["add", "-A"]);
        r.write("a.txt", "mine\n");
        r.refuses(one, "neighbouring lines");
        assert_eq!((r.read("f.txt"), r.read("a.txt")), ("3\n".into(), "mine\n".into()));
        r.git(&["reset", "-q", "--hard"]);

        // Staging the removal of all a commit did.
        let gone = r.commit("gone.txt", "x\n", "gone");
        r.commit("z.txt", "z\n", "z");
        r.git(&["rm", "-q", "gone.txt"]);
        r.refuses(gone, "left empty");
        r.git(&["reset", "-q", "--hard"]);

        // Not in HEAD's history, below a merge, and the merge itself.
        r.git(&["switch", "-q", "-c", "side", &base.to_string()]);
        let side = r.commit("s.txt", "s\n", "side");
        r.git(&["switch", "-q", "-"]);
        r.write("n.txt", "n\n");
        r.git(&["add", "-A"]);
        r.refuses(side, "history");
        r.git(&["commit", "-q", "-m", "n"]);
        r.git(&["merge", "-q", "--no-ff", "--no-edit", "side"]);
        r.write("n.txt", "n2\n");
        r.git(&["add", "-A"]);
        r.refuses(gone, "history");
        r.refuses(r.id("HEAD"), "history");

        // In the middle of another operation.
        r.git(&["reset", "-q", "--hard", "HEAD~1"]);
        r.git(&["merge", "-q", "--no-commit", "--no-ff", "side"]);
        r.refuses(r.id("HEAD"), "in progress");
    }

    /// Applying a stash can leave conflicts without any operation in progress.
    #[test]
    fn refuses_while_there_are_conflicts() {
        let r = Repo::new("conflict");
        let a = r.commit("a.txt", "a\n", "a");
        r.write("a.txt", "stashed\n");
        r.git(&["stash", "push", "-q"]);
        r.commit("a.txt", "b\n", "b");
        let id = r.id("stash@{0}");
        assert!(run_op(&r.dir, &r.env, &Op::StashApply(0, id)).is_err());
        let head = r.id("HEAD");
        let e = r.fixup(a).unwrap_err().message;
        assert!(e.contains("resolve the conflicts"), "{e}");
        assert_eq!(r.id("HEAD"), head);
    }

    #[test]
    fn refuses_text_that_is_not_utf8_and_the_edge_of_a_shallow_clone() {
        let r = Repo::new("special");
        let a = r.commit("a.txt", "a\n", "a");
        r.git(&["-c", "i18n.commitEncoding=ISO-8859-9", "commit", "-q", "--allow-empty", "-m", "b"]);
        r.write("c.txt", "c\n");
        r.git(&["add", "-A"]);
        r.refuses(a, "UTF-8");
        // What a shallow clone looks like: the parent exists on the server only.
        fs::write(r.dir.join(".git/shallow"), format!("{}\n", r.id("HEAD"))).unwrap();
        r.refuses(r.id("HEAD"), "shallow");
    }

    #[test]
    fn keeps_the_history_when_a_parent_cannot_be_read() {
        let r = Repo::new("missing");
        let a = r.commit("a.txt", "a\n", "a").to_string();
        let b = r.commit("b.txt", "b\n", "b");
        r.write("b.txt", "B\n");
        r.git(&["add", "-A"]);
        fs::rename(r.dir.join(".git/objects").join(&a[..2]).join(&a[2..]), r.dir.join(".git/moved")).unwrap();
        assert!(r.fixup(b).is_err());
        assert_eq!(r.id("HEAD"), b);
    }

    #[cfg(unix)]
    #[test]
    fn runs_the_pre_commit_hook_and_signs_like_a_normal_commit() {
        use std::os::unix::fs::PermissionsExt;
        let r = Repo::new("hook");
        let script = |path: &str, text: &str| {
            r.write(path, &format!("#!/bin/sh\n{text}\n"));
            fs::set_permissions(r.dir.join(path), fs::Permissions::from_mode(0o755)).unwrap();
        };
        let a = r.commit("a.txt", "a\n", "a");
        r.commit("b.txt", "b\n", "b");
        r.write("a.txt", "A\n");
        r.git(&["add", "-A"]);
        fs::create_dir_all(r.dir.join(".git/hooks")).unwrap();
        script(".git/hooks/pre-commit", "echo no secrets >&2; exit 1");
        r.refuses(a, "no secrets");

        script(".git/hooks/pre-commit", "exit 0");
        script(".git/fake-gpg", "cat >/dev/null; echo '-----BEGIN PGP SIGNATURE-----'; printf '\\n[GNUPG:] SIG_CREATED \\n' >&2");
        r.git(&["config", "gpg.program", r.dir.join(".git/fake-gpg").to_str().unwrap()]);
        r.git(&["config", "commit.gpgsign", "true"]);
        r.fixup(a).unwrap();
        for rev in ["HEAD", "HEAD~1"] {
            assert!(r.git(&["cat-file", "commit", rev]).contains("gpgsig"), "{rev}");
        }
    }
}
