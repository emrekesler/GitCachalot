//! File history (following renames) and blame.

use std::collections::HashMap;
use std::path::Path;
use std::sync::Arc;

use git2::{Blob, BlameOptions, Commit, DiffFindOptions, DiffOptions, ObjectType, Oid, Patch, Repository};

use crate::cli::{run, GitEnv};

#[derive(Debug, Clone)]
pub struct HistoryEntry {
    pub id: Oid,
    pub author: String,
    pub time: i64,
    pub summary: String,
    /// Path of the file in that commit (may differ before a rename).
    pub path: String,
}

/// `git log --follow`: libgit2 has no rename tracking, hence the CLI.
/// `from`: the commit to start at (`None`: HEAD).
pub fn file_history(repo: &Path, from: Option<Oid>, file: &str, limit: usize) -> Result<Vec<HistoryEntry>, String> {
    let from = from.map_or_else(|| "HEAD".to_owned(), |id| id.to_string());
    let mut cmd = GitEnv::default().command(repo, false);
    cmd.args(["--literal-pathspecs", "log", "--follow", "--name-only", "--format=%x01%H%x00%an%x00%at%x00%s", "-n", &limit.to_string(), &from, "--", file]);
    let out = run(cmd, None).map_err(|e| format!("Couldn't run git: {e}"))?;
    if !out.ok {
        return Err(out.stderr.trim().to_owned());
    }
    Ok(parse_history(&out.stdout, file))
}

fn parse_history(text: &str, file: &str) -> Vec<HistoryEntry> {
    text.split('\u{1}')
        .filter_map(|rec| {
            let mut lines = rec.lines();
            let mut f = lines.next()?.split('\0');
            let (id, author, time, summary) = (f.next()?, f.next()?, f.next()?, f.next().unwrap_or(""));
            let path = lines.map(str::trim).find(|l| !l.is_empty()).unwrap_or(file);
            Some(HistoryEntry {
                id: Oid::from_str(id).ok()?,
                author: author.to_owned(),
                time: time.parse().ok()?,
                summary: summary.to_owned(),
                path: path.to_owned(),
            })
        })
        .collect()
}

#[derive(Debug, Clone)]
pub struct BlameLine {
    pub id: Oid,
    pub author: String,
    pub time: i64,
    pub text: String,
    /// First line of a group of lines from the same commit (the details are written only here).
    pub first: bool,
    /// Where the line is in that commit: the path (another one before a rename) and the line number, from 1.
    pub path: Arc<str>,
    pub line: usize,
    /// The whole message of that commit.
    pub message: Arc<str>,
    /// That commit has no parent, so nothing came before it.
    pub root: bool,
}

/// Content of the file in commit `at` (otherwise HEAD) and the commit that last changed each line.
pub fn blame(repo_path: &Path, file: &str, at: Option<Oid>) -> Result<Vec<BlameLine>, git2::Error> {
    let repo = Repository::open(repo_path)?;
    let commit = match at {
        Some(id) => repo.find_commit(id)?,
        None => repo.head()?.peel_to_commit()?,
    };
    let blob = commit.tree()?.get_path(Path::new(file))?.to_object(&repo)?.peel_to_blob()?;
    let content = String::from_utf8_lossy(blob.content()).into_owned();
    let mut opts = BlameOptions::new();
    opts.newest_commit(commit.id());
    let blame = repo.blame_file(Path::new(file), Some(&mut opts))?;
    let mut out = Vec::new();
    let mut prev = None;
    let mut commits: HashMap<Oid, (Arc<str>, bool)> = HashMap::new();
    let mut paths: HashMap<String, Arc<str>> = HashMap::new();
    for (i, text) in content.lines().enumerate() {
        let Some(h) = blame.get_line(i + 1) else { continue };
        let id = h.final_commit_id();
        let sig = h.final_signature();
        let (author, when) = match &sig {
            Some(s) => (s.name().unwrap_or("").to_owned(), Some(s.when())),
            None => (String::new(), None),
        };
        let (message, root) = commits
            .entry(id)
            .or_insert_with(|| match repo.find_commit(id) {
                Ok(c) => (String::from_utf8_lossy(c.message_bytes()).trim().into(), c.parent_count() == 0),
                Err(_) => ("".into(), false),
            })
            .clone();
        let path = h.path().and_then(Path::to_str).unwrap_or(file);
        let path = paths.entry(path.to_owned()).or_insert_with(|| path.into()).clone();
        out.push(BlameLine {
            id,
            author,
            time: when.map_or(0, |w| w.seconds()),
            text: text.trim_end_matches('\r').to_owned(),
            first: prev != Some(id),
            path,
            line: h.orig_start_line() + (i + 1).saturating_sub(h.final_start_line()),
            message,
            root,
        });
        prev = Some(id);
    }
    Ok(out)
}

