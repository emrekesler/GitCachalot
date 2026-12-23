//! Bring one file back to the version it had in a commit. Only the working directory changes;
//! the result shows up in "Unstaged Files".

use std::path::Path;

use git2::Oid;

use crate::cli::GitEnv;
use crate::ops::{git, OpError};

/// `before`: take the version of the first parent instead of the commit's own.
/// Refuses whenever writing the file could destroy something git doesn't have.
pub(crate) fn restore_file(repo: &Path, env: &GitEnv, path: &str, from: Oid, before: bool) -> Result<String, OpError> {
    // `a[1].txt` must mean that file, not a glob.
    let git = |args: &[&str]| git(repo, env, false, &[&["--literal-pathspecs"], args].concat(), &[], None);
    let err = |m: &str| Err(OpError { message: m.into(), rejected: false });
    let is_file_in = |rev: &str| git(&["cat-file", "-t", &format!("{rev}:{path}")]).is_ok_and(|t| t == "blob");

    let mut source = if before { format!("{from}^1") } else { from.to_string() };
    if !is_file_in(&source) {
        // A stash keeps its untracked files in the third parent.
        source = format!("{from}^3");
        if before || !is_file_in(&source) {
            return err("This version of the file doesn't exist (it may be a submodule).");
        }
    }

    // A folder in the file's place, or a file (or link) in a folder's place, would be replaced.
    let kind = |p: &Path| std::fs::symlink_metadata(repo.join(p)).ok().map(|m| m.file_type());
    let target = Path::new(path);
    let folder_blocked = target.ancestors().skip(1).filter(|p| !p.as_os_str().is_empty()).any(|p| kind(p).is_some_and(|k| !k.is_dir()));
    if folder_blocked || kind(target).is_some_and(|k| k.is_dir()) {
        return err("A file and a folder are in each other's way at this path; move it first.");
    }

    let status = || git(&["status", "--porcelain", "--ignored", "--untracked-files=all", "--", path]);
    // `S` = skip-worktree, lowercase = assume-unchanged: `status` hides local edits of those.
    let tracked = git(&["ls-files", "-v", "--", path])?;
    let hidden = tracked.starts_with(|c: char| c == 'S' || c.is_ascii_lowercase());
    if hidden || !status()?.is_empty() {
        return err("The file has uncommitted or ignored content that would be overwritten; commit, stash or discard it first.");
    }

    // On Windows and macOS `Ad.txt` is also `ad.txt`; `status` says nothing about it, so its edits would be lost.
    if tracked.is_empty() && kind(target).is_some() {
        return err("This file now has a name that differs only in upper and lower case, and would be overwritten; nothing changed.");
    }

    git(&["restore", &format!("--source={source}"), "--worktree", "--", path])?;
    if status()?.is_empty() {
        return err("The file already has this content; nothing changed.");
    }
    Ok(String::new())
}

#[cfg(test)]
mod tests {
    use crate::{run_op, GitEnv, Oid, Op};
    use std::path::{Path, PathBuf};

    struct Repo(PathBuf, GitEnv);

