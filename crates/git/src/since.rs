//! What changed between a commit and the files as they are on disk now: later commits, staged, unstaged and
//! untracked changes together.

use std::collections::BTreeSet;
use std::path::Path;

use git2::{Delta, Diff, DiffOptions, Oid, Patch, Repository, Tree};

use crate::diff::{file_change, Changes};
use crate::Change;

fn options() -> DiffOptions {
    let mut opts = DiffOptions::new();
    opts.disable_pathspec_match(true).include_untracked(true).recurse_untracked_dirs(true).show_untracked_content(true);
    opts
}

/// Every file that differs between commit `id` and the working directory. Ignored files count only if the commit has
/// them or git tracks them.
pub fn changes_since(path: &Path, id: Oid) -> Result<Changes, git2::Error> {
    let repo = Repository::open(path)?;
    let tree = repo.find_commit(id)?.tree()?;
    let mut out = Changes::default();
    // Goes through the index, so that files git knows to be unchanged aren't read again.
    let mut diff = repo.diff_tree_to_workdir_with_index(Some(&tree), Some(&mut options()))?;
    let direct = read_directly(&repo, &diff)?;
    // It reads files; without it a rename is listed as a deleted and an added file.
    let _ = diff.find_similar(None);
    collect(&diff, &direct, &mut out)?;
    if !direct.is_empty() {
        let mut opts = options();
        for p in &direct {
            opts.pathspec(p);
        }
        collect(&repo.diff_tree_to_workdir(Some(&tree), Some(&mut opts))?, &BTreeSet::new(), &mut out)?;
        out.files.sort_by(|a, b| a.path.cmp(&b.path));
    }
    Ok(out)
}

/// Files for which the index says something else than the disk: conflicted ones, and those git no longer tracks
/// although they are still there.
fn read_directly(repo: &Repository, diff: &Diff) -> Result<BTreeSet<String>, git2::Error> {
    let on_disk = |p: &str| repo.workdir().is_some_and(|dir| std::fs::symlink_metadata(dir.join(p)).is_ok_and(|m| !m.is_dir()));
    let (mut out, mut untracked) = (BTreeSet::new(), Vec::new());
    for f in diff.deltas().map(|d| file_change(&d)) {
        match f.change {
            Change::Conflicted => _ = out.insert(f.path),
            Change::Deleted if on_disk(&f.path) => untracked.push(f.path),
            _ => {}
        }
    }
    if !untracked.is_empty() {
        // On Windows and macOS `Ad.txt` is also found as `ad.txt`: that is a rename, not a file git stopped tracking.
        let tracked: BTreeSet<String> = repo.index()?.iter().map(|e| String::from_utf8_lossy(&e.path).to_lowercase()).collect();
        out.extend(untracked.into_iter().filter(|p| !tracked.contains(&p.to_lowercase())));
    }
    Ok(out)
}

fn collect(diff: &Diff, skip: &BTreeSet<String>, out: &mut Changes) -> Result<(), git2::Error> {
    for i in 0..diff.deltas().len() {
        // Reading the content also settles whether the file really differs. One that can't be read (locked by another
        // program) stays in the list without its line counts; opening it says why.
        let patch = Patch::from_diff(diff, i).ok().flatten();
        let Some(delta) = diff.get_delta(i) else { continue };
        let (old, new) = (delta.old_file(), delta.new_file());
        // Changed later and changed back again.
        let same = delta.status() == Delta::Modified && old.id() == new.id() && old.mode() == new.mode();
        let file = file_change(&delta);
        if same || delta.status() == Delta::Unmodified || skip.contains(&file.path) {
            continue;
        }
        if let Some(patch) = patch {
            let (_, additions, deletions) = patch.line_stats()?;
            out.additions += additions;
            out.deletions += deletions;
        }
        out.files.push(file);
    }
    Ok(())
}

/// The change of one file, read as `changes_since` does. `opts` is limited to `file`.
pub(crate) fn file_since<'r>(repo: &'r Repository, tree: &Tree, file: &str, opts: &mut DiffOptions) -> Result<Diff<'r>, git2::Error> {
    if repo.index()?.get_path(Path::new(file), 0).is_some() {
        repo.diff_tree_to_workdir_with_index(Some(tree), Some(opts))
    } else {
        repo.diff_tree_to_workdir(Some(tree), Some(opts))
    }
}

