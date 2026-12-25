//! Which branches and tags have a commit in their history.

use std::path::Path;

use git2::{Oid, Repository};

use crate::cli::{run, GitEnv};

#[derive(Debug, Clone, PartialEq)]
pub struct Holder {
    /// `main`, `origin/main` or `v1.0`.
    pub name: String,
    /// The commit it points to.
    pub target: Oid,
    /// Unix seconds: when an annotated tag was made, otherwise the date of the commit.
    pub time: i64,
}

#[derive(Debug, Clone, Default)]
pub struct Holders {
    pub local: Vec<Holder>,
    pub remote: Vec<Holder>,
    /// Oldest first, so the first release with the commit is at the top.
    pub tags: Vec<Holder>,
    /// Part of the history wasn't downloaded, so some may be missing.
    pub shallow: bool,
}

/// `git for-each-ref --contains` walks the history once for all refs; libgit2 would do it again for each one.
pub fn refs_with_commit(path: &Path, id: Oid) -> Result<Holders, String> {
    let repo = Repository::open(path).map_err(|e| e.message().to_owned())?;
    let mut cmd = GitEnv::default().command(path, false);
    cmd.args(["for-each-ref", "--contains", &id.to_string(), "--format=%(refname) %(creatordate:unix) %(symref)", "refs/heads", "refs/remotes", "refs/tags"]);
    let out = run(cmd, None).map_err(|e| format!("Couldn't run git: {e}"))?;
    if !out.ok {
        return Err(out.stderr.trim().to_owned());
    }
    let shallow = std::fs::metadata(repo.commondir().join("shallow")).is_ok_and(|m| m.len() > 0);
    let mut all = Holders { shallow, ..Holders::default() };
    for line in out.stdout.lines() {
        let mut fields = line.split(' ');
        let (full, time, link) = (fields.next().unwrap_or(""), fields.next().unwrap_or(""), fields.next().unwrap_or(""));
        // `origin/HEAD` only repeats another branch.
        if !link.is_empty() {
            continue;
        }
        // Deleted since git listed it.
        let Ok(commit) = repo.find_reference(full).and_then(|r| r.peel_to_commit()) else { continue };
        // An old tag may have no date.
        let holder = |name: &str| Holder { name: name.to_owned(), target: commit.id(), time: time.parse().unwrap_or_else(|_| commit.time().seconds()) };
        if let Some(name) = full.strip_prefix("refs/heads/") {
            all.local.push(holder(name));
        } else if let Some(name) = full.strip_prefix("refs/remotes/") {
            all.remote.push(holder(name));
        } else if let Some(name) = full.strip_prefix("refs/tags/") {
            all.tags.push(holder(name));
        }
    }
    // Stable: tags of the same moment stay in git's order, by name.
    all.tags.sort_by_key(|t| t.time);
    Ok(all)
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use super::*;

    struct Fixture(PathBuf);

    impl Fixture {
        fn new(name: &str) -> Self {
            let dir = std::env::temp_dir().join(format!("gc-containing-{name}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&dir);
            std::fs::create_dir_all(&dir).unwrap();
            let f = Self(dir);
            f.git(&["init", "-q", "-b", "main"]);
            f
        }

        fn git(&self, args: &[&str]) -> String {
            self.git_at(args, 1_000)
        }

        fn git_at(&self, args: &[&str], time: i64) -> String {
            let env = GitEnv { identity: Some(("t".into(), "t@example.com".into())), ..GitEnv::default() };
            let mut cmd = env.command(&self.0, false);
            cmd.args(args).env("GIT_COMMITTER_DATE", format!("@{time} +0000")).env("GIT_AUTHOR_DATE", format!("@{time} +0000"));
            let out = run(cmd, None).unwrap();
            assert!(out.ok, "{args:?}: {}", out.stderr);
            out.stdout.trim().to_owned()
        }

        fn commit(&self, message: &str, time: i64) -> Oid {
            self.git_at(&["commit", "-q", "--allow-empty", "-m", message], time);
            Oid::from_str(&self.git(&["rev-parse", "HEAD"])).unwrap()
        }

        fn find(&self, id: Oid) -> Holders {
            refs_with_commit(&self.0, id).unwrap()
        }
    }

    impl Drop for Fixture {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn names(list: &[Holder]) -> Vec<&str> {
        list.iter().map(|h| h.name.as_str()).collect()
    }

    #[test]
    fn lists_only_the_refs_that_have_the_commit() {
        let f = Fixture::new("lists");
        let root = f.commit("root", 100);
        f.git(&["branch", "old"]);
        let fix = f.commit("fix", 200);
        f.git(&["branch", "özellik/x]"]);
        f.git(&["update-ref", "refs/remotes/origin/main", "HEAD"]);
        f.git(&["symbolic-ref", "refs/remotes/origin/HEAD", "refs/remotes/origin/main"]);
        let tip = f.commit("later", 300);

        let all = f.find(fix);
        assert_eq!(names(&all.local), ["main", "özellik/x]"]);
        assert_eq!(all.local[0], Holder { name: "main".into(), target: tip, time: 300 });
        // origin/HEAD isn't a branch of its own.
        assert_eq!(names(&all.remote), ["origin/main"]);
        assert!(all.tags.is_empty() && !all.shallow);
        assert_eq!(names(&f.find(root).local), ["main", "old", "özellik/x]"]);
    }

    #[test]
    fn tags_are_oldest_first_and_lead_to_their_commit() {
        let f = Fixture::new("tags");
        f.git_at(&["commit", "-q", "--allow-empty", "-m", "root"], 50);
        f.git(&["tag", "before"]);
        let fix = f.commit("fix", 100);
        // By name v10 comes before v9.
        f.git_at(&["tag", "-a", "v9", "-m", "nine"], 200);
        let next = f.commit("next", 300);
        f.git(&["tag", "v10"]);
        f.git_at(&["tag", "-a", "signed-off", "-m", "a tag of a tag", "v9"], 400);
        // A tag needn't point to a commit at all.
        f.git(&["tag", "a-tree", "HEAD^{tree}"]);

        let all = f.find(fix);
        assert_eq!(names(&all.tags), ["v9", "v10", "signed-off"]);
        assert_eq!(all.tags.iter().map(|t| (t.target, t.time)).collect::<Vec<_>>(), [(fix, 200), (next, 300), (fix, 400)]);
    }

    #[test]
    fn a_commit_on_no_branch_and_one_that_is_gone() {
        let f = Fixture::new("none");
        f.commit("root", 100);
        f.git(&["checkout", "-q", "--detach"]);
        let loose = f.commit("loose", 200);
        let all = f.find(loose);
        assert!(all.local.is_empty() && all.remote.is_empty() && all.tags.is_empty());
        let gone = Oid::from_str(&"12".repeat(20)).unwrap();
        assert!(!refs_with_commit(&f.0, gone).unwrap_err().is_empty(), "a failure must not look like an empty list");
    }

    #[test]
    fn a_shallow_clone_is_noticed_from_a_linked_worktree_too() {
        let f = Fixture::new("shallow");
        f.commit("root", 100);
        f.commit("next", 200);
        f.git(&["-c", "protocol.file.allow=always", "clone", "-q", "--no-local", "--depth", "1", ".", "copy"]);
        let copy = f.0.join("copy");
        f.git(&["-C", "copy", "worktree", "add", "-q", "-b", "side", "../linked"]);
        let tip = Repository::open(&copy).unwrap().head().unwrap().target().unwrap();
        for dir in [copy, f.0.join("linked")] {
            let all = refs_with_commit(&dir, tip).unwrap();
            assert!(all.shallow, "{dir:?}");
            assert_eq!(names(&all.local), ["main", "side"]);
        }
    }
}
