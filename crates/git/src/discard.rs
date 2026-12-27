//! Discard every uncommitted change at once, optionally keeping it as a stash entry.

use std::collections::{HashMap, HashSet};
use std::path::Path;

use git2::{Repository, RepositoryState};

use crate::cli::{run, GitEnv};
use crate::ops::{chunks, git_on_files, OpError};

fn error(message: impl Into<String>) -> OpError {
    OpError { message: message.into(), rejected: false }
}

/// Runs git and returns only its stdout, untouched.
pub(crate) fn stdout(workdir: &Path, env: &GitEnv, args: &[&str]) -> Result<String, OpError> {
    let mut cmd = env.command(workdir, false);
    cmd.args(args);
    let out = run(cmd, None).map_err(|e| error(format!("Couldn't run git: {e}")))?;
    if out.ok {
        Ok(out.stdout)
    } else {
        Err(error(format!("{}{}", out.stdout, out.stderr).trim()))
    }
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
    let git = |args: &[&str]| stdout(workdir, env, args);
    let ignore_case = repo.config().and_then(|c| c.get_bool("core.ignorecase")).unwrap_or(false);
    let tree = git(&["ls-tree", "-r", "-z", "HEAD"])?;
    // `<mode> <type> <id>\t<path>`
    let committed: HashMap<&str, &str> = tree.split('\0').filter_map(|e| e.split_once('\t')).filter_map(|(info, path)| Some((path, info.rsplit(' ').next()?))).collect();
    let ignored = git(&["ls-files", "-z", "--others", "--ignored", "--exclude-standard"])?;
    let same = unchanged(workdir, env, &committed, &ignored)?;
    let others: Vec<&str> = ignored.split('\0').filter(|p| !same.contains(*p)).collect();
    let head: Vec<&str> = committed.keys().copied().collect();
    if let Some(path) = ignored_in_the_way(&head.join("\0"), &others.join("\0"), ignore_case) {
        return Err(error(format!("Nothing was discarded: this ignored file differs from its committed version, which would replace it. Unstage it to discard its changes too, or move it away first.\n{path}")));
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

/// The ignored files that are on disk just as they were committed, e.g. right after git stopped tracking them. Git
/// compares them, so that converted line endings don't count.
fn unchanged(workdir: &Path, env: &GitEnv, committed: &HashMap<&str, &str>, ignored: &str) -> Result<HashSet<String>, OpError> {
    let paths: Vec<String> = ignored.split('\0').filter(|p| committed.contains_key(p)).map(str::to_owned).collect();
    let mut same = HashSet::new();
    for part in chunks(&paths) {
        let args: Vec<&str> = ["hash-object", "--"].into_iter().chain(part.iter().map(String::as_str)).collect();
        let ids = stdout(workdir, env, &args)?;
        same.extend(part.iter().zip(ids.lines()).filter(|(p, id)| committed.get(p.as_str()) == Some(id)).map(|(p, _)| p.clone()));
    }
    Ok(same)
}

/// Discards the unstaged changes of exactly these files: `untracked` ones are deleted, `tracked` ones go back to
/// their staged version. Staged changes and every other file stay as they are.
pub(crate) fn discard_files(workdir: &Path, env: &GitEnv, tracked: &[String], untracked: &[String]) -> Result<String, OpError> {
    let repo = Repository::open(workdir).map_err(|e| error(e.message()))?;
    let ignore_case = repo.config().and_then(|c| c.get_bool("core.ignorecase")).unwrap_or(false);
    if !tracked.is_empty() {
        // Git replaces whatever took a deleted file's place, even a folder with ignored files in it.
        let others = stdout(workdir, env, &["ls-files", "-z", "--others"])?;
        let deleted: HashSet<&str> = untracked.iter().map(String::as_str).collect();
        let others: Vec<&str> = others.split('\0').filter(|p| !deleted.contains(p)).collect();
        if let Some(path) = ignored_in_the_way(&tracked.join("\0"), &others.join("\0"), ignore_case) {
            return Err(error(format!("Nothing was discarded: a file outside this selection would be overwritten. Move it away first.\n{path}")));
        }
    }
    // Untracked files first: they can be in the way of a tracked one.
    git_on_files(workdir, env, &["clean", "--force", "--quiet"], untracked)?;
    // Git skips a file that was staged or ignored while the dialog was open; going on could overwrite it.
    if let Some(path) = untracked.iter().find(|p| workdir.join(p).symlink_metadata().is_ok()) {
        return Err(error(format!("Stopped: a file is no longer untracked and was not deleted. Check the list and try again.\n{path}")));
    }
    for path in untracked {
        // Folders that are empty now go too, as with `git clean -d`; `remove_dir` refuses the others.
        for dir in Path::new(path).ancestors().skip(1).filter(|d| !d.as_os_str().is_empty()) {
            if std::fs::remove_dir(workdir.join(dir)).is_err() {
                break;
            }
        }
    }
    git_on_files(workdir, env, &["restore", "--worktree"], tracked)
}

/// An ignored or untracked file that writing the files in `head` would overwrite (e.g. after `git rm --cached`).
/// Both lists are NUL separated. `ignore_case`: `Config.ini` and `config.ini` are one file (Windows, macOS).
pub(crate) fn ignored_in_the_way<'a>(head: &str, ignored: &'a str, ignore_case: bool) -> Option<&'a str> {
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

    /// After "Stop tracking", before the commit: the file is only ignored, nobody has changed it.
    #[test]
    fn brings_back_a_file_git_just_stopped_tracking() {
        for (name, backup) in [("untrack-stash", Some("x")), ("untrack-delete", None)] {
            let f = Fixture::new(name);
            // As on Windows: LF in the commit, CRLF on disk.
            f.git(&["config", "core.autocrlf", "true"]);
            f.write("şablon klasörü/çalışma notu.txt", "1\r\n");
            f.write("bin/a.dll", "a\0");
            f.commit();
            f.git(&["rm", "-r", "-q", "--cached", "bin", "şablon klasörü"]);
            f.write(".gitignore", "*.log\nbin/\nşablon klasörü/\n");
            f.git(&["add", ".gitignore"]);
            f.write("keep.log", "ignored\n");
            f.discard(backup).unwrap();
            assert_eq!(f.status(), "");
            assert_eq!(f.git(&["ls-files", "bin"]), "bin/a.dll\n");
            assert_eq!((f.read("şablon klasörü/çalışma notu.txt"), f.read("keep.log")), ("1\r\n".into(), "ignored\n".into()));

            // Changed since: refused, until it is unstaged, as the message says.
            f.git(&["rm", "-r", "-q", "--cached", "bin"]);
            f.write(".gitignore", "*.log\nbin/\n");
            f.write("bin/a.dll", "b\0");
            assert!(f.discard(backup).unwrap_err().message.ends_with("\nbin/a.dll"));
            assert_eq!(f.read("bin/a.dll"), "b\0");
            run_op(&f.dir, &f.env, &Op::UnstageAll).unwrap();
            f.discard(backup).unwrap();
            assert_eq!((f.status(), f.read("bin/a.dll")), (String::new(), "a\0".into()));
        }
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

    fn discard_files(f: &Fixture, tracked: &[&str], untracked: &[&str]) -> Result<String, OpError> {
        let list = |l: &[&str]| l.iter().map(|s| s.to_string()).collect();
        run_op(&f.dir, &f.env, &Op::DiscardFiles { tracked: list(tracked), untracked: list(untracked) })
    }

    #[test]
    fn discards_only_the_given_files() {
        let f = Fixture::new("files");
        f.write("sub/[b].txt", "b\n");
        f.commit();
        f.write("sub/b.txt", "staged\n");
        f.git(&["add", "sub/b.txt"]);
        for path in ["a.txt", "sub/b.txt", "sub/[b].txt", "sub/other.txt", "sub/ğ new/[n].txt", "sub/ğ new/n.txt", "sub/x.log", "sub/empty/e.txt"] {
            f.write(path, "mine\n");
        }
        fs::remove_file(f.dir.join("a.txt")).unwrap();

        discard_files(&f, &["sub/[b].txt"], &["sub/ğ new/[n].txt", "sub/empty/e.txt"]).unwrap();
        assert_eq!(f.read("sub/[b].txt"), "b\n");
        assert!(!f.dir.join("sub/ğ new/[n].txt").exists());
        assert!(!f.dir.join("sub/empty").exists());
        assert!(!f.dir.join("a.txt").exists());
        for path in ["sub/b.txt", "sub/other.txt", "sub/ğ new/n.txt", "sub/x.log"] {
            assert_eq!(f.read(path), "mine\n", "{path}");
        }

        // Staged changes stay.
        discard_files(&f, &["sub/b.txt", "a.txt"], &[]).unwrap();
        assert_eq!((f.read("sub/b.txt"), f.read("a.txt")), ("staged\n".into(), "a\n".into()));
        // Nothing given, nothing touched.
        discard_files(&f, &[], &[]).unwrap();
        assert_eq!(f.read("sub/other.txt"), "mine\n");
        let _ = fs::remove_dir_all(&f.dir);
    }

    #[test]
    fn discarding_files_never_overwrites_a_file_outside_the_list() {
        let f = Fixture::new("files-way");
        // A folder took a tracked file's place; the ignored file in it isn't in the list.
        fs::remove_file(f.dir.join("sub/b.txt")).unwrap();
        f.write("sub/b.txt/keep.log", "local\n");
        f.write("sub/b.txt/new", "new\n");
        let error = discard_files(&f, &["sub/b.txt"], &["sub/b.txt/new"]).unwrap_err();
        assert!(error.message.ends_with("\nsub/b.txt/keep.log"), "{}", error.message);
        // The same for a single file.
        assert!(run_op(&f.dir, &f.env, &Op::Discard { path: "sub/b.txt".into(), untracked: false }).is_err());
        assert_eq!((f.read("sub/b.txt/keep.log"), f.read("sub/b.txt/new")), ("local\n".into(), "new\n".into()));
        // Without it the folder only holds files the user chose.
        fs::remove_file(f.dir.join("sub/b.txt/keep.log")).unwrap();
        discard_files(&f, &["sub/b.txt"], &["sub/b.txt/new"]).unwrap();
        assert_eq!(f.read("sub/b.txt"), "b\n");

        // A file took the folder's place.
        fs::remove_dir_all(f.dir.join("sub")).unwrap();
        f.write("sub", "local\n");
        assert!(discard_files(&f, &["sub/b.txt"], &[]).is_err());
        assert_eq!(f.read("sub"), "local\n");
        let _ = fs::remove_dir_all(&f.dir);
    }

    #[test]
    fn stops_when_an_untracked_file_was_ignored_meanwhile() {
        let f = Fixture::new("files-ignored");
        fs::remove_file(f.dir.join("a.txt")).unwrap();
        f.write("a.txt/new.log", "local\n");
        assert!(discard_files(&f, &["a.txt"], &["a.txt/new.log"]).is_err());
        assert_eq!(f.read("a.txt/new.log"), "local\n");
        let _ = fs::remove_dir_all(&f.dir);
    }

    #[test]
    fn handles_more_files_than_fit_on_a_command_line() {
        let f = Fixture::new("files-many");
        let name = |i: usize| format!("many/{}-{i}.txt", "long".repeat(30));
        let paths: Vec<String> = (0..400).map(name).collect();
        for p in &paths {
            f.write(p, "x\n");
        }
        let counts = || {
            let s = load(&f.dir, 10).unwrap();
            (s.unstaged.len(), s.staged.len())
        };
        let op = |op: Op| run_op(&f.dir, &f.env, &op).unwrap();
        op(Op::Stage(paths.clone()));
        assert_eq!(counts(), (0, 400));
        op(Op::Unstage(paths.clone()));
        assert_eq!(counts(), (400, 0));
        op(Op::DiscardFiles { tracked: Vec::new(), untracked: paths });
        assert_eq!(counts(), (0, 0));
        let _ = fs::remove_dir_all(&f.dir);
    }

    #[test]
    fn unstages_before_the_first_commit() {
        let dir = std::env::temp_dir().join(format!("gc-unstage-unborn-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        Repository::init(&dir).unwrap();
        fs::write(dir.join("a.txt"), "a\n").unwrap();
        let env = GitEnv::default();
        run_op(&dir, &env, &Op::StageAll).unwrap();
        run_op(&dir, &env, &Op::Unstage(vec!["a.txt".into()])).unwrap();
        let s = load(&dir, 10).unwrap();
        assert_eq!((s.unstaged.len(), s.staged.len()), (1, 0));
        let _ = fs::remove_dir_all(&dir);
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
