use std::path::Path;

use git2::{Commit, Delta, Diff, DiffDelta, DiffOptions, Oid, Patch, Repository};

use crate::{Change, FileChange};

/// What the diff is taken against.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DiffSource {
    /// The change of a commit against its first parent.
    Commit(Oid),
    /// Combined change of several commits: from the tree of `from` (`None`: empty) to that of `to`.
    Range { from: Option<Oid>, to: Oid },
    /// From a commit to the files as they are now, whether committed, staged or neither.
    Since(Oid),
    /// Unstaged: index → working directory.
    WorkTree,
    /// Staged: HEAD → index.
    Index,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LineKind {
    Context,
    Add,
    Del,
}

#[derive(Debug, Clone)]
pub struct Line {
    pub kind: LineKind,
    pub old_no: Option<u32>,
    pub new_no: Option<u32>,
    pub text: String,
    /// Position for partial staging: which hunk, and which ' '/'+'/'-' line within the hunk.
    pub hunk: usize,
    pub idx: usize,
}

#[derive(Debug, Clone)]
pub struct Hunk {
    pub header: String,
    pub lines: Vec<Line>,
}

#[derive(Debug, Clone, Default)]
pub struct FileDiff {
    pub binary: bool,
    pub hunks: Vec<Hunk>,
    /// Raw unified patch (for partial stage/discard). `None` if it isn't UTF-8.
    pub patch: Option<String>,
    /// The two versions of a binary file; `None` where the file doesn't exist.
    pub old: Option<BinarySide>,
    pub new: Option<BinarySide>,
}

#[derive(Debug, Clone)]
pub struct CommitDetails {
    pub id: Oid,
    pub message: String,
    pub author: String,
    pub email: String,
    pub time: i64,
    pub parents: Vec<Oid>,
    pub files: Vec<FileChange>,
    pub additions: usize,
    pub deletions: usize,
}

/// Files larger than this are not read for the image preview.
const MAX_IMAGE_BYTES: u64 = 64 * 1024 * 1024;

/// One version of a binary file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BinarySide {
    pub size: u64,
    /// `None`: too large to read.
    pub data: Option<Vec<u8>>,
}

/// Changed files of a range and their line counts.
#[derive(Debug, Clone, Default)]
pub struct Changes {
    pub files: Vec<FileChange>,
    pub additions: usize,
    pub deletions: usize,
}

/// Combined change from commit `from` (`None`: empty tree) to commit `to`.
pub fn range_changes(path: &Path, from: Option<Oid>, to: Oid) -> Result<Changes, git2::Error> {
    let repo = Repository::open(path)?;
    let from_tree = from.map(|id| repo.find_commit(id).and_then(|c| c.tree())).transpose()?;
    let to_tree = repo.find_commit(to)?.tree()?;
    changes(repo.diff_tree_to_tree(from_tree.as_ref(), Some(&to_tree), None)?)
}

/// Diff of a commit against its first parent. A stash keeps untracked files in its third parent; they are added too.
fn commit_diff<'r>(repo: &'r Repository, c: &Commit, mut opts: Option<&mut DiffOptions>) -> Result<Diff<'r>, git2::Error> {
    let parent_tree = match c.parent_count() {
        0 => None,
        _ => Some(c.parent(0)?.tree()?),
    };
    let mut diff = repo.diff_tree_to_tree(parent_tree.as_ref(), Some(&c.tree()?), opts.as_deref_mut())?;
    if c.parent_count() == 3 {
        let untracked = c.parent(2)?;
        if untracked.parent_count() == 0 && untracked.message_bytes().starts_with(b"untracked files on ") {
            diff.merge(&repo.diff_tree_to_tree(None, Some(&untracked.tree()?), opts)?)?;
        }
    }
    Ok(diff)
}

pub(crate) fn file_change(d: &DiffDelta) -> FileChange {
    FileChange {
        path: d
            .new_file()
            .path()
            .or(d.old_file().path())
            .map(|p| p.to_string_lossy().replace('\\', "/"))
            .unwrap_or_default(),
        change: match d.status() {
            Delta::Added | Delta::Copied | Delta::Untracked => Change::Added,
            Delta::Deleted => Change::Deleted,
            Delta::Renamed => Change::Renamed,
            Delta::Conflicted => Change::Conflicted,
            _ => Change::Modified,
        },
    }
}

