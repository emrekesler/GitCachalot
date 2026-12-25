//! What a merge would do, without doing it: which files would conflict and which would change. Git itself
//! runs the merge in memory (`git merge-tree`), so the answer is the one `git merge` would give.

use std::collections::BTreeMap;
use std::path::Path;

use git2::{Delta, ErrorCode, Oid, Repository};

use crate::cli::{run, GitEnv};
use crate::snapshot::{Change, FileChange};

/// Why a file would conflict. "Ours" is the branch that receives the merge.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ConflictKind {
    BothChanged,
    BothAdded,
    DeletedByUs,
    DeletedByThem,
    /// Renamed differently on each side, or a file where the other side has a folder.
    Moved,
}

#[derive(Debug, Clone)]
pub enum MergePreview {
    /// Every commit is already there.
    UpToDate,
    /// No common commit; git refuses to merge these.
    Unrelated,
    Trial(MergeTrial),
}

#[derive(Debug, Clone)]
pub struct MergeTrial {
    /// Commits the merge would bring in.
    pub commits: usize,
    /// Git can't finish the merge alone. Decides, not the list below.
    pub conflicts: bool,
    pub conflicted: Vec<(String, ConflictKind)>,
    /// Files the merge would write or delete, sorted.
    pub touched: Vec<String>,
    /// Ignored files on disk that the merge adds: git writes over them without asking.
    pub overwritten: Vec<String>,
    /// `merge.autoStash`: git sets changes in tracked files aside by itself.
    autostash: bool,
}

impl MergeTrial {
    /// Uncommitted changes that make git refuse to start this merge.
    pub fn in_the_way<'a>(&self, staged: &'a [FileChange], unstaged: &'a [FileChange]) -> Vec<&'a str> {
        // Anything staged is in the way, even in files the merge leaves alone.
        let staged = staged.iter().filter(|_| !self.autostash);
        let unstaged = unstaged.iter().filter(|f| match f.change {
            Change::Added => self.touches(&f.path),
            // Git simply writes a file that is missing from the folder.
            Change::Deleted => false,
            _ => !self.autostash && self.touches(&f.path),
        });
        let mut paths: Vec<&str> = staged.chain(unstaged).map(|f| f.path.as_str()).collect();
        paths.sort_unstable();
        paths.dedup();
        paths
    }

    /// Also when one is a folder where the other is a file.
    fn touches(&self, path: &str) -> bool {
        let has = |p: &str| self.touched.binary_search_by(|t| t.as_str().cmp(p)).is_ok();
        let folder = format!("{path}/");
        let next = self.touched.partition_point(|t| *t < folder);
        has(path) || path.match_indices('/').any(|(i, _)| has(&path[..i])) || self.touched.get(next).is_some_and(|t| t.starts_with(&folder))
    }
}

