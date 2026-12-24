//! Stash of a single file.
//!
//! `git stash push -- <path>` is not used on purpose: it also records the staged changes of every
//! other file in the entry (popping it later can conflict), and names like `a[1]` are matched as
//! globs by its internal steps. So the stash commits are built here, on a temporary index, and
//! contain exactly this file.

use std::fs;
use std::path::Path;

use git2::{Repository, RepositoryState};

use crate::cli::{run, GitEnv};
use crate::ops::OpError;

fn error(message: impl Into<String>) -> OpError {
    OpError { message: message.into(), rejected: false }
}

/// Moves the staged and unstaged changes of `path` to a single stash entry.
/// For a rename the old and the new name go together. The stash is written first, then the file is cleaned up.
pub(crate) fn push_file(workdir: &Path, env: &GitEnv, path: &str, message: Option<&str>) -> Result<String, OpError> {
    let repo = Repository::open(workdir).map_err(|e| error(e.message()))?;
    let merging = matches!(
        repo.state(),
        RepositoryState::Merge
            | RepositoryState::CherryPick
            | RepositoryState::CherryPickSequence
            | RepositoryState::Revert
            | RepositoryState::RevertSequence
    );
    if merging || repo.index().map_err(|e| error(e.message()))?.has_conflicts() {
        return Err(error("A single file can't be stashed while there are conflicts or a merge, cherry-pick or revert is in progress."));
    }
    let tmp = repo.path().join("gc-stash-index");
    let _ = fs::remove_file(&tmp);
    // `index`: work on a temporary index (without touching the real one).
    let git = |index: bool, args: &[&str]| -> Result<String, OpError> {
        let mut cmd = env.command(workdir, false);
        cmd.arg("--literal-pathspecs").args(args);
        if index {
            cmd.env("GIT_INDEX_FILE", &tmp);
        }
        let out = run(cmd, None).map_err(|e| error(format!("Couldn't run git: {e}")))?;
        if out.ok {
            Ok(out.stdout.trim_end_matches(['\r', '\n']).to_owned())
        } else {
            Err(error(format!("{}{}", out.stdout, out.stderr).trim()))
        }
    };
    let head = git(false, &["rev-parse", "--verify", "HEAD"])?;
    let head_tree = git(false, &["rev-parse", "HEAD^{tree}"])?;

    let mut paths = vec![path.to_owned()];
    let renames = git(false, &["diff", "--cached", "--name-status", "-z", "-M", "--diff-filter=R"])?;
    let mut fields = renames.split('\0');
    while let (Some(_), Some(old), Some(new)) = (fields.next(), fields.next(), fields.next()) {
        if old == path {
            paths.push(new.to_owned());
        } else if new == path {
            paths.push(old.to_owned());
        }
    }

    // (path, whether it is in HEAD, index entry "mode,sha")
    let mut files = Vec::new();
    for p in &paths {
        let tree = git(false, &["ls-tree", "-z", "HEAD", "--", p])?;
        let staged = git(false, &["ls-files", "-s", "-z", "--", p])?;
        let entry = staged.split('\0').find_map(|line| {
            let (meta, name) = line.split_once('\t')?;
            let mut meta = meta.split(' ');
            (name == p).then_some((meta.next()?, meta.next()?))
        });
        // Folder and submodule: their content doesn't go into the stash, so cleaning them up would lose data.
        let is_dir = fs::symlink_metadata(workdir.join(p)).is_ok_and(|m| m.is_dir());
        if is_dir || tree.starts_with("160000") || entry.is_some_and(|(mode, _)| mode == "160000") {
            return Err(error("Folders and submodules can't be stashed on their own."));
        }
        files.push((p.as_str(), !tree.is_empty(), entry.map(|(mode, sha)| format!("{mode},{sha}"))));
    }
    let untracked = files.iter().all(|(_, in_head, entry)| !in_head && entry.is_none());

    let branch = git(false, &["symbolic-ref", "--short", "-q", "HEAD"]).unwrap_or_else(|_| "(no branch)".into());
    let message = format!("On {branch}: {}", message.unwrap_or(path));
    let commit = |tree: &str, parents: &[&str], msg: &str| {
        let mut args = vec!["commit-tree", tree, "-m", msg];
        for p in parents {
            args.extend(["-p", p]);
        }
        git(false, &args)
    };
    // Stash format: the parents of w (working directory) = HEAD, i (index) and u (untracked) if there is one.
    let built = (|| {
        if untracked {
            git(true, &["read-tree", "--empty"])?;
            git(true, &["update-index", "--add", "--", path])?;
            let tree = git(true, &["write-tree"])?;
            // Git's own message: `commit_details` recognizes the untracked files by it.
            let u = commit(&tree, &[], &format!("untracked files on {branch}: {path}"))?;
            let i = commit(&head_tree, &[&head], &message)?;
            return commit(&head_tree, &[&head, &i, &u], &message);
        }
        git(true, &["read-tree", "HEAD"])?;
        for (p, _, entry) in &files {
            match entry {
                Some(e) => git(true, &["update-index", "--add", "--cacheinfo", &format!("{e},{p}")])?,
                None => git(true, &["update-index", "--force-remove", "--", p])?,
            };
        }
        let index_tree = git(true, &["write-tree"])?;
        let mut args = vec!["update-index", "--add", "--remove", "--"];
        args.extend(files.iter().map(|f| f.0));
        git(true, &args)?;
        let work_tree = git(true, &["write-tree"])?;
        if index_tree == head_tree && work_tree == head_tree {
            return Err(error("This file has no changes to stash."));
        }
        let i = commit(&index_tree, &[&head], &message)?;
        commit(&work_tree, &[&head, &i], &message)
    })();
    let _ = fs::remove_file(&tmp);
    git(false, &["stash", "store", "-m", &message, &built?])?;

    // The entry is safe; now bring the file back to its state in HEAD. What isn't in HEAD is deleted first (the order
    // matters for a rename that only changes the letter case).
    for (p, _, entry) in files.iter().filter(|f| !f.1) {
        if entry.is_some() {
            git(false, &["rm", "--cached", "--force", "--quiet", "--", p])?;
        }
        let file = workdir.join(p);
        if fs::symlink_metadata(&file).is_ok() {
            fs::remove_file(&file).map_err(|e| error(e.to_string()))?;
            // Folders that became empty go too; `remove_dir` fails on a folder that isn't empty.
            for dir in file.ancestors().skip(1).take_while(|d| *d != workdir) {
                if fs::remove_dir(dir).is_err() {
                    break;
                }
            }
        }
    }
    for (p, ..) in files.iter().filter(|f| f.1) {
        git(false, &["restore", "--source=HEAD", "--staged", "--worktree", "--", p])?;
    }
    Ok(String::new())
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use super::*;
    use crate::{load, run_op, Op};

    struct Fixture {
        dir: PathBuf,
        env: GitEnv,
    }

    impl Fixture {
        /// A repository with `keep.txt`, `other.txt` and `sub/a[1].txt` committed.
        fn new(name: &str) -> Self {
            let dir = std::env::temp_dir().join(format!("gc-stash-file-{name}-{}", std::process::id()));
            let _ = fs::remove_dir_all(&dir);
            Repository::init(&dir).unwrap().config().unwrap().set_bool("core.autocrlf", false).unwrap();
            let env = GitEnv { identity: Some(("t".into(), "t@example.com".into())), ..GitEnv::default() };
            let f = Fixture { dir, env };
            for (p, text) in [("keep.txt", "keep\n"), ("other.txt", "other\n"), ("sub/a[1].txt", "one\n"), ("sub/a1.txt", "glob\n")] {
                f.write(p, text);
            }
            f.op(Op::StageAll);
            f.op(Op::Commit { message: "first".into(), amend: false, all: false });
            f
        }

        fn write(&self, path: &str, text: &str) {
            fs::create_dir_all(self.dir.join(path).parent().unwrap()).unwrap();
            fs::write(self.dir.join(path), text).unwrap();
        }

        fn read(&self, path: &str) -> String {
            fs::read_to_string(self.dir.join(path)).unwrap()
        }

        fn op(&self, op: Op) {
            run_op(&self.dir, &self.env, &op).unwrap();
        }

        fn stash(&self, path: &str) -> Result<String, OpError> {
            push_file(&self.dir, &self.env, path, None)
        }

        fn git(&self, args: &[&str]) -> String {
            let mut cmd = self.env.command(&self.dir, false);
            cmd.args(args);
            let out = run(cmd, None).unwrap();
            assert!(out.ok, "{}", out.stderr);
            out.stdout
        }

        fn status(&self) -> String {
            self.git(&["status", "--porcelain", "--untracked-files=all"])
        }

        fn pop(&self) {
            self.git(&["stash", "pop", "--index"]);
        }
    }

    impl Drop for Fixture {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.dir);
        }
    }

    #[test]
    fn stashes_only_the_chosen_file_with_both_staged_and_unstaged_changes() {
        let f = Fixture::new("modified");
        f.write("sub/a[1].txt", "staged\n");
        f.write("other.txt", "other staged\n");
        f.op(Op::StageAll);
        f.write("sub/a[1].txt", "staged\nunstaged\n");
        f.write("other.txt", "other staged\nother unstaged\n");
        f.write("sub/a1.txt", "glob changed\n");
        let before = f.status();

        f.stash("sub/a[1].txt").unwrap();
        assert_eq!(f.read("sub/a[1].txt"), "one\n");
        assert_eq!(f.status(), before.replace("MM sub/a[1].txt\n", ""));
        assert_eq!(f.git(&["stash", "show", "--name-only", "stash@{0}"]).trim(), "sub/a[1].txt");

        let snap = load(&f.dir, 100).unwrap();
        assert_eq!(snap.stashes.len(), 1);
        assert!(snap.stashes[0].message.ends_with("sub/a[1].txt"), "{}", snap.stashes[0].message);

        // Pop in the app (without --index) also brings it back without touching the other files.
        f.op(Op::StashPop(0, snap.stashes[0].id));
        assert_eq!(f.read("sub/a[1].txt"), "staged\nunstaged\n");
        assert_eq!(f.read("other.txt"), "other staged\nother unstaged\n");
        assert_eq!(f.read("sub/a1.txt"), "glob changed\n");
    }

    #[test]
    fn untracked_and_newly_added_files_are_removed_and_come_back() {
        let f = Fixture::new("new");
        f.write("new/dir/u.txt", "untracked\n");
        f.write("added.txt", "added\n");
        f.git(&["add", "added.txt"]);
        f.write("keep.txt", "changed\n");

        push_file(&f.dir, &f.env, "new/dir/u.txt", Some("later")).unwrap();
        assert!(!f.dir.join("new").exists());
        assert_eq!(f.status(), "A  added.txt\n M keep.txt\n");
        assert!(f.git(&["stash", "list"]).contains(": later"));
        let stash = load(&f.dir, 100).unwrap().stashes[0].id;
        let files = crate::commit_details(&f.dir, stash).unwrap().files;
        assert_eq!(files.iter().map(|c| c.path.as_str()).collect::<Vec<_>>(), ["new/dir/u.txt"]);
        f.pop();
        assert_eq!(f.read("new/dir/u.txt"), "untracked\n");

        f.stash("added.txt").unwrap();
        assert!(!f.dir.join("added.txt").exists());
        assert!(!f.status().contains("added.txt"));
        f.pop();
        assert_eq!(f.read("added.txt"), "added\n");
        assert!(f.status().contains("A  added.txt"));
    }

    #[test]
    fn deletions_and_renames_are_restored() {
        let f = Fixture::new("rename");
        fs::remove_file(f.dir.join("keep.txt")).unwrap();
        f.stash("keep.txt").unwrap();
        assert_eq!(f.read("keep.txt"), "keep\n");
        assert_eq!(f.status(), "");
        f.pop();
        assert!(!f.dir.join("keep.txt").exists());
        f.git(&["restore", "keep.txt"]);

        f.git(&["mv", "other.txt", "moved.txt"]);
        // The app lists a rename under its old name.
        f.stash("other.txt").unwrap();
        assert_eq!(f.status(), "");
        assert_eq!(f.read("other.txt"), "other\n");
        f.pop();
        assert_eq!(f.status(), "R  other.txt -> moved.txt\n");
    }

    #[test]
    fn refuses_without_changes_or_during_a_merge() {
        let f = Fixture::new("refuse");
        assert!(f.stash("keep.txt").is_err());
        assert!(f.stash("missing.txt").is_err());

        f.op(Op::CreateBranch { name: "side".into(), at: "HEAD".into(), checkout: true });
        f.write("keep.txt", "side\n");
        f.op(Op::Commit { message: "side".into(), amend: false, all: true });
        f.git(&["switch", "-"]);
        f.git(&["merge", "--no-ff", "--no-commit", "side"]);
        assert!(f.stash("keep.txt").is_err());
        assert_eq!(f.read("keep.txt"), "side\n");
        assert_eq!(f.git(&["stash", "list"]), "");
    }
}
