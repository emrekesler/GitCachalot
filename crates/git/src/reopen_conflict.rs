//! Bring back conflicts that were already resolved, for example after taking the wrong side, without starting the
//! whole merge or rebase again. When a file is staged as resolved, git keeps its versions in the index.

use std::collections::BTreeMap;
use std::path::Path;

use git2::{Index, IndexEntry, Oid, Repository, RepositoryState};

use crate::cli::{run_raw, GitEnv};
use crate::ops::{git, OpError};

/// Mode (as git prints it) and content of one version of a file.
pub type Version = (String, Oid);

/// A file whose conflict was resolved in the operation in progress. At least one side has the file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResolvedConflict {
    pub path: String,
    pub base: Option<Version>,
    pub ours: Option<Version>,
    pub theirs: Option<Version>,
}

/// The conflicts that can be brought back, by path. Symbolic links and submodules aren't listed.
pub(crate) fn resolved_conflicts(repo: &Repository) -> Result<Vec<ResolvedConflict>, String> {
    // Git keeps the versions even after the commit. MERGE_MSG is there from the conflict until its commit, in a merge
    // as well as in each step of a rebase or cherry-pick.
    let Some(workdir) = repo.workdir().filter(|_| repo.state() != RepositoryState::Clean && repo.path().join("MERGE_MSG").exists()) else {
        return Ok(Vec::new());
    };
    let out = run_raw(
        {
            let mut cmd = GitEnv::default().command(workdir, false);
            cmd.args(["ls-files", "--resolve-undo", "-z"]);
            cmd
        },
        None,
    )
    .map_err(|e| format!("Couldn't run git: {e}"))?;
    if !out.status.success() {
        return Err(String::from_utf8_lossy(&out.stderr).trim().to_owned());
    }
    let index = repo.index().map_err(|e| e.message().to_owned())?;
    let mut found: BTreeMap<&str, [Option<Version>; 3]> = BTreeMap::new();
    for entry in out.stdout.split(|b| *b == 0) {
        // `mode id stage\tpath`; a path that isn't UTF-8 couldn't be named to git again.
        let Some((meta, path)) = std::str::from_utf8(entry).ok().and_then(|e| e.split_once('\t')) else { continue };
        let mut meta = meta.split(' ');
        if let (Some(mode), Some(Ok(id)), Some(Ok(stage @ 1..=3))) = (meta.next(), meta.next().map(Oid::from_str), meta.next().map(str::parse::<usize>)) {
            found.entry(path).or_default()[stage - 1] = Some((mode.to_owned(), id));
        }
    }
    let regular = |side: &Option<Version>| side.as_ref().is_none_or(|(mode, _)| mode.starts_with("100"));
    let conflicted = |path: &str| (1..=3).any(|stage| entry(&index, path, stage).is_some());
    Ok(found
        .into_iter()
        .filter(|(path, [_, ours, theirs])| (ours.is_some() || theirs.is_some()) && regular(ours) && regular(theirs) && !conflicted(path))
        .map(|(path, [base, ours, theirs])| ResolvedConflict { path: path.to_owned(), base, ours, theirs })
        .collect())
}