/// Tries to merge commit `theirs` into commit `ours`. Branches, files and the index stay as they are.
pub fn merge_preview(path: &Path, env: &GitEnv, ours: Oid, theirs: Oid) -> Result<MergePreview, String> {
    let lib = |e: git2::Error| e.message().to_owned();
    let repo = Repository::open(path).map_err(lib)?;
    match repo.merge_base(ours, theirs) {
        Ok(base) if base == theirs => return Ok(MergePreview::UpToDate),
        Ok(_) => {}
        Err(e) if e.code() == ErrorCode::NotFound => return Ok(MergePreview::Unrelated),
        Err(e) => return Err(lib(e)),
    }
    let mut cmd = env.command(path, false);
    cmd.args(["merge-tree", "--write-tree", "-z", "--no-messages", &ours.to_string(), &theirs.to_string()]);
    let out = run(cmd, None).map_err(|e| format!("Couldn't run git: {e}"))?;
    // Conflicts end with a failure code too, but only a finished trial names a tree.
    let Some((tree, conflicted)) = parse(&out.stdout) else {
        // Git before 2.38 doesn't know the option and explains how to use the command.
        let old = out.stderr.contains("usage: git merge-tree");
        let text = out.stderr.trim();
        return Err(if old { "The preview needs Git 2.38 or newer." } else if text.is_empty() { "Git failed without saying why." } else { text }.into());
    };
    let trial = || {
        let (ours_tree, merged) = (repo.find_commit(ours)?.tree()?, repo.find_tree(tree)?);
        let diff = repo.diff_tree_to_tree(Some(&ours_tree), Some(&merged), None)?;
        let (mut touched, mut overwritten) = (Vec::new(), Vec::new());
        for d in diff.deltas() {
            let Some(file) = d.new_file().path_bytes().or(d.old_file().path_bytes()).map(|p| String::from_utf8_lossy(p).into_owned()) else { continue };
            if d.status() == Delta::Added && path.join(&file).symlink_metadata().is_ok() && repo.is_path_ignored(&file)? {
                overwritten.push(file.clone());
            }
            touched.push(file);
        }
        touched.sort_unstable();
        let (commits, _) = repo.graph_ahead_behind(theirs, ours)?;
        let autostash = repo.config()?.snapshot()?.get_bool("merge.autoStash").unwrap_or(false);
        Ok(MergeTrial { commits, conflicts: !out.ok, conflicted, touched, overwritten, autostash })
    };
    trial().map(MergePreview::Trial).map_err(lib)
}

