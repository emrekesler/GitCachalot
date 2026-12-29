//! What one branch adds on top of another, as a pull request would show it.

use std::path::Path;

use git2::{Oid, Repository, Sort};

use crate::diff::{range_changes, Changes};
use crate::snapshot::Commit;

#[derive(Debug, Clone)]
pub struct Comparison {
    /// Where the two histories split; `None` if they have no common commit.
    pub split: Option<Oid>,
    pub tip: Oid,
    /// Commits of `tip` that `base` doesn't have, newest first.
    pub ahead: Vec<Commit>,
    /// How many commits `base` has that `tip` doesn't.
    pub behind: usize,
    /// From `split` to `tip`, so later work on `base` doesn't show up as removed.
    pub changes: Changes,
}

pub fn compare(path: &Path, base: Oid, tip: Oid) -> Result<Comparison, git2::Error> {
    let repo = Repository::open(path)?;
    let split = match repo.merge_base(base, tip) {
        Ok(id) => Some(id),
        Err(e) if e.code() == git2::ErrorCode::NotFound => None,
        Err(e) => return Err(e),
    };
    let mut walk = repo.revwalk()?;
    walk.set_sorting(Sort::TOPOLOGICAL | Sort::TIME)?;
    walk.push(tip)?;
    walk.hide(base)?;
    let ahead = walk.map(|id| Ok(Commit::read(&repo.find_commit(id?)?))).collect::<Result<_, git2::Error>>()?;
    let (_, behind) = repo.graph_ahead_behind(tip, base)?;
    Ok(Comparison { split, tip, ahead, behind, changes: range_changes(path, split, tip)? })
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use super::*;
    use crate::{file_history, init_repo, run_op, Change, GitEnv, Op};

    struct Fixture {
        dir: PathBuf,
        env: GitEnv,
    }

    impl Fixture {
        fn new(name: &str) -> Self {
            let dir = std::env::temp_dir().join(format!("gc-compare-{name}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&dir);
            std::fs::create_dir_all(&dir).unwrap();
            let env = GitEnv { identity: Some(("t".into(), "t@example.com".into())), ..GitEnv::default() };
            init_repo(&dir, &env).unwrap();
            Self { dir, env }
        }

        fn run(&self, op: Op) {
            run_op(&self.dir, &self.env, &op).unwrap();
        }

        fn commit(&self, file: &str, text: &str) -> Oid {
            std::fs::write(self.dir.join(file), text).unwrap();
            self.run(Op::Commit { message: format!("{file}: {text}"), amend: false, all: true });
            self.head()
        }

        fn head(&self) -> Oid {
            Repository::open(&self.dir).unwrap().head().unwrap().target().unwrap()
        }

        fn branch(&self, name: &str, at: Oid) {
            self.run(Op::CreateBranch { name: name.into(), at: at.to_string(), checkout: true });
        }
    }

    impl Drop for Fixture {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.dir);
        }
    }

    fn files(c: &Comparison) -> Vec<(&str, Change)> {
        c.changes.files.iter().map(|f| (f.path.as_str(), f.change)).collect()
    }

    #[test]
    fn shows_only_what_the_branch_adds_since_the_split() {
        let f = Fixture::new("split");
        let root = f.commit("a.txt", "1");
        f.branch("özellik/x", root);
        let first = f.commit("new.txt", "1");
        let tip = f.commit("a.txt", "2");
        f.branch("base", root);
        let base = f.commit("base-only.txt", "1");

        let c = compare(&f.dir, base, tip).unwrap();
        assert_eq!((c.split, c.tip, c.behind), (Some(root), tip, 1));
        assert_eq!(c.ahead.iter().map(|c| c.id).collect::<Vec<_>>(), [tip, first]);
        // The other side's new file must not look deleted.
        assert_eq!(files(&c), [("a.txt", Change::Modified), ("new.txt", Change::Added)]);

        let swapped = compare(&f.dir, tip, base).unwrap();
        assert_eq!((swapped.ahead.len(), swapped.behind), (1, 2));
        assert_eq!(files(&swapped), [("base-only.txt", Change::Added)]);
    }

    #[test]
    fn same_commit_and_contained_branch_have_nothing_to_show() {
        let f = Fixture::new("contained");
        let old = f.commit("a.txt", "1");
        let new = f.commit("a.txt", "2");
        for (base, tip, behind) in [(new, new, 0), (new, old, 1)] {
            let c = compare(&f.dir, base, tip).unwrap();
            assert!(c.ahead.is_empty() && c.changes.files.is_empty());
            assert_eq!(c.behind, behind);
        }
    }

    #[test]
    fn unrelated_histories_list_every_file() {
        let f = Fixture::new("unrelated");
        let base = f.commit("a.txt", "1");
        let repo = Repository::open(&f.dir).unwrap();
        let sig = git2::Signature::now("t", "t@example.com").unwrap();
        let tree = repo.find_commit(base).unwrap().tree().unwrap();
        let tip = repo.commit(None, &sig, &sig, "other root", &tree, &[]).unwrap();
        let c = compare(&f.dir, base, tip).unwrap();
        assert_eq!((c.split, c.ahead.len(), c.behind), (None, 1, 1));
        assert_eq!(files(&c), [("a.txt", Change::Added)]);
    }

    /// A file that exists only on the compared branch has a history although HEAD never had it.
    #[test]
    fn file_history_and_blame_start_at_the_given_commit() {
        let f = Fixture::new("history");
        let root = f.commit("a.txt", "1");
        f.branch("x", root);
        let tip = f.commit("only-x.txt", "content of its own");
        f.branch("base", root);
        let ids = |from| file_history(&f.dir, from, "only-x.txt", 10).unwrap().iter().map(|h| h.id).collect::<Vec<_>>();
        assert_eq!(ids(Some(tip)), [tip]);
        assert!(ids(None).is_empty());
        assert_eq!(crate::blame(&f.dir, "only-x.txt", Some(tip)).unwrap()[0].id, tip);
    }

    fn was(commit: Oid, path: &str, line: usize) -> Option<crate::VersionBefore> {
        Some(crate::VersionBefore { commit, path: path.into(), line })
    }

    #[test]
    fn blame_steps_back_to_the_version_before_a_commit() {
        let f = Fixture::new("blame-before");
        let numbered = |change: &str| (1..=20).map(|i| if i == 10 { format!("{change}\n") } else { format!("line {i}\n") }).collect::<String>();
        let first = f.commit("[old] ş.txt", &numbered("ten"));
        let second = f.commit("[old] ş.txt", &numbered("TEN"));
        std::fs::rename(f.dir.join("[old] ş.txt"), f.dir.join("new.txt")).unwrap();
        let renamed = f.commit("new.txt", &numbered("Ten!"));
        // Two lines on top move everything down.
        let last = f.commit("new.txt", &format!("a\nb\n{}", numbered("Ten!")));

        let lines = crate::blame(&f.dir, "new.txt", None).unwrap();
        let ten = &lines[11];
        assert_eq!((ten.id, &*ten.path, ten.line, ten.root), (renamed, "new.txt", 10, false));
        assert!(ten.message.starts_with("new.txt: line 1\nline 2"), "the whole message: {}", ten.message);
        assert_eq!((lines[0].id, lines[1].line), (last, 2));

        let before = crate::version_before(&f.dir, ten.id, &ten.path, ten.line).unwrap();
        assert_eq!(before, was(second, "[old] ş.txt", 10), "through the rename");
        let lines = crate::blame(&f.dir, "[old] ş.txt", Some(second)).unwrap();
        assert_eq!((lines[9].id, lines[9].text.as_str()), (second, "TEN"));
        assert_eq!(crate::version_before(&f.dir, second, "[old] ş.txt", 10).unwrap(), was(first, "[old] ş.txt", 10));
        assert!(crate::blame(&f.dir, "[old] ş.txt", Some(first)).unwrap().iter().all(|l| l.root));

        // Nothing came before: the first commit, and one that adds the file.
        assert_eq!(crate::version_before(&f.dir, first, "[old] ş.txt", 1).unwrap(), None);
        let added = f.commit("other.txt", "something else entirely");
        assert_eq!(crate::version_before(&f.dir, added, "other.txt", 1).unwrap(), None);
    }

    #[test]
    fn the_version_before_a_merge_is_the_parent_that_has_the_file() {
        let f = Fixture::new("blame-merge");
        let root = f.commit("a.txt", "1");
        f.branch("x", root);
        let side = f.commit("x.txt", "x");
        f.branch("base", root);
        let base = f.commit("a.txt", "2");
        let repo = Repository::open(&f.dir).unwrap();
        let sig = git2::Signature::now("t", "t@example.com").unwrap();
        let (base, side) = (repo.find_commit(base).unwrap(), repo.find_commit(side).unwrap());
        let merge = repo.commit(None, &sig, &sig, "merge", &side.tree().unwrap(), &[&base, &side]).unwrap();
        assert_eq!(crate::version_before(&f.dir, merge, "a.txt", 1).unwrap(), was(base.id(), "a.txt", 1));
        assert_eq!(crate::version_before(&f.dir, merge, "x.txt", 1).unwrap(), was(side.id(), "x.txt", 1));
    }
}