/// A file as it was before a commit changed it.
#[derive(Debug, PartialEq)]
pub struct VersionBefore {
    /// The parent that has the file.
    pub commit: Oid,
    /// Its path there; another one if the commit renamed it.
    pub path: String,
    /// Where the line asked for was, from 1; if the commit wrote it, the line it stands in for.
    pub line: usize,
}

/// The version of a file that commit `id` changed, and where `line` of the changed file was in it. `None` if the
/// commit added the file.
pub fn version_before(repo_path: &Path, id: Oid, file: &str, line: usize) -> Result<Option<VersionBefore>, git2::Error> {
    let repo = Repository::open(repo_path)?;
    let commit = repo.find_commit(id)?;
    // Not `parents()`: it leaves out a parent that can't be read, and the file would seem to be new.
    let parents = (0..commit.parent_count()).map(|n| commit.parent(n)).collect::<Result<Vec<_>, _>>()?;
    let tree = commit.tree()?;
    let version = |parent: &Commit, path: String| -> Result<_, git2::Error> {
        let old = parent.tree()?.get_path(Path::new(&path))?.to_object(&repo)?.peel_to_blob()?;
        let new = tree.get_path(Path::new(file))?.to_object(&repo)?.peel_to_blob()?;
        Ok(Some(VersionBefore { commit: parent.id(), path, line: line_before(&old, &new, line)? }))
    };
    for parent in &parents {
        if parent.tree()?.get_path(Path::new(file)).is_ok_and(|e| e.kind() == Some(ObjectType::Blob)) {
            return version(parent, file.to_owned());
        }
    }
    for parent in &parents {
        let mut diff = repo.diff_tree_to_tree(Some(&parent.tree()?), Some(&tree), None)?;
        diff.find_similar(Some(DiffFindOptions::new().renames(true)))?;
        let renamed = diff.deltas().find(|d| d.status() == git2::Delta::Renamed && d.new_file().path() == Some(Path::new(file)));
        if let Some(old) = renamed.and_then(|d| d.old_file().path()?.to_str().map(str::to_owned)) {
            return version(parent, old);
        }
    }
    Ok(None)
}

fn line_before(old: &Blob, new: &Blob, line: usize) -> Result<usize, git2::Error> {
    let patch = Patch::from_blobs(old, None, new, None, Some(DiffOptions::new().context_lines(0)))?;
    let (mut added, mut removed) = (0, 0);
    for i in 0..patch.num_hunks() {
        let (h, _) = patch.hunk(i)?;
        let [old_start, old_lines, new_start, new_lines] = [h.old_start(), h.old_lines(), h.new_start(), h.new_lines()].map(|n| n as usize);
        // A side without lines names the line before it.
        if new_start + new_lines.max(1) <= line {
            (added, removed) = (added + new_lines, removed + old_lines);
        } else if new_lines > 0 && new_start <= line {
            return Ok((old_start + (line - new_start).min(old_lines.saturating_sub(1))).max(1));
        } else {
            break;
        }
    }
    Ok((line + removed).saturating_sub(added).max(1))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_line_is_found_in_the_version_before() {
        let dir = std::env::temp_dir().join(format!("gc-line-before-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let repo = Repository::init_bare(&dir).unwrap();
        let blob = |text: &str| repo.find_blob(repo.blob(text.replace(' ', "\n").as_bytes()).unwrap()).unwrap();
        let before = |old: &str, new: &str, line| line_before(&blob(old), &blob(new), line).unwrap();
        // Added above, removed above, and both.
        assert_eq!(before("a b c d ", "x y a b C d ", 5), 3);
        assert_eq!(before("a b c d ", "x y a b C d ", 6), 4);
        assert_eq!(before("a b c d ", "c D ", 1), 3);
        assert_eq!(before("a b c d ", "c D ", 2), 4);
        // Changes below don't count.
        assert_eq!(before("a b c d ", "a b x y z d ", 2), 2);
        assert_eq!(before("a b c d ", "a b d ", 2), 2);
        // More lines than there were: the last of those they replace. New ones: the line above them.
        assert_eq!(before("a b c d ", "a b x y z d ", 5), 3);
        assert_eq!(before("a b c d ", "a b x c d ", 3), 2);
        assert_eq!(before("a b ", "x a b ", 1), 1);
        assert_eq!(before("", "x y ", 2), 1);
        drop(repo);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn parses_log_with_renames() {
        let id1 = "1111111111111111111111111111111111111111";
        let id2 = "2222222222222222222222222222222222222222";
        let text = format!("\u{1}{id1}\0Ali\0100\0Taşı\n\nyeni.rs\n\u{1}{id2}\0Ayşe\x00200\0İlk\n\neski.rs\n");
        let h = parse_history(&text, "yeni.rs");
        assert_eq!(h.len(), 2);
        assert_eq!((h[0].author.as_str(), h[0].time, h[0].path.as_str()), ("Ali", 100, "yeni.rs"));
        assert_eq!((h[1].summary.as_str(), h[1].path.as_str()), ("İlk", "eski.rs"));
    }
}