/// `<tree>\0`, then `<mode> <object> <stage>\t<path>\0` for each version of a conflicted file.
fn parse(out: &str) -> Option<(Oid, Vec<(String, ConflictKind)>)> {
    let mut fields = out.split('\0');
    let tree = Oid::from_str(fields.next()?.trim()).ok()?;
    // Which versions there are: the common one, ours, theirs.
    let mut files: BTreeMap<&str, [bool; 3]> = BTreeMap::new();
    for (info, path) in fields.filter_map(|f| f.split_once('\t')) {
        let stage: usize = info.rsplit(' ').next()?.parse().ok()?;
        *files.entry(path).or_default().get_mut(stage.checked_sub(1)?)? = true;
    }
    let kind = |stages: [bool; 3]| match stages {
        [true, true, true] => ConflictKind::BothChanged,
        [false, true, true] => ConflictKind::BothAdded,
        [true, false, true] => ConflictKind::DeletedByUs,
        [true, true, false] => ConflictKind::DeletedByThem,
        _ => ConflictKind::Moved,
    };
    Some((tree, files.into_iter().map(|(path, stages)| (path.to_owned(), kind(stages))).collect()))
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use super::*;
    use crate::{init_repo, load, run_op, Op};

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
        /// `main` and `side` split after a commit with `files`; `main` is checked out.
        fn new(name: &str, files: &[(&str, &str)]) -> Self {
            let dir = std::env::temp_dir().join(format!("gc-merge-preview-{name}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&dir);
            std::fs::create_dir_all(&dir).unwrap();
            let env = GitEnv { identity: Some(("t".into(), "t@example.com".into())), ..GitEnv::default() };
            init_repo(&dir, &env).unwrap();
            let f = Self { dir, env };
            f.git(&["symbolic-ref", "HEAD", "refs/heads/main"]);
            f.git(&["config", "core.autocrlf", "false"]);
            f.commit(files);
            f.git(&["branch", "side"]);
            f
        }

        fn git(&self, args: &[&str]) {
            let mut cmd = self.env.command(&self.dir, false);
            let out = run({ cmd.args(args); cmd }, None).unwrap();
            assert!(out.ok, "{args:?}: {}", out.stderr);
        }

        fn write(&self, path: &str, text: &str) {
            let path = self.dir.join(path);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, text).unwrap();
        }

        /// An empty text deletes the file.
        fn commit(&self, files: &[(&str, &str)]) {
            for (path, text) in files {
                if text.is_empty() { std::fs::remove_file(self.dir.join(path)).unwrap() } else { self.write(path, text) }
            }
            run_op(&self.dir, &self.env, &Op::Commit { message: "c".into(), amend: false, all: true }).unwrap();
        }

        fn on_side(&self, files: &[(&str, &str)]) {
            self.git(&["switch", "-q", "side"]);
            self.commit(files);
            self.git(&["switch", "-q", "main"]);
        }

        fn id(&self, branch: &str) -> Oid {
            Repository::open(&self.dir).unwrap().revparse_single(branch).unwrap().id()
        }

        fn preview(&self) -> MergePreview {
            merge_preview(&self.dir, &self.env, self.id("main"), self.id("side")).unwrap()
        }

        fn trial(&self) -> MergeTrial {
            let MergePreview::Trial(t) = self.preview() else { panic!("{:?}", self.preview()) };
            t
        }

        fn in_the_way(&self) -> Vec<String> {
            let snap = load(&self.dir, 10).unwrap();
            self.trial().in_the_way(&snap.staged, &snap.unstaged).into_iter().map(str::to_owned).collect()
        }

        fn merge(&self) -> bool {
            run_op(&self.dir, &self.env, &Op::Merge("side".into())).is_ok()
        }
    }

    #[test]
    fn a_clean_merge_is_foretold_and_nothing_changes() {
        let f = Fixture::new("clean", &[("a.txt", "1\n"), ("old.txt", "x\n")]);
        assert!(matches!(f.preview(), MergePreview::UpToDate));
        f.on_side(&[("a.txt", "2\n"), ("old.txt", "")]);
        f.on_side(&[("yeni dosya ş.txt", "n\n")]);
        f.commit(&[("b.txt", "b\n")]);
        f.write("b.txt", "not committed\n");
        let before = (f.id("main"), f.id("side"), std::fs::read(f.dir.join(".git/index")).unwrap());
        let t = f.trial();
        assert_eq!((t.commits, t.conflicts, t.conflicted.len()), (2, false, 0));
        assert_eq!(t.touched, ["a.txt", "old.txt", "yeni dosya ş.txt"]);
        assert_eq!(before, (f.id("main"), f.id("side"), std::fs::read(f.dir.join(".git/index")).unwrap()));
        assert_eq!(std::fs::read_to_string(f.dir.join("b.txt")).unwrap(), "not committed\n");
        assert!(f.merge());
        assert!(matches!(f.preview(), MergePreview::UpToDate));
    }

    #[test]
    fn conflicts_are_the_ones_the_merge_has() {
        let f = Fixture::new("conflicts", &[("both [1].txt", "1\n"), ("d/ours.txt", "1\n"), ("theirs.txt", "1\n"), ("same.txt", "1\n")]);
        f.on_side(&[("both [1].txt", "2\n"), ("d/ours.txt", "2\n"), ("theirs.txt", ""), ("new.txt", "2\n"), ("same.txt", "2\n")]);
        f.commit(&[("both [1].txt", "3\n"), ("d/ours.txt", ""), ("theirs.txt", "3\n"), ("new.txt", "3\n"), ("same.txt", "2\n")]);
        let t = f.trial();
        assert!(t.conflicts);
        let expected = [
            ("both [1].txt", ConflictKind::BothChanged),
            ("d/ours.txt", ConflictKind::DeletedByUs),
            ("new.txt", ConflictKind::BothAdded),
            ("theirs.txt", ConflictKind::DeletedByThem),
        ];
        assert_eq!(t.conflicted, expected.map(|(p, k)| (p.to_owned(), k)));
        assert!(!f.merge());
        let snap = load(&f.dir, 10).unwrap();
        let mut real: Vec<_> = snap.unstaged[..snap.conflicts()].iter().map(|c| c.path.clone()).collect();
        real.sort();
        assert_eq!(real, expected.map(|(p, _)| p));
    }

    /// Each case is checked against what git does.
    #[test]
    fn finds_the_changes_git_refuses_to_merge_over() {
        let f = Fixture::new("way", &[("a.txt", "1\n"), ("b.txt", "1\n"), ("gone.txt", "1\n")]);
        f.on_side(&[("a.txt", "2\n"), ("gone.txt", "2\n"), ("dir/n.txt", "n\n"), ("file", "n\n")]);
        f.commit(&[("c.txt", "1\n")]);
        let main = f.id("main").to_string();
        let check = |what: &str, expected: &[&str]| {
            assert_eq!(f.in_the_way(), expected, "{what}");
            assert_eq!(f.merge(), expected.is_empty(), "{what}");
            f.git(&["reset", "-q", "--hard", &main]);
            f.git(&["clean", "-fdq"]);
        };
        check("nothing", &[]);
        f.write("b.txt", "mine\n");
        f.write("dir/other.txt", "mine\n");
        std::fs::remove_file(f.dir.join("gone.txt")).unwrap();
        check("changes in other files", &[]);
        f.write("a.txt", "mine\n");
        check("a changed file", &["a.txt"]);
        f.write("dir/n.txt", "mine\n");
        check("an untracked file", &["dir/n.txt"]);
        f.write("dir", "mine\n");
        check("a file where a folder goes", &["dir"]);
        f.write("file/mine.txt", "mine\n");
        check("a folder where a file goes", &["file/mine.txt"]);
        f.write("b.txt", "mine\n");
        f.git(&["add", "b.txt"]);
        check("a staged file the merge leaves alone", &["b.txt"]);
        f.git(&["config", "merge.autoStash", "true"]);
        f.write("a.txt", "mine\n");
        f.write("b.txt", "mine\n");
        f.git(&["add", "b.txt"]);
        assert!(f.in_the_way().is_empty(), "git stashes them by itself");
        assert!(f.merge());
    }

    #[test]
    fn names_the_ignored_files_git_writes_over() {
        let f = Fixture::new("ignored", &[(".gitignore", "*.env\n"), ("a.txt", "1\n")]);
        f.git(&["switch", "-q", "side"]);
        f.write("local.env", "theirs\n");
        f.write("new.env", "theirs\n");
        f.git(&["add", "-f", "local.env", "new.env"]);
        f.commit(&[("a.txt", "2\n")]);
        f.git(&["switch", "-q", "main"]);
        f.write("local.env", "mine\n");
        f.write("other.env", "mine\n");
        assert_eq!(f.trial().overwritten, ["local.env"]);
        assert!(f.in_the_way().is_empty() && f.merge());
        assert_eq!(std::fs::read_to_string(f.dir.join("local.env")).unwrap(), "theirs\n", "git asks nothing");
    }

    #[test]
    fn unrelated_histories_and_failures_are_told_apart() {
        let f = Fixture::new("unrelated", &[("a.txt", "1\n")]);
        f.git(&["switch", "-q", "--orphan", "other"]);
        f.commit(&[("o.txt", "1\n")]);
        assert!(matches!(merge_preview(&f.dir, &f.env, f.id("main"), f.id("other")).unwrap(), MergePreview::Unrelated));
        let missing = Oid::from_str("1234567890123456789012345678901234567890").unwrap();
        assert!(!merge_preview(&f.dir, &f.env, f.id("main"), missing).unwrap_err().is_empty());
    }

    #[test]
    fn output_without_a_tree_is_a_failure() {
        assert!(parse("").is_none());
        assert!(parse("fatal: no\n").is_none());
        let tree = "30326876f4fcb4568b31b6bfcd793e407f8f6473";
        assert_eq!(parse(&format!("{tree}\0")).unwrap().1, []);
        let (_, files) = parse(&format!("{tree}\x00100644 {tree} 2\tx\ty\0\0")).unwrap();
        assert_eq!(files, [("x\ty".to_owned(), ConflictKind::Moved)]);
    }
}