fn changes(mut diff: Diff) -> Result<Changes, git2::Error> {
    diff.find_similar(None)?;
    let files = diff
        .deltas()
        .map(|d| file_change(&d))
        .collect();
    let stats = diff.stats()?;
    Ok(Changes { files, additions: stats.insertions(), deletions: stats.deletions() })
}

pub fn commit_details(path: &Path, id: Oid) -> Result<CommitDetails, git2::Error> {
    let repo = Repository::open(path)?;
    let c = repo.find_commit(id)?;
    let Changes { files, additions, deletions } = changes(commit_diff(&repo, &c, None)?)?;
    let author = c.author();
    Ok(CommitDetails {
        id,
        message: c.message().unwrap_or("").to_owned(),
        author: author.name().unwrap_or("").to_owned(),
        email: author.email().unwrap_or("").to_owned(),
        time: c.time().seconds(),
        parents: c.parent_ids().collect(),
        files,
        additions,
        deletions,
    })
}

/// Diff of a single file. `full_file` = GitKraken's "File View" (with the whole file as context).
pub fn file_diff(path: &Path, source: DiffSource, file: &str, full_file: bool) -> Result<FileDiff, git2::Error> {
    diff_of(path, source, file, full_file, false)
}

/// `file_diff` ignoring whitespace differences (`git diff -w`). `patch` is always `None`: the lines shown don't match
/// the real difference, so partial stage/discard isn't done from this view.
pub fn file_diff_ignoring_whitespace(path: &Path, source: DiffSource, file: &str, full_file: bool) -> Result<FileDiff, git2::Error> {
    diff_of(path, source, file, full_file, true)
}

fn diff_of(path: &Path, source: DiffSource, file: &str, full_file: bool, ignore_ws: bool) -> Result<FileDiff, git2::Error> {
    let repo = Repository::open(path)?;
    let mut opts = DiffOptions::new();
    opts.pathspec(file)
        .disable_pathspec_match(true)
        .context_lines(if full_file { 1_000_000 } else { 3 })
        .ignore_whitespace(ignore_ws)
        .include_untracked(true)
        .recurse_untracked_dirs(true)
        .show_untracked_content(true);
    let diff = match source {
        DiffSource::Commit(id) => commit_diff(&repo, &repo.find_commit(id)?, Some(&mut opts))?,
        DiffSource::Range { from, to } => {
            let from_tree = from.map(|id| repo.find_commit(id).and_then(|c| c.tree())).transpose()?;
            repo.diff_tree_to_tree(from_tree.as_ref(), Some(&repo.find_commit(to)?.tree()?), Some(&mut opts))?
        }
        DiffSource::Since(id) => crate::since::file_since(&repo, &repo.find_commit(id)?.tree()?, file, &mut opts)?,
        DiffSource::WorkTree => repo.diff_index_to_workdir(None, Some(&mut opts))?,
        DiffSource::Index => {
            let head_tree = repo.head().ok().and_then(|h| h.peel_to_tree().ok());
            repo.diff_tree_to_index(head_tree.as_ref(), None, Some(&mut opts))?
        }
    };

    let mut out = FileDiff::default();
    for i in 0..diff.deltas().len() {
        let Some(mut patch) = Patch::from_diff(&diff, i)?.filter(|p| !p.delta().flags().is_binary()) else {
            out.binary = true;
            if let Some(delta) = diff.get_delta(i) {
                // A file replaced by another kind of entry comes as two deltas, each with one side.
                let committed = matches!(source, DiffSource::Commit(_) | DiffSource::Range { .. } | DiffSource::Index);
                out.old = out.old.or(binary_side(&repo, &delta.old_file(), false)?);
                out.new = out.new.or(binary_side(&repo, &delta.new_file(), !committed)?);
            }
            continue;
        };
        // shortcut: partial staging is off for files that aren't UTF-8; if needed, the patch must be handled as
        // bytes.
        out.patch = if ignore_ws { None } else { patch.to_buf().ok().and_then(|b| b.as_str().ok().map(str::to_owned)) };
        for h in 0..patch.num_hunks() {
            let (hunk, n) = patch.hunk(h)?;
            let mut lines = Vec::with_capacity(n);
            for l in 0..n {
                let line = patch.line_in_hunk(h, l)?;
                let kind = match line.origin() {
                    '+' => LineKind::Add,
                    '-' => LineKind::Del,
                    ' ' => LineKind::Context,
                    _ => continue, // "\ No newline at end of file" etc.
                };
                // shortcut: the content is assumed to be UTF-8; for other encodings add chardetng + encoding_rs.
                let text = String::from_utf8_lossy(line.content()).trim_end_matches(['\n', '\r']).to_owned();
                let idx = lines.len();
                lines.push(Line { kind, old_no: line.old_lineno(), new_no: line.new_lineno(), text, hunk: h, idx });
            }
            out.hunks.push(Hunk {
                header: String::from_utf8_lossy(hunk.header()).trim_end().to_owned(),
                lines,
            });
        }
    }
    Ok(out)
}

