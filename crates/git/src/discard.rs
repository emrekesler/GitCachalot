//! Discard every uncommitted change at once, optionally keeping it as a stash entry.

use std::collections::HashSet;
use std::path::Path;

use git2::{Repository, RepositoryState};

use crate::cli::{run, GitEnv};
use crate::ops::OpError;

fn error(message: impl Into<String>) -> OpError {
    OpError { message: message.into(), rejected: false }
}

/// Staged, unstaged and untracked changes go; ignored files stay.
/// `backup`: stash message; with `None` the changes are deleted for good.
pub(crate) fn discard_all(workdir: &Path, env: &GitEnv, backup: Option<&str>) -> Result<String, OpError> {
    let repo = Repository::open(workdir).map_err(|e| error(e.message()))?;
    // `reset --hard` would silently abort these.
    let merging = matches!(
        repo.state(),
        RepositoryState::Merge
            | RepositoryState::CherryPick
            | RepositoryState::CherryPickSequence
            | RepositoryState::Revert
            | RepositoryState::RevertSequence
    );
    if merging || repo.index().map_err(|e| error(e.message()))?.has_conflicts() {
        return Err(error("Changes can't be discarded all at once while there are conflicts or a merge, cherry-pick or revert is in progress."));
    }
    let git = |args: &[&str]| -> Result<String, OpError> {
        let mut cmd = env.command(workdir, false);
        cmd.args(args);
        let out = run(cmd, None).map_err(|e| error(format!("Couldn't run git: {e}")))?;
        if out.ok {
            Ok(out.stdout)
        } else {
            Err(error(format!("{}{}", out.stdout, out.stderr).trim()))
        }
    };
    let ignore_case = repo.config().and_then(|c| c.get_bool("core.ignorecase")).unwrap_or(false);
    let head = git(&["ls-tree", "-r", "-z", "--name-only", "HEAD"])?;
    let ignored = git(&["ls-files", "-z", "--others", "--ignored", "--exclude-standard"])?;
    if let Some(path) = ignored_in_the_way(&head, &ignored, ignore_case) {
        return Err(error(format!("Nothing was discarded: an ignored file would be overwritten. Move it away first.\n{path}")));
    }
    match backup {
        Some(message) => git(&["stash", "push", "--include-untracked", "-m", message]),
        None => {
            // Clean first: after the reset, an older .gitignore could expose files that are ignored now.
            git(&["clean", "--force", "-d", "--quiet"])?;
            git(&["reset", "--hard", "--quiet"])
        }
    }
}

/// An ignored, untracked file that restoring HEAD would overwrite (e.g. after `git rm --cached`).
/// Both lists are NUL separated. `ignore_case`: `Config.ini` and `config.ini` are one file (Windows, macOS).
fn ignored_in_the_way<'a>(head: &str, ignored: &'a str, ignore_case: bool) -> Option<&'a str> {
    let key = |s: &str| if ignore_case { s.to_lowercase() } else { s.to_owned() };
    let head = key(head);
    let files: HashSet<&str> = head.split('\0').filter(|p| !p.is_empty()).collect();
    let dirs: HashSet<&str> = files.iter().flat_map(|p| parents(p)).collect();
    ignored
        .split('\0')
        .filter(|p| !p.is_empty())
        // Same path, a folder where HEAD has a file, or a file where HEAD has a folder.
        .find(|p| {
            let p = key(p);
            files.contains(p.as_str()) || dirs.contains(p.as_str()) || parents(&p).any(|d| files.contains(d))
        })
}

