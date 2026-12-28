//! Finds commits by the text they add to or remove from a file (git's "pickaxe" search).

use std::path::Path;

use git2::Oid;

use crate::cli::{run_while, GitEnv};

/// A commit that changes how often the text occurs, and the files it does that in.
pub type TextMatch = (Oid, Vec<String>);

/// Which of `commits` add or remove `text`, ignoring case. A line that is edited around the text doesn't count, and
/// neither does renaming a file. For a merge only what differs from all of its parents counts, such as a conflict
/// resolved by hand.
///
/// Reads the content of every changed file, so pass a limited number of commits at a time. They also have to fit in
/// a pipe, because git writes its answers while it is still reading them.
///
/// Git is stopped as soon as `wanted` says no; the answer is `None` then.
pub fn commits_changing_text(repo: &Path, commits: &[Oid], text: &str, wanted: impl Fn() -> bool) -> Result<Option<Vec<TextMatch>>, String> {
    if commits.is_empty() || text.is_empty() {
        return Ok(Some(Vec::new()));
    }
    let mut cmd = GitEnv::default().command(repo, false);
    // In a partial clone git would otherwise download old versions one by one.
    cmd.env("GIT_NO_LAZY_FETCH", "1");
    cmd.args(["diff-tree", "--stdin", "-r", "-c", "-M", "--root", "--no-ext-diff", "--no-textconv", "--name-only", "-z", "--format=%x01%H", "--regexp-ignore-case"]);
    cmd.arg(format!("-S{text}"));
    let ids: String = commits.iter().map(|id| format!("{id}\n")).collect();
    let Some(out) = run_while(cmd, Some(ids.as_bytes()), wanted).map_err(|e| format!("Couldn't run git: {e}"))? else { return Ok(None) };
    if !out.ok {
        let why = out.stderr.trim();
        return Err(if why.is_empty() { "Git failed without saying why.".into() } else { why.into() });
    }
    Ok(Some(parse(&out.stdout)))
}

fn parse(out: &str) -> Vec<TextMatch> {
    let mut found: Vec<TextMatch> = Vec::new();
    for part in out.split('\0') {
        if let Some(id) = part.strip_prefix('\u{1}').and_then(|id| Oid::from_str(id).ok()) {
            found.push((id, Vec::new()));
        } else if let Some((_, files)) = found.last_mut() {
            // A line break separates the first name from the commit.
            let name = if files.is_empty() { part.strip_prefix('\n').unwrap_or(part) } else { part };
            if !name.is_empty() {
                files.push(name.to_owned());
            }
        }
    }
    // Merges are listed even when nothing in them matches.
    found.retain(|(_, files)| !files.is_empty());
    found
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;
    use std::process::Command;

    use super::*;

    struct Fixture(PathBuf);

    impl Fixture {
        fn new(name: &str) -> Self {
            let dir = std::env::temp_dir().join(format!("gc-text-search-{name}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&dir);
            std::fs::create_dir_all(&dir).unwrap();
            let repo = Self(dir);
            repo.git(&["init", "-q", "-b", "main"]);
            for (key, value) in [("user.name", "t"), ("user.email", "t@example.com"), ("core.autocrlf", "false"), ("commit.gpgsign", "false")] {
                repo.git(&["config", key, value]);
            }
            repo
        }

        fn try_git(&self, args: &[&str]) -> bool {
            Command::new("git").current_dir(&self.0).args(args).output().unwrap().status.success()
        }

        fn git(&self, args: &[&str]) {
            assert!(self.try_git(args), "git {args:?}");
        }

        fn commit(&self, file: &str, text: &str) -> Oid {
            std::fs::write(self.0.join(file), text).unwrap();
            self.git(&["add", "-A"]);
            self.git(&["commit", "-q", "-m", "c"]);
            self.head()
        }

        fn head(&self) -> Oid {
            git2::Repository::open(&self.0).unwrap().head().unwrap().target().unwrap()
        }

        /// Searches everything reachable from HEAD.
        fn find(&self, text: &str) -> Vec<TextMatch> {
            let repo = git2::Repository::open(&self.0).unwrap();
            let mut walk = repo.revwalk().unwrap();
            walk.push_head().unwrap();
            let ids: Vec<Oid> = walk.flatten().collect();
            let mut found = commits_changing_text(&self.0, &ids, text, || true).unwrap().unwrap();
            found.sort();
            found
        }
    }

    impl Drop for Fixture {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn sorted(mut v: Vec<TextMatch>) -> Vec<TextMatch> {
        v.sort();
        v
    }

    fn at(id: Oid, file: &str) -> TextMatch {
        (id, vec![file.to_owned()])
    }

    #[test]
    fn finds_where_a_text_came_and_went() {
        let r = Fixture::new("came-went");
        let root = r.commit("a.txt", "Total[1].*(x)\n");
        r.commit("a.txt", "let y = Total[1].*(x)\n"); // only the text around it
        r.git(&["mv", "a.txt", "b.txt"]);
        r.git(&["commit", "-q", "-m", "renamed"]);
        let removed = r.commit("b.txt", "-Snothing\n");
        // The characters are taken literally, and the first commit counts too.
        assert_eq!(r.find("total[1].*(X)"), sorted(vec![at(root, "a.txt"), at(removed, "b.txt")]));
        assert_eq!(r.find("-Snothing"), [at(removed, "b.txt")]);
        assert_eq!(r.find("Total.1"), []);
        assert_eq!(commits_changing_text(&r.0, &[removed], "total", || true).unwrap().unwrap(), [at(removed, "b.txt")], "looks only in the given commits");
    }

    #[test]
    fn file_names_and_texts_can_have_any_characters() {
        let r = Fixture::new("names");
        r.commit("a.txt", "a\n");
        let id = r.commit("ğ [ü] x.txt", "ilk ışık\n");
        assert_eq!(r.find("ışık"), [at(id, "ğ [ü] x.txt")]);
    }

    #[test]
    fn a_merge_counts_only_for_what_it_changes_itself() {
        let r = Fixture::new("merge");
        r.commit("a.txt", "base\n");
        r.git(&["switch", "-q", "-c", "side"]);
        let side = r.commit("a.txt", "from side\n");
        r.git(&["switch", "-q", "main"]);
        r.commit("a.txt", "from main\n");
        assert!(!r.try_git(&["merge", "-q", "side"]), "conflict");
        let merge = r.commit("a.txt", "from side, by hand\n");
        assert_eq!(r.find("side"), [at(side, "a.txt")]);
        assert_eq!(r.find("by hand"), [at(merge, "a.txt")]);
    }

    #[test]
    fn a_failure_is_an_error_and_not_an_empty_result() {
        let r = Fixture::new("failure");
        let id = r.commit("a.txt", "needle\n");
        // The file's content is gone, as in a partial clone or a damaged repository.
        let blob = git2::Repository::open(&r.0).unwrap().revparse_single("HEAD:a.txt").unwrap().id().to_string();
        let object = r.0.join(".git/objects").join(&blob[..2]).join(&blob[2..]);
        let hidden = r.0.join("hidden"); // read-only files can be renamed on Windows, but not deleted
        std::fs::rename(&object, &hidden).unwrap();
        std::fs::remove_file(r.0.join("a.txt")).unwrap(); // git would read the unchanged file instead
        assert!(!commits_changing_text(&r.0, &[id], "needle", || true).unwrap_err().is_empty());
    }
}
