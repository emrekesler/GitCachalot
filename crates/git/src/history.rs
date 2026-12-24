//! File history (following renames) and blame.

use std::path::Path;

use git2::{BlameOptions, Oid, Repository};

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
    for (i, text) in content.lines().enumerate() {
        let Some(h) = blame.get_line(i + 1) else { continue };
        let id = h.final_commit_id();
        let sig = h.final_signature();
        let (author, when) = match &sig {
            Some(s) => (s.name().unwrap_or("").to_owned(), Some(s.when())),
            None => (String::new(), None),
        };
        out.push(BlameLine {
            id,
            author,
            time: when.map_or(0, |w| w.seconds()),
            text: text.trim_end_matches('\r').to_owned(),
            first: prev != Some(id),
        });
        prev = Some(id);
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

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