/// Puts the files back into conflict, with git's markers. What they hold now is lost.
pub(crate) fn reopen_conflicts(workdir: &Path, env: &GitEnv, files: &[ResolvedConflict]) -> Result<String, OpError> {
    let err = |message: String| OpError { message, rejected: false };
    let lib = |e: git2::Error| err(e.message().into());
    let repo = Repository::open(workdir).map_err(lib)?;
    let index = repo.index().map_err(lib)?;
    let now = resolved_conflicts(&repo).map_err(err)?;
    if files.iter().any(|f| !now.contains(f)) {
        return Err(err("Nothing was changed: a conflict you chose is no longer resolved, or the operation has moved on.".into()));
    }
    for f in files {
        // Git would delete a folder in the file's place with everything in it. On Windows and macOS a file at a path
        // git doesn't track can also be another one, whose name differs only in upper and lower case.
        let kind = |p: &Path| std::fs::symlink_metadata(workdir.join(p)).ok().map(|m| m.file_type());
        let target = Path::new(&f.path);
        let folder_blocked = target.ancestors().skip(1).filter(|p| !p.as_os_str().is_empty()).any(|p| kind(p).is_some_and(|k| !k.is_dir()) || index.get_path(p, 0).is_some());
        let blocked = match kind(target) {
            Some(k) => k.is_dir() || entry(&index, &f.path, 0).is_none(),
            None => false,
        };
        if folder_blocked || blocked || index.find_prefix(format!("{}/", f.path)).is_ok() {
            return Err(err(format!("Nothing was changed: something else is in this file's place now. Move it away first.\n{}", f.path)));
        }
    }
    for f in files {
        let staged = entry(&index, &f.path, 0).map(|e| (format!("{:o}", e.mode), e.id));
        let file = workdir.join(&f.path);
        let content = || std::fs::read(&file).ok();
        let before = content();
        let permissions = std::fs::metadata(&file).ok().map(|m| m.permissions());
        set_index(workdir, env, &f.path, [None, f.base.as_ref(), f.ours.as_ref(), f.theirs.as_ref()])?;
        let side = match (&f.ours, &f.theirs) {
            (Some(_), Some(_)) => "--merge",
            (Some(_), None) => "--ours",
            _ => "--theirs",
        };
        if let Err(e) = git(workdir, env, false, &["--literal-pathspecs", "checkout", side, "--", &f.path], &[], None) {
            // Git deletes the old file before it writes the new one, so a failure can leave none.
            if let (Some(old), Err(_)) = (&before, std::fs::symlink_metadata(&file)) {
                std::fs::write(&file, old).map_err(|e| err(format!("Couldn't write the file.\n{}\n{e}", f.path)))?;
                if let Some(permissions) = permissions {
                    let _ = std::fs::set_permissions(&file, permissions);
                }
            }
            // As it was, so it is still resolved. If it was written (a hook failed after that), the conflict stays.
            if content() == before {
                set_index(workdir, env, &f.path, [staged.as_ref(), None, None, None])?;
            }
            return Err(err(format!("{}\n{}", f.path, e.message)));
        }
    }
    Ok(String::new())
}

/// With `core.ignorecase`, libgit2 also finds a name that differs in upper and lower case; that is another file.
fn entry(index: &Index, path: &str, stage: i32) -> Option<IndexEntry> {
    index.get_path(Path::new(path), stage).filter(|e| e.path == path.as_bytes())
}

/// Replaces everything the index has for the path, in one step; the position in `stages` is the stage.
fn set_index(workdir: &Path, env: &GitEnv, path: &str, stages: [Option<&Version>; 4]) -> Result<(), OpError> {
    let mut input = format!("0 {}\t{path}\0", Oid::ZERO_SHA1);
    for (stage, version) in stages.iter().enumerate() {
        if let Some((mode, id)) = version {
            input += &format!("{mode} {id} {stage}\t{path}\0");
        }
    }
    git(workdir, env, false, &["update-index", "-z", "--index-info"], &[], Some(input.as_bytes())).map(|_| ())
}

#[cfg(test)]
mod tests {
    use super::{resolved_conflicts, ResolvedConflict};
    use crate::{load, run_op, GitEnv, Op};
    use std::path::PathBuf;

    struct Repo(PathBuf, GitEnv);