/// Reads one version of a binary file, from the working directory or from the repository.
fn binary_side(repo: &Repository, file: &git2::DiffFile, on_disk: bool) -> Result<Option<BinarySide>, git2::Error> {
    use git2::FileMode;
    if !matches!(file.mode(), FileMode::Blob | FileMode::BlobGroupWritable | FileMode::BlobExecutable) {
        return Ok(None);
    }
    if on_disk {
        let (Some(root), Some(path)) = (repo.workdir(), file.path()) else { return Ok(None) };
        let path = root.join(path);
        let read = || {
            let size = std::fs::metadata(&path)?.len();
            let data = if size > MAX_IMAGE_BYTES { None } else { Some(std::fs::read(&path)?) };
            Ok(Some(BinarySide { size, data }))
        };
        return read().map_err(|e: std::io::Error| git2::Error::from_str(&format!("{}: {e}", path.display())));
    }
    let size = repo.odb()?.read_header(file.id())?.0 as u64;
    let data = if size > MAX_IMAGE_BYTES { None } else { Some(repo.find_blob(file.id())?.content().to_vec()) };
    Ok(Some(BinarySide { size, data }))
}

/// One row of the side-by-side (split) view. A `None` side = hatched gap.
#[derive(Debug, Clone)]
pub enum SplitRow {
    /// (hunk index, header)
    Header(usize, String),
    Pair(Option<Line>, Option<Line>),
}

/// Aligns deleted/added blocks side by side: consecutive deletions on the left are paired with the additions on the
/// right; any surplus is balanced with gaps on the other side.
pub fn split_rows(diff: &FileDiff) -> Vec<SplitRow> {
    let mut rows = Vec::new();
    for (h, hunk) in diff.hunks.iter().enumerate() {
        rows.push(SplitRow::Header(h, hunk.header.clone()));
        let (mut dels, mut adds): (Vec<&Line>, Vec<&Line>) = (Vec::new(), Vec::new());
        let flush = |rows: &mut Vec<SplitRow>, dels: &mut Vec<&Line>, adds: &mut Vec<&Line>| {
            for i in 0..dels.len().max(adds.len()) {
                rows.push(SplitRow::Pair(dels.get(i).map(|l| (*l).clone()), adds.get(i).map(|l| (*l).clone())));
            }
            dels.clear();
            adds.clear();
        };
        for line in &hunk.lines {
            match line.kind {
                LineKind::Del => dels.push(line),
                LineKind::Add => adds.push(line),
                LineKind::Context => {
                    flush(&mut rows, &mut dels, &mut adds);
                    rows.push(SplitRow::Pair(Some(line.clone()), Some(line.clone())));
                }
            }
        }
        flush(&mut rows, &mut dels, &mut adds);
    }
    rows
}