/// Where the history of a file in this comparison starts: `None` (HEAD) if HEAD has the file, otherwise commit `id`.
pub fn history_start(path: &Path, file: &str, id: Oid) -> Option<Oid> {
    let in_head = || Repository::open(path).ok()?.head().ok()?.peel_to_tree().ok()?.get_path(Path::new(file)).ok().map(|_| ());
    in_head().is_none().then_some(id)
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::path::PathBuf;

    use super::*;
    use crate::{file_diff, run_op, DiffSource, GitEnv, LineKind, Op};

    struct Fixture {
        dir: PathBuf,
        env: GitEnv,
    }

    impl Fixture {
        fn new(name: &str) -> Self {
            let dir = std::env::temp_dir().join(format!("gc-since-{name}-{}", std::process::id()));
            let _ = fs::remove_dir_all(&dir);
            Repository::init(&dir).unwrap().config().unwrap().set_bool("core.autocrlf", false).unwrap();
            Self { dir, env: GitEnv { identity: Some(("t".into(), "t@example.com".into())), ..GitEnv::default() } }
        }

        fn write(&self, file: &str, text: &str) {
            let p = self.dir.join(file);
            fs::create_dir_all(p.parent().unwrap()).unwrap();
            fs::write(p, text).unwrap();
        }

        fn run(&self, op: Op) {
            run_op(&self.dir, &self.env, &op).unwrap();
        }

        fn commit(&self) -> Oid {
            self.run(Op::Commit { message: "c".into(), amend: false, all: true });
            Repository::open(&self.dir).unwrap().head().unwrap().target().unwrap()
        }

        fn files(&self, id: Oid) -> Vec<(String, Change)> {
            changes_since(&self.dir, id).unwrap().files.into_iter().map(|f| (f.path, f.change)).collect()
        }

        /// Removed and added lines of a file's diff.
        fn lines(&self, id: Oid, file: &str) -> (Vec<String>, Vec<String>) {
            let d = file_diff(&self.dir, DiffSource::Since(id), file, false).unwrap();
            let of = |kind| d.hunks.iter().flat_map(|h| &h.lines).filter(|l| l.kind == kind).map(|l| l.text.clone()).collect();
            (of(LineKind::Del), of(LineKind::Add))
        }
    }

    impl Drop for Fixture {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.dir);
        }
    }

    fn named(files: &[(&str, Change)]) -> Vec<(String, Change)> {
        files.iter().map(|(p, c)| ((*p).to_owned(), *c)).collect()
    }

    #[test]
    fn later_commits_and_every_kind_of_local_change_are_added_up() {
        let f = Fixture::new("all");
        // Characters that mean something in a pathspec; Windows allows no `*` in a file name.
        let odd = if cfg!(windows) { "untracked/ö [x]" } else { "untracked/ö *" };
        for name in ["committed", "gone", "same", "staged", "unstaged", "wip-back"] {
            f.write(name, "1\n");
        }
        let old = f.commit();
        f.write("committed", "2\n");
        f.write("wip-back", "2\n");
        f.write("d/new[1]", "n\n");
        f.commit();
        f.write("staged", "2\n");
        f.run(Op::Stage(vec!["staged".into()]));
        f.write("unstaged", "2\n");
        f.write(odd, "a\nb\n");
        // Changed by the later commit and back to the old content on disk.
        f.write("wip-back", "1\n");
        fs::remove_file(f.dir.join("gone")).unwrap();

        let expected = [
            ("committed", Change::Modified),
            ("d/new[1]", Change::Added),
            ("gone", Change::Deleted),
            ("staged", Change::Modified),
            ("unstaged", Change::Modified),
            (odd, Change::Added),
        ];
        assert_eq!(f.files(old), named(&expected));
        let c = changes_since(&f.dir, old).unwrap();
        assert_eq!((c.additions, c.deletions), (6, 4));
        let text = |s: &[&str]| s.iter().map(|s| (*s).to_owned()).collect::<Vec<_>>();
        assert_eq!(f.lines(old, "staged"), (text(&["1"]), text(&["2"])));
        assert_eq!(f.lines(old, "d/new[1]"), (vec![], text(&["n"])));
        assert_eq!(f.lines(old, odd), (vec![], text(&["a", "b"])));
        assert_eq!(f.lines(old, "gone"), (text(&["1"]), vec![]));
        assert_eq!(f.lines(old, "wip-back"), (vec![], vec![]));
    }

    #[test]
    fn a_file_git_stopped_tracking_is_compared_as_it_is_on_disk() {
        let f = Fixture::new("untracked");
        f.write("kept.cfg", "1\n");
        f.write("local.cfg", "1\n");
        f.write("really-gone.cfg", "1\n");
        let old = f.commit();
        f.write(".gitignore", "local.cfg\n");
        for name in ["kept.cfg", "local.cfg", "really-gone.cfg"] {
            Repository::open(&f.dir).unwrap().index().and_then(|mut i| i.remove_path(Path::new(name)).and_then(|()| i.write())).unwrap();
        }
        f.write("local.cfg", "2\n");
        fs::remove_file(f.dir.join("really-gone.cfg")).unwrap();
        let expected = [(".gitignore", Change::Added), ("local.cfg", Change::Modified), ("really-gone.cfg", Change::Deleted)];
        assert_eq!(f.files(old), named(&expected));
        assert_eq!(f.lines(old, "local.cfg"), (vec!["1".into()], vec!["2".into()]));
    }

    #[test]
    fn a_conflicted_file_shows_what_is_on_disk() {
        let f = Fixture::new("conflict");
        f.write("a.txt", "1\n");
        let old = f.commit();
        f.run(Op::CreateBranch { name: "x".into(), at: "HEAD".into(), checkout: true });
        f.write("a.txt", "x\n");
        f.commit();
        f.run(Op::CreateBranch { name: "y".into(), at: old.to_string(), checkout: true });
        f.write("a.txt", "y\n");
        f.commit();
        assert!(run_op(&f.dir, &f.env, &Op::Merge("x".into())).is_err());
        assert_eq!(f.files(old), named(&[("a.txt", Change::Modified)]));
        assert!(f.lines(old, "a.txt").1.iter().any(|l| l.starts_with("<<<<<<<")));
    }

    #[test]
    fn line_endings_git_converts_are_no_change() {
        let f = Fixture::new("crlf");
        f.write("a.txt", "1\n");
        f.write("b.txt", "1\n");
        let old = f.commit();
        Repository::open(&f.dir).unwrap().config().unwrap().set_bool("core.autocrlf", true).unwrap();
        f.write("a.txt", "1\r\n");
        f.write("b.txt", "1\r\n2\r\n");
        assert_eq!(f.files(old), named(&[("b.txt", Change::Modified)]));
        assert_eq!(f.lines(old, "b.txt"), (vec![], vec!["2".into()]));
    }

    #[test]
    fn a_name_that_changed_only_its_case_stays_in_the_list() {
        let f = Fixture::new("case");
        f.write("Readme.md", "text\n");
        let old = f.commit();
        let mut cmd = f.env.command(&f.dir, false);
        cmd.args(["mv", "Readme.md", "README.md"]);
        assert!(crate::run(cmd, None).unwrap().ok);
        let files = f.files(old);
        assert!(files.iter().all(|(p, _)| p.eq_ignore_ascii_case("readme.md")), "{files:?}");
        assert!(!files.iter().any(|(_, c)| *c == Change::Modified), "{files:?}");
    }

    #[test]
    fn binary_renamed_and_replaced_files() {
        let f = Fixture::new("kinds");
        let long: String = (0..40).map(|i| format!("line {i}\n")).collect();
        for (name, text) in [("back.bin", "a\0b"), ("edited.bin", "a\0b"), ("old-name", long.as_str()), ("was-file", "1\n")] {
            f.write(name, text);
        }
        let old = f.commit();
        f.write("back.bin", "a\0c");
        fs::rename(f.dir.join("old-name"), f.dir.join("new-name")).unwrap();
        f.commit();
        f.write("back.bin", "a\0b");
        f.write("edited.bin", "a\0c");
        fs::remove_file(f.dir.join("was-file")).unwrap();
        f.write("was-file/inside", "2\n");
        let expected = [("edited.bin", Change::Modified), ("new-name", Change::Renamed), ("was-file", Change::Deleted), ("was-file/inside", Change::Added)];
        let mut files = f.files(old);
        files.sort_by(|a, b| a.0.cmp(&b.0));
        assert_eq!(files, named(&expected));
        assert!(file_diff(&f.dir, DiffSource::Since(old), "edited.bin", false).unwrap().binary);
    }

    #[cfg(unix)]
    #[test]
    fn an_unreadable_file_does_not_hide_the_others() {
        use std::os::unix::fs::PermissionsExt;
        let f = Fixture::new("unreadable");
        f.write("a.txt", "1\n");
        let old = f.commit();
        f.write("a.txt", "2\n");
        f.write("locked.txt", "1\n");
        fs::set_permissions(f.dir.join("locked.txt"), fs::Permissions::from_mode(0o000)).unwrap();
        // An administrator can read it anyway; the list is the same.
        assert_eq!(f.files(old), named(&[("a.txt", Change::Modified), ("locked.txt", Change::Added)]));
    }

    #[test]
    fn history_starts_where_the_file_exists() {
        let f = Fixture::new("history");
        f.write("a.txt", "1\n");
        f.write("b.txt", "1\n");
        let old = f.commit();
        fs::remove_file(f.dir.join("b.txt")).unwrap();
        f.commit();
        assert_eq!(history_start(&f.dir, "a.txt", old), None);
        assert_eq!(history_start(&f.dir, "b.txt", old), Some(old));
    }
}