fn parents(path: &str) -> impl Iterator<Item = &str> {
    path.match_indices('/').map(|(i, _)| &path[..i])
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
        fn new(name: &str) -> Self {
            let dir = std::env::temp_dir().join(format!("gc-discard-all-{name}-{}", std::process::id()));
            let _ = fs::remove_dir_all(&dir);
            Repository::init(&dir).unwrap().config().unwrap().set_bool("core.autocrlf", false).unwrap();
            let env = GitEnv { identity: Some(("t".into(), "t@example.com".into())), ..GitEnv::default() };
            let f = Fixture { dir, env };
            f.write(".gitignore", "*.log\n");
            f.write("a.txt", "a\n");
            f.write("sub/b.txt", "b\n");
            f.commit();
            f
        }

        fn write(&self, path: &str, text: &str) {
            fs::create_dir_all(self.dir.join(path).parent().unwrap()).unwrap();
            fs::write(self.dir.join(path), text).unwrap();
        }

        fn read(&self, path: &str) -> String {
            fs::read_to_string(self.dir.join(path)).unwrap()
        }

        fn git(&self, args: &[&str]) -> String {
            let mut cmd = self.env.command(&self.dir, false);
            cmd.args(args);
            let out = run(cmd, None).unwrap();
            assert!(out.ok, "{}", out.stderr);
            out.stdout
        }

        fn commit(&self) {
            self.git(&["add", "-A"]);
            self.git(&["commit", "-q", "-m", "c"]);
        }

        fn status(&self) -> String {
            self.git(&["status", "--porcelain", "--untracked-files=all"])
        }

        fn discard(&self, backup: Option<&str>) -> Result<String, OpError> {
            run_op(&self.dir, &self.env, &Op::DiscardAll { backup: backup.map(str::to_owned) })
        }

        /// Staged, unstaged, deleted and untracked changes plus an ignored file.
        fn dirty(&self) {
            self.write("a.txt", "staged\n");
            self.write("added.txt", "added\n");
            self.git(&["add", "-A"]);
            self.write("a.txt", "unstaged\n");
            fs::remove_file(self.dir.join("sub/b.txt")).unwrap();
            self.write("new/dir/u.txt", "untracked\n");
            self.write("keep.log", "ignored\n");
        }

        fn assert_clean(&self) {
            assert_eq!(self.status(), "");
            assert_eq!(self.read("a.txt"), "a\n");
            assert_eq!(self.read("sub/b.txt"), "b\n");
            assert!(!self.dir.join("added.txt").exists());
            assert!(!self.dir.join("new").exists());
            assert_eq!(self.read("keep.log"), "ignored\n");
        }
    }

    impl Drop for Fixture {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.dir);
        }
    }

    #[test]
    fn discards_everything_but_ignored_files() {
        let f = Fixture::new("delete");
        f.dirty();
        f.discard(None).unwrap();
        f.assert_clean();
        assert_eq!(f.git(&["stash", "list"]), "");
    }

    #[test]
    fn backup_stash_brings_the_changes_back() {
        let f = Fixture::new("backup");
        f.dirty();
        f.discard(Some("Discarded changes")).unwrap();
        f.assert_clean();
        let snap = load(&f.dir, 100).unwrap();
        assert_eq!(snap.stashes.len(), 1);
        assert!(snap.stashes[0].message.ends_with("Discarded changes"), "{}", snap.stashes[0].message);

        run_op(&f.dir, &f.env, &Op::StashPop(0, snap.stashes[0].id)).unwrap();
        assert_eq!(f.read("a.txt"), "unstaged\n");
        assert_eq!(f.read("added.txt"), "added\n");
        assert_eq!(f.read("new/dir/u.txt"), "untracked\n");
        assert!(!f.dir.join("sub/b.txt").exists());
    }

    #[test]
    fn a_newly_ignored_file_survives_when_the_rule_is_discarded() {
        for backup in [None, Some("x")] {
            let f = Fixture::new(if backup.is_some() { "rule-stash" } else { "rule-delete" });
            f.write(".gitignore", "*.log\nsecret.env\n");
            f.write("secret.env", "secret\n");
            f.discard(backup).unwrap();
            assert_eq!(f.read(".gitignore"), "*.log\n");
            assert_eq!(f.read("secret.env"), "secret\n");
        }
    }

    #[test]
    fn refuses_to_overwrite_an_ignored_file() {
        let f = Fixture::new("untracked-config");
        f.write("config.ini", "shared\n");
        f.commit();
        f.git(&["rm", "-q", "--cached", "config.ini"]);
        f.write(".gitignore", "*.log\nconfig.ini\n");
        f.write("config.ini", "local\n");
        for backup in [None, Some("x")] {
            let e = f.discard(backup).unwrap_err();
            assert!(e.message.ends_with("\nconfig.ini"), "{}", e.message);
        }
        assert_eq!(f.read("config.ini"), "local\n");
        assert_eq!(f.git(&["stash", "list"]), "");
    }

    #[test]
    fn keeps_an_ignored_file_whose_name_differs_in_letter_case() {
        // A fresh repository for each mode: a discard that goes through also reverts `.gitignore`.
        for (name, backup) in [("case-stash", Some("x")), ("case-delete", None)] {
            let f = Fixture::new(name);
            f.write("config.ini", "shared\n");
            f.commit();
            f.git(&["rm", "-q", "--cached", "config.ini"]);
            fs::remove_file(f.dir.join("config.ini")).unwrap();
            f.write(".gitignore", "*.log\nConfig.ini\n");
            f.write("Config.ini", "local\n");
            // One file on Windows and macOS (refused), two on a case-sensitive disk (nothing in the way).
            let same_file = f.dir.join("config.ini").exists();
            assert_eq!(f.discard(backup).is_err(), same_file);
            assert_eq!(f.read("Config.ini"), "local\n");
        }
    }

    #[test]
    fn refuses_during_a_merge() {
        let f = Fixture::new("merge");
        f.git(&["switch", "-q", "-c", "side"]);
        f.write("a.txt", "side\n");
        f.commit();
        f.git(&["switch", "-q", "-"]);
        f.git(&["merge", "-q", "--no-ff", "--no-commit", "side"]);
        assert!(f.discard(None).is_err());
        assert!(f.discard(Some("x")).is_err());
        assert_eq!(f.read("a.txt"), "side\n");
    }

    #[test]
    fn finds_ignored_files_in_the_way() {
        let head = "a\0dir/b\0";
        assert_eq!(ignored_in_the_way(head, "x\0a\0", false), Some("a"));
        assert_eq!(ignored_in_the_way(head, "a/inside\0", false), Some("a/inside"));
        assert_eq!(ignored_in_the_way(head, "dir\0", false), Some("dir"));
        assert_eq!(ignored_in_the_way(head, "dir/other\0ab\0", true), None);
        assert_eq!(ignored_in_the_way(head, "x\0DIR/B\0", true), Some("DIR/B"));
        assert_eq!(ignored_in_the_way(head, "DIR/B\0", false), None);
    }
}