/// Builds a patch with only the selected changes from the raw patch (the logic of `git add -p`); must be applied with
/// `git apply --recount` (the counts in the header aren't updated).
/// `keep(hunk, idx)`: whether that line is included (idx counts only ' ', '+', '-' lines, the same as `Line::idx`).
/// `reverse`: whether the patch will be applied in reverse (unstage/discard). Going forward, an unselected '+' is
/// dropped and an unselected '-' becomes context; in reverse it is the other way round. `None` if no change is left.
pub fn partial_patch(patch: &str, reverse: bool, keep: impl Fn(usize, usize) -> bool) -> Option<String> {
    let mut out = String::new();
    let (mut hunk, mut idx): (Option<usize>, usize) = (None, 0);
    let (mut body, mut changed, mut any) = (String::new(), false, false);
    let mut last_kept = true;
    let mut flush = |out: &mut String, body: &mut String, changed: &mut bool| {
        if *changed {
            out.push_str(body);
            any = true;
        }
        body.clear();
        *changed = false;
    };
    for line in patch.split_inclusive('\n') {
        if line.starts_with("@@") {
            flush(&mut out, &mut body, &mut changed);
            hunk = Some(hunk.map_or(0, |h| h + 1));
            idx = 0;
            body.push_str(line);
            continue;
        }
        let Some(h) = hunk else {
            out.push_str(line); // file header
            continue;
        };
        let (first, rest) = line.split_at(line.chars().next().map_or(0, char::len_utf8));
        match first {
            " " => {
                body.push_str(line);
                last_kept = true;
                idx += 1;
            }
            "+" | "-" => {
                let selected = keep(h, idx);
                idx += 1;
                let existing = if reverse { "+" } else { "-" }; // the side that is already in the target
                if selected {
                    body.push_str(line);
                    changed = true;
                    last_kept = true;
                } else if first == existing {
                    body.push(' ');
                    body.push_str(rest);
                    last_kept = true;
                } else {
                    last_kept = false;
                }
            }
            // "\ No newline at end of file": stays or goes together with the line it belongs to.
            _ => {
                if last_kept {
                    body.push_str(line);
                }
            }
        }
    }
    flush(&mut out, &mut body, &mut changed);
    any.then_some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn l(kind: LineKind, text: &str) -> Line {
        Line { kind, old_no: None, new_no: None, text: text.into(), hunk: 0, idx: 0 }
    }

    #[test]
    fn split_pairs_deletes_with_adds_and_pads_the_rest() {
        let diff = FileDiff {
            hunks: vec![Hunk {
                header: "@@".into(),
                lines: vec![
                    l(LineKind::Context, "a"),
                    l(LineKind::Del, "b"),
                    l(LineKind::Add, "B1"),
                    l(LineKind::Add, "B2"),
                    l(LineKind::Context, "c"),
                    l(LineKind::Del, "d"),
                ],
            }],
            ..Default::default()
        };
        let rows = split_rows(&diff);
        let shape: Vec<(bool, bool)> = rows
            .iter()
            .filter_map(|r| match r {
                SplitRow::Pair(a, b) => Some((a.is_some(), b.is_some())),
                SplitRow::Header(..) => None,
            })
            .collect();
        // a | b↔B1 | (empty)↔B2 | c | d↔(empty)
        assert_eq!(shape, vec![(true, true), (true, true), (false, true), (true, true), (true, false)]);
    }

    const PATCH: &str = "diff --git a/f b/f\n--- a/f\n+++ b/f\n@@ -1,3 +1,3 @@\n a\n-b\n+B\n c\n@@ -9,2 +9,2 @@\n x\n-y\n\\ No newline at end of file\n+Y\n\\ No newline at end of file\n";

    #[test]
    fn ignoring_whitespace_hides_only_whitespace_changes() {
        let dir = std::env::temp_dir().join(format!("gc-ignore-ws-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let repo = Repository::init(&dir).unwrap();
        let write = |name: &str, text: &str| std::fs::write(dir.join(name), text).unwrap();
        let mut index = repo.index().unwrap();
        for name in ["indent.txt", "mixed.txt"] {
            write(name, "a\nb\nc\n");
            index.add_path(Path::new(name)).unwrap();
        }
        index.write().unwrap();
        write("indent.txt", "a\n\tb  \nc\n");
        write("mixed.txt", "a\n    b\nC\n");

        let changed = |fd: &FileDiff| -> Vec<(LineKind, String)> {
            let lines = fd.hunks.iter().flat_map(|h| &h.lines);
            lines.filter(|l| l.kind != LineKind::Context).map(|l| (l.kind, l.text.clone())).collect()
        };
        for full_file in [false, true] {
            let plain = file_diff(&dir, DiffSource::WorkTree, "indent.txt", full_file).unwrap();
            assert_eq!(changed(&plain), [(LineKind::Del, "b".to_owned()), (LineKind::Add, "\tb  ".to_owned())], "tabs stay tabs");
            assert!(plain.patch.is_some());
            let fd = file_diff_ignoring_whitespace(&dir, DiffSource::WorkTree, "indent.txt", full_file).unwrap();
            assert!(changed(&fd).is_empty() && !fd.binary);

            let fd = file_diff_ignoring_whitespace(&dir, DiffSource::WorkTree, "mixed.txt", full_file).unwrap();
            assert_eq!(changed(&fd), [(LineKind::Del, "c".to_owned()), (LineKind::Add, "C".to_owned())]);
            assert!(fd.patch.is_none());
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn reads_both_versions_of_a_binary_file() {
        let dir = std::env::temp_dir().join(format!("gc-binary-sides-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let repo = Repository::init(&dir).unwrap();
        // A name that is also a pattern, which must not be taken for one.
        let name = "görsel [1].bin";
        let commit = |parent: Option<Oid>, content: Option<&[u8]>| {
            let mut index = repo.index().unwrap();
            match content {
                Some(c) => {
                    std::fs::write(dir.join(name), c).unwrap();
                    index.add_path(Path::new(name)).unwrap();
                }
                None => index.remove_path(Path::new(name)).unwrap(),
            }
            index.write().unwrap();
            let tree = repo.find_tree(index.write_tree().unwrap()).unwrap();
            let who = git2::Signature::now("t", "t@example.com").unwrap();
            let parent = parent.map(|p| repo.find_commit(p).unwrap());
            repo.commit(Some("HEAD"), &who, &who, "c", &tree, &parent.iter().collect::<Vec<_>>()).unwrap()
        };
        let side = |c: &[u8]| Some(BinarySide { size: c.len() as u64, data: Some(c.to_vec()) });
        let sides = |source| {
            let fd = file_diff(&dir, source, name, false).unwrap();
            assert!(fd.binary && fd.hunks.is_empty());
            let ws = file_diff_ignoring_whitespace(&dir, source, name, true).unwrap();
            assert_eq!((&ws.old, &ws.new), (&fd.old, &fd.new));
            (fd.old, fd.new)
        };
        assert!(!file_diff(&dir, DiffSource::WorkTree, name, false).unwrap().binary);

        std::fs::write(dir.join(name), b"\0one").unwrap();
        assert_eq!(sides(DiffSource::WorkTree), (None, side(b"\0one")), "untracked");
        let first = commit(None, Some(b"\0one"));
        let second = commit(Some(first), Some(b"\0two"));
        assert_eq!(sides(DiffSource::Commit(first)), (None, side(b"\0one")));
        assert_eq!(sides(DiffSource::Commit(second)), (side(b"\0one"), side(b"\0two")));
        assert_eq!(sides(DiffSource::Range { from: Some(first), to: second }), (side(b"\0one"), side(b"\0two")));

        // Staged, then changed again: each diff shows its own version.
        std::fs::write(dir.join(name), b"\0three").unwrap();
        let mut index = repo.index().unwrap();
        index.add_path(Path::new(name)).unwrap();
        index.write().unwrap();
        std::fs::write(dir.join(name), b"\0four!").unwrap();
        assert_eq!(sides(DiffSource::Index), (side(b"\0two"), side(b"\0three")));
        assert_eq!(sides(DiffSource::WorkTree), (side(b"\0three"), side(b"\0four!")));

        // Too large to read: only the size is known.
        std::fs::File::options().write(true).open(dir.join(name)).unwrap().set_len(MAX_IMAGE_BYTES + 1).unwrap();
        assert_eq!(sides(DiffSource::WorkTree).1, Some(BinarySide { size: MAX_IMAGE_BYTES + 1, data: None }));

        std::fs::remove_file(dir.join(name)).unwrap();
        assert_eq!(sides(DiffSource::WorkTree), (side(b"\0three"), None));
        let third = commit(Some(second), None);
        assert_eq!(sides(DiffSource::Commit(third)), (side(b"\0two"), None));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn partial_patch_keeps_only_selected_lines() {
        // Only the "+B" line of hunk 1 (idx 2) is selected, forward: "-b" becomes context, hunk 2 is dropped.
        let p = partial_patch(PATCH, false, |h, i| h == 0 && i == 2).unwrap();
        assert_eq!(p, "diff --git a/f b/f\n--- a/f\n+++ b/f\n@@ -1,3 +1,3 @@\n a\n b\n+B\n c\n");
        // Reverse (unstage/discard): the unselected "+B" becomes context, "-b" is dropped.
        let r = partial_patch(PATCH, true, |h, i| h == 0 && i == 1).unwrap();
        assert!(r.contains("\n-b\n B\n c\n") && !r.contains("+B"));
        // The "\ No newline" marker stays with the line it belongs to or is dropped together with it.
        let both = partial_patch(PATCH, false, |h, i| h == 1 && i > 0).unwrap();
        assert!(both.ends_with("\n-y\n\\ No newline at end of file\n+Y\n\\ No newline at end of file\n"));
        let del_only = partial_patch(PATCH, false, |h, i| h == 1 && i == 1).unwrap();
        assert!(del_only.ends_with("@@ -9,2 +9,2 @@\n x\n-y\n\\ No newline at end of file\n"));
        assert_eq!(partial_patch(PATCH, false, |_, _| false), None);
    }
}