    impl Repo {
        fn new(name: &str) -> Self {
            let dir = std::env::temp_dir().join(format!("gc-restore-{name}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&dir);
            git2::Repository::init(&dir).unwrap().config().unwrap().set_bool("core.autocrlf", false).unwrap();
            Repo(dir, GitEnv { identity: Some(("t".into(), "t@example.com".into())), ..GitEnv::default() })
        }
        fn write(&self, file: &str, text: &str) {
            let p = self.0.join(file);
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(p, text).unwrap();
        }
        fn read(&self, file: &str) -> String {
            std::fs::read_to_string(self.0.join(file)).unwrap()
        }
        fn run(&self, op: Op) {
            run_op(&self.0, &self.1, &op).unwrap();
        }
        fn commit(&self) -> Oid {
            self.run(Op::StageAll);
            self.run(Op::Commit { message: "c".into(), amend: false, all: false });
            git2::Repository::open(&self.0).unwrap().head().unwrap().target().unwrap()
        }
        fn restore(&self, path: &str, from: Oid, before: bool) -> Result<(), String> {
            run_op(&self.0, &self.1, &Op::RestoreFile { path: path.into(), from, before }).map(|_| ()).map_err(|e| e.message)
        }
    }

    impl Drop for Repo {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn restores_a_version_without_touching_other_files() {
        let r = Repo::new("versions");
        r.write("d/a[1].txt", "one\n");
        r.write("d/a1.txt", "other\n");
        let first = r.commit();
        r.write("d/a[1].txt", "two\n");
        let second = r.commit();
        r.write("d/a[1].txt", "three\n");
        r.commit();
        // A name with glob characters must not drag `a1.txt` along.
        r.write("d/a1.txt", "local edit\n");

        r.restore("d/a[1].txt", second, false).unwrap();
        assert_eq!(r.read("d/a[1].txt"), "two\n");
        r.write("d/a[1].txt", "three\n");
        r.restore("d/a[1].txt", second, true).unwrap();
        assert_eq!(r.read("d/a[1].txt"), "one\n");
        assert_eq!(r.read("d/a1.txt"), "local edit\n");
        r.write("d/a[1].txt", "three\n");
        // HEAD already has this content.
        assert!(r.restore("d/a1.txt", first, false).is_err());
        assert!(r.restore("d/a[1].txt", first, true).is_err());
    }

    #[test]
    fn brings_back_a_deleted_file() {
        let r = Repo::new("deleted");
        r.write("d/gone.txt", "content\n");
        r.commit();
        std::fs::remove_dir_all(r.0.join("d")).unwrap();
        let removal = r.commit();
        assert!(r.restore("d/gone.txt", removal, false).is_err());
        r.restore("d/gone.txt", removal, true).unwrap();
        assert_eq!(r.read("d/gone.txt"), "content\n");
    }

    #[test]
    fn never_overwrites_local_content() {
        let r = Repo::new("safe");
        r.write("f.txt", "old\n");
        let old = r.commit();
        r.write("f.txt", "new\n");
        r.commit();

        // Unstaged, then staged change.
        r.write("f.txt", "mine\n");
        assert!(r.restore("f.txt", old, false).is_err());
        r.run(Op::StageAll);
        assert!(r.restore("f.txt", old, false).is_err());
        assert_eq!(r.read("f.txt"), "mine\n");
        r.commit();

        // Untracked and ignored files at the path of a file that was removed from git.
        std::fs::remove_file(r.0.join("f.txt")).unwrap();
        r.commit();
        r.write("f.txt", "untracked\n");
        assert!(r.restore("f.txt", old, false).is_err());
        r.write(".git/info/exclude", "f.txt\n");
        assert!(r.restore("f.txt", old, false).is_err());
        assert_eq!(r.read("f.txt"), "untracked\n");

        // A folder took the file's place.
        std::fs::remove_file(r.0.join("f.txt")).unwrap();
        r.write("f.txt/inside", "keep\n");
        assert!(r.restore("f.txt", old, false).is_err());
        assert_eq!(r.read("f.txt/inside"), "keep\n");
    }

    #[test]
    fn keeps_a_file_renamed_only_in_letter_case() {
        let r = Repo::new("case");
        r.write("Ad.txt", "old\n");
        let old = r.commit();
        crate::ops::git(&r.0, &r.1, false, &["mv", "Ad.txt", "ad.txt"], &[], None).unwrap();
        r.commit();
        r.write("ad.txt", "mine\n");
        // Two different files on a case-sensitive disk, the same one on Windows and macOS.
        let same_file = r.0.join("Ad.txt").exists();
        assert_eq!(r.restore("Ad.txt", old, false).is_err(), same_file);
        assert_eq!(r.read("ad.txt"), "mine\n");
    }

    #[test]
    fn keeps_a_file_that_took_a_folders_place() {
        let r = Repo::new("dirfile");
        r.write("x/y.txt", "y\n");
        let old = r.commit();
        std::fs::remove_dir_all(r.0.join("x")).unwrap();
        r.write("x", "now a file\n");
        r.commit();
        assert!(r.restore("x/y.txt", old, false).is_err());
        assert_eq!(r.read("x"), "now a file\n");
    }

    #[test]
    fn restores_an_untracked_file_from_a_stash() {
        let r = Repo::new("stash");
        r.write("base", "b\n");
        r.commit();
        r.write("new.txt", "stashed\n");
        r.run(Op::StashPush(None));
        let repo = git2::Repository::open(&r.0).unwrap();
        let stash = repo.revparse_single("stash@{0}").unwrap().id();
        assert!(!Path::new(&r.0.join("new.txt")).exists());
        r.restore("new.txt", stash, false).unwrap();
        assert_eq!(r.read("new.txt"), "stashed\n");
    }
}