    impl Repo {
        /// `main` and `other` changed these files in different ways; `None`: deleted there. Each had `base`.
        fn new(name: &str, files: &[(&str, Option<&str>, Option<&str>)]) -> Self {
            let dir = std::env::temp_dir().join(format!("gc-reopen-{name}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&dir);
            std::fs::create_dir_all(&dir).unwrap();
            let r = Repo(dir, GitEnv { identity: Some(("t".into(), "t@example.com".into())), ..GitEnv::default() });
            r.git(&["init", "-q", "-b", "main"]);
            for (key, value) in [("user.name", "t"), ("user.email", "t@example.com"), ("core.autocrlf", "false"), ("commit.gpgsign", "false"), ("merge.conflictStyle", "merge")] {
                r.git(&["config", key, value]);
            }
            let commit = |pick: &dyn Fn(usize) -> Option<String>, message: &str| {
                for (i, f) in files.iter().enumerate() {
                    match pick(i) {
                        Some(text) => r.write(f.0, &text),
                        None => std::fs::remove_file(r.0.join(f.0)).unwrap(),
                    }
                }
                r.git(&["add", "-A"]);
                r.git(&["commit", "-q", "-m", message]);
            };
            commit(&|_| Some("base\n".into()), "base");
            r.git(&["switch", "-qc", "other"]);
            commit(&|i| files[i].2.map(str::to_owned), "theirs");
            r.git(&["switch", "-q", "main"]);
            commit(&|i| files[i].1.map(str::to_owned), "ours");
            r
        }
        fn write(&self, file: &str, text: &str) {
            let p = self.0.join(file);
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(p, text).unwrap();
        }
        fn read(&self, file: &str) -> String {
            std::fs::read_to_string(self.0.join(file)).unwrap()
        }
        fn try_git(&self, args: &[&str]) -> Result<String, String> {
            let out = std::process::Command::new("git").current_dir(&self.0).env("GIT_EDITOR", "true").args(args).output().unwrap();
            let text = |b: &[u8]| String::from_utf8_lossy(b).trim_end().to_owned();
            if out.status.success() { Ok(text(&out.stdout)) } else { Err(text(&out.stderr)) }
        }
        fn git(&self, args: &[&str]) -> String {
            self.try_git(args).unwrap_or_else(|e| panic!("git {args:?}: {e}"))
        }
        fn op(&self, op: Op) -> Result<(), String> {
            run_op(&self.0, &self.1, &op).map(|_| ()).map_err(|e| e.message)
        }
        fn resolved(&self) -> Vec<ResolvedConflict> {
            let listed = resolved_conflicts(&git2::Repository::open(&self.0).unwrap()).unwrap();
            assert_eq!(load(&self.0, 10).unwrap().resolved, listed);
            listed
        }
        fn paths(&self) -> Vec<String> {
            self.resolved().into_iter().map(|f| f.path).collect()
        }
        fn index(&self) -> String {
            self.git(&["ls-files", "-s"])
        }
    }

    impl Drop for Repo {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn brings_back_every_kind_of_conflict_exactly_as_it_was() {
        let r = Repo::new(
            "kinds",
            &[("d/ş [1].txt", Some("ours\n"), Some("theirs\n")), ("d/ş 1.txt", Some("same\n"), Some("same\n")), ("gone-here", None, Some("theirs\n")), ("gone-there", Some("ours\n"), None), ("crlf", Some("a\r\nours\r\n"), Some("a\r\ntheirs\r\n"))],
        );
        r.try_git(&["merge", "other"]).unwrap_err();
        assert!(r.resolved().is_empty(), "nothing is resolved yet");
        let (index, status) = (r.index(), r.git(&["status", "--porcelain"]));
        assert_eq!(status.lines().count(), 4);
        // One is taken from a side, one deleted, one kept and one edited by hand.
        r.op(Op::TakeSide { path: "d/ş [1].txt".into(), ours: true }).unwrap();
        r.git(&["rm", "-q", "gone-there"]);
        r.op(Op::Stage(vec!["gone-here".into()])).unwrap();
        r.write("crlf", "by hand\n");
        r.op(Op::Stage(vec!["crlf".into()])).unwrap();
        r.write("crlf", "changed after staging\n");
        assert_eq!(r.paths(), ["crlf", "d/ş [1].txt", "gone-here", "gone-there"]);

        r.op(Op::ReopenConflicts(r.resolved())).unwrap();
        assert_eq!((r.index(), r.git(&["status", "--porcelain"])), (index, status));
        assert_eq!(r.read("d/ş [1].txt"), "<<<<<<< ours\nours\n=======\ntheirs\n>>>>>>> theirs\n");
        assert_eq!((r.read("gone-here"), r.read("gone-there")), ("theirs\n".into(), "ours\n".into()));
        assert!(r.read("crlf").contains("a\r\n") && r.read("crlf").contains("theirs\r\n"));
        assert!(r.resolved().is_empty());

        // It can be resolved, and brought back, again; the others stay in conflict.
        r.op(Op::TakeSide { path: "d/ş [1].txt".into(), ours: false }).unwrap();
        assert_eq!(r.paths(), ["d/ş [1].txt"]);
        r.op(Op::ReopenConflicts(r.resolved())).unwrap();
        assert_eq!(load(&r.0, 10).unwrap().conflicts(), 4);
    }

    #[test]
    fn a_committed_or_aborted_conflict_is_over() {
        let r = Repo::new("over", &[("a", Some("ours\n"), Some("theirs\n"))]);
        r.try_git(&["merge", "other"]).unwrap_err();
        r.op(Op::Stage(vec!["a".into()])).unwrap();
        let old = r.resolved();
        assert_eq!(old.len(), 1);
        r.git(&["merge", "--abort"]);
        r.write("a", "new work\n");
        assert!(r.resolved().is_empty());
        assert!(r.op(Op::ReopenConflicts(old.clone())).unwrap_err().contains("the operation has moved on"));
        assert_eq!(r.read("a"), "new work\n", "without the check git would take the file from the index");
        r.git(&["checkout", "-q", "a"]);

        r.try_git(&["merge", "other"]).unwrap_err();
        r.git(&["add", "a"]);
        r.git(&["commit", "-q", "-m", "merged"]);
        assert!(!r.git(&["ls-files", "--resolve-undo"]).is_empty(), "git still has it");
        assert!(r.resolved().is_empty());
        assert!(r.op(Op::ReopenConflicts(old)).is_err());
        assert_eq!(r.git(&["status", "--porcelain"]), "");
    }

    #[test]
    fn a_rebase_offers_only_the_conflicts_of_its_current_step() {
        let r = Repo::new("rebase", &[("a", Some("ours\n"), Some("theirs\n")), ("b", Some("ours\n"), Some("theirs\n"))]);
        r.write("a", "ours again\n");
        r.git(&["commit", "-qam", "second"]);
        r.try_git(&["rebase", "other"]).unwrap_err();
        for f in ["a", "b"] {
            r.write(f, "mixed\n");
        }
        r.git(&["add", "-A"]);
        assert_eq!(r.paths(), ["a", "b"]);
        // Committed by hand: the step is done, but the rebase goes on.
        r.git(&["commit", "-q", "-m", "first"]);
        assert!(r.resolved().is_empty());
        r.try_git(&["rebase", "--continue"]).unwrap_err();
        r.op(Op::TakeSide { path: "a".into(), ours: true }).unwrap();
        assert_eq!(r.paths(), ["a"]);
        r.op(Op::ReopenConflicts(r.resolved())).unwrap();
        r.op(Op::TakeSide { path: "a".into(), ours: false }).unwrap();
        r.git(&["rebase", "--continue"]);
        assert_eq!((r.read("a"), r.read("b")), ("ours again\n".into(), "mixed\n".into()));
    }

    #[test]
    fn works_in_a_linked_worktree_during_a_cherry_pick() {
        let r = Repo::new("worktree", &[("a", Some("ours\n"), Some("theirs\n"))]);
        let dir = r.0.with_extension("linked");
        let _ = std::fs::remove_dir_all(&dir);
        r.git(&["worktree", "add", "-q", "-b", "linked", dir.to_str().unwrap()]);
        let linked = Repo(dir, r.1.clone());
        linked.try_git(&["cherry-pick", "other"]).unwrap_err();
        linked.op(Op::Stage(vec!["a".into()])).unwrap();
        assert!(r.resolved().is_empty(), "the other folder has nothing to do with it");
        linked.op(Op::ReopenConflicts(linked.resolved())).unwrap();
        assert_eq!(linked.git(&["status", "--porcelain"]), "UU a");
    }

    #[test]
    fn never_overwrites_something_else_in_the_files_place() {
        let r = Repo::new("blocked", &[("a", Some("ours\n"), Some("theirs\n")), ("d/b", Some("ours\n"), Some("theirs\n")), ("c", Some("ours\n"), Some("theirs\n"))]);
        r.try_git(&["merge", "other"]).unwrap_err();
        r.git(&["add", "c"]);
        r.git(&["rm", "-q", "a", "d/b"]);
        let refused = |what: &str| {
            let index = r.index();
            assert!(r.op(Op::ReopenConflicts(r.resolved())).unwrap_err().contains("in this file's place"), "{what}");
            assert_eq!(r.index(), index, "{what}");
        };
        r.write("a/notes", "mine\n");
        refused("a folder");
        r.git(&["add", "a/notes"]);
        std::fs::remove_dir_all(r.0.join("a")).unwrap();
        refused("a folder only in the index");
        r.git(&["checkout", "--", "a/notes"]);
        assert_eq!(r.read("a/notes"), "mine\n");
        r.git(&["rm", "-qrf", "a"]);

        r.write("a", "a new file of mine\n");
        refused("an untracked file");
        assert_eq!(r.read("a"), "a new file of mine\n");
        std::fs::remove_file(r.0.join("a")).unwrap();

        r.write("d", "a file where the folder was\n");
        refused("a file in the folder's place");
        assert_eq!(r.read("d"), "a file where the folder was\n");
        std::fs::remove_file(r.0.join("d")).unwrap();
        r.op(Op::ReopenConflicts(r.resolved())).unwrap();
        assert_eq!(load(&r.0, 10).unwrap().conflicts(), 3);
    }

    #[test]
    fn a_file_renamed_only_in_case_is_not_overwritten() {
        let r = Repo::new("case", &[("Ad.txt", Some("ours\n"), Some("theirs\n"))]);
        r.git(&["config", "core.ignorecase", "true"]);
        r.try_git(&["merge", "other"]).unwrap_err();
        r.git(&["rm", "-q", "--cached", "Ad.txt"]);
        std::fs::remove_file(r.0.join("Ad.txt")).unwrap();
        r.write("ad.txt", "renamed\n");
        r.git(&["add", "ad.txt"]);
        // On Windows and macOS this is the same file; elsewhere it stands in for it.
        r.write("Ad.txt", "renamed\n");
        assert!(r.op(Op::ReopenConflicts(r.resolved())).unwrap_err().contains("in this file's place"));
        assert_eq!((r.read("Ad.txt"), r.read("ad.txt")), ("renamed\n".into(), "renamed\n".into()));
    }

    #[test]
    fn a_file_that_cannot_be_written_stays_resolved() {
        let r = Repo::new("failed", &[("a", Some("ours\n"), Some("theirs\n"))]);
        r.try_git(&["merge", "other"]).unwrap_err();
        r.write("a", "by hand\n");
        r.git(&["add", "a"]);
        std::fs::write(r.0.join(".git/info/attributes"), "a filter=broken\n").unwrap();
        r.git(&["config", "filter.broken.smudge", "false"]);
        r.git(&["config", "filter.broken.required", "true"]);
        let index = r.index();
        assert!(r.op(Op::ReopenConflicts(r.resolved())).unwrap_err().starts_with("a\n"));
        assert_eq!((r.index(), r.read("a")), (index, "by hand\n".into()));
        assert_eq!(r.paths(), ["a"], "it can be tried again");
    }
}
