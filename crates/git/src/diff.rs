use std::path::Path;

use git2::{Commit, Delta, Diff, DiffOptions, Oid, Patch, Repository};

use crate::{Change, FileChange};

/// Diff'in neye göre alınacağı.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DiffSource {
    /// Commit'in ilk ebeveynine göre değişikliği.
    Commit(Oid),
    /// Birden çok commit'in birleşik değişikliği: `from` ağacından (`None`: boş) `to`'ya.
    Range { from: Option<Oid>, to: Oid },
    /// Unstaged: index → çalışma dizini.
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
    /// Kısmi stage için konum: kaçıncı hunk, hunk içindeki kaçıncı ' '/'+'/'-' satırı.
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
    /// Ham unified patch (kısmi stage/discard için). UTF-8 değilse `None`.
    pub patch: Option<String>,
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

/// Bir aralığın değişen dosyaları ve satır sayıları.
#[derive(Debug, Clone, Default)]
pub struct Changes {
    pub files: Vec<FileChange>,
    pub additions: usize,
    pub deletions: usize,
}

/// `from` commit'inden (`None`: boş ağaç) `to` commit'ine birleşik değişiklik.
pub fn range_changes(path: &Path, from: Option<Oid>, to: Oid) -> Result<Changes, git2::Error> {
    let repo = Repository::open(path)?;
    let from_tree = from.map(|id| repo.find_commit(id).and_then(|c| c.tree())).transpose()?;
    let to_tree = repo.find_commit(to)?.tree()?;
    changes(repo.diff_tree_to_tree(from_tree.as_ref(), Some(&to_tree), None)?)
}

/// Commit'in ilk ebeveynine göre diff'i. Stash'te untracked dosyalar üçüncü ebeveynde durur; onlar da eklenir.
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

fn changes(mut diff: Diff) -> Result<Changes, git2::Error> {
    diff.find_similar(None)?;
    let files = diff
        .deltas()
        .map(|d| FileChange {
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
        })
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

/// Tek dosyanın diff'i. `full_file` = GitKraken'deki "File View" (tüm dosya bağlamıyla).
pub fn file_diff(path: &Path, source: DiffSource, file: &str, full_file: bool) -> Result<FileDiff, git2::Error> {
    diff_of(path, source, file, full_file, false)
}

/// `file_diff`'in boşluk farklarını yok sayan hali (`git diff -w`). `patch` hep `None`: görünen
/// satırlar gerçek farkla örtüşmediği için kısmi stage/discard bu görünümden yapılmaz.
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
        DiffSource::WorkTree => repo.diff_index_to_workdir(None, Some(&mut opts))?,
        DiffSource::Index => {
            let head_tree = repo.head().ok().and_then(|h| h.peel_to_tree().ok());
            repo.diff_tree_to_index(head_tree.as_ref(), None, Some(&mut opts))?
        }
    };

    let mut out = FileDiff::default();
    for i in 0..diff.deltas().len() {
        let Some(mut patch) = Patch::from_diff(&diff, i)? else {
            out.binary = true;
            continue;
        };
        if patch.delta().flags().is_binary() {
            out.binary = true;
            continue;
        }
        // shortcut: UTF-8 olmayan dosyalarda kısmi stage kapalı; gerekirse patch bayt olarak işlenmeli.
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
                    _ => continue, // "\ No newline at end of file" vb.
                };
                // shortcut: içerik UTF-8 varsayılıyor; diğer encoding'ler için chardetng + encoding_rs eklenmeli.
                let text = String::from_utf8_lossy(line.content())
                    .trim_end_matches(['\n', '\r'])
                    .replace('\t', "    ");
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

/// Yan yana (split) görünümün bir satırı. `None` taraf = taralı boşluk.
#[derive(Debug, Clone)]
pub enum SplitRow {
    /// (hunk sırası, başlık)
    Header(usize, String),
    Pair(Option<Line>, Option<Line>),
}

/// Silinen/eklenen blokları yan yana hizalar: ardışık silmeler soldaki, eklemeler sağdaki
/// satırlarla eşlenir; fazlası diğer tarafta boşlukla dengelenir.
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

/// Ham patch'ten yalnızca seçilen değişiklikleri içeren patch üretir (`git add -p` mantığı);
/// `git apply --recount` ile uygulanmalı (başlıktaki sayılar güncellenmez).
/// `keep(hunk, idx)`: o satır dahil mi (idx yalnız ' ', '+', '-' satırlarını sayar, `Line::idx` ile aynı).
/// `reverse`: patch ters uygulanacaksa (unstage/discard). Seçilmeyen değişiklik ileri yönde
/// '+' ise atılır, '-' ise bağlama döner; ters yönde tam tersi. Hiç değişiklik kalmazsa `None`.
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
            out.push_str(line); // dosya başlığı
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
                let existing = if reverse { "+" } else { "-" }; // hedefte zaten bulunan taraf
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
            // "\ No newline at end of file": ait olduğu satırla birlikte kalır ya da gider.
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
            binary: false,
            patch: None,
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
        };
        let rows = split_rows(&diff);
        let shape: Vec<(bool, bool)> = rows
            .iter()
            .filter_map(|r| match r {
                SplitRow::Pair(a, b) => Some((a.is_some(), b.is_some())),
                SplitRow::Header(..) => None,
            })
            .collect();
        // a | b↔B1 | (boş)↔B2 | c | d↔(boş)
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
        write("indent.txt", "a\n    b  \nc\n");
        write("mixed.txt", "a\n    b\nC\n");

        let changed = |fd: &FileDiff| -> Vec<(LineKind, String)> {
            let lines = fd.hunks.iter().flat_map(|h| &h.lines);
            lines.filter(|l| l.kind != LineKind::Context).map(|l| (l.kind, l.text.clone())).collect()
        };
        for full_file in [false, true] {
            let plain = file_diff(&dir, DiffSource::WorkTree, "indent.txt", full_file).unwrap();
            assert_eq!(changed(&plain).len(), 2);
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
    fn partial_patch_keeps_only_selected_lines() {
        // Yalnız 1. hunk'ın "+B" satırı (idx 2) seçili, ileri yön: "-b" bağlama döner, 2. hunk atılır.
        let p = partial_patch(PATCH, false, |h, i| h == 0 && i == 2).unwrap();
        assert_eq!(p, "diff --git a/f b/f\n--- a/f\n+++ b/f\n@@ -1,3 +1,3 @@\n a\n b\n+B\n c\n");
        // Ters yön (unstage/discard): seçilmeyen "+B" bağlama döner, "-b" atılır.
        let r = partial_patch(PATCH, true, |h, i| h == 0 && i == 1).unwrap();
        assert!(r.contains("\n-b\n B\n c\n") && !r.contains("+B"));
        // "\ No newline" işareti ait olduğu satırla kalır ya da onunla birlikte atılır.
        let both = partial_patch(PATCH, false, |h, i| h == 1 && i > 0).unwrap();
        assert!(both.ends_with("\n-y\n\\ No newline at end of file\n+Y\n\\ No newline at end of file\n"));
        let del_only = partial_patch(PATCH, false, |h, i| h == 1 && i == 1).unwrap();
        assert!(del_only.ends_with("@@ -9,2 +9,2 @@\n x\n-y\n\\ No newline at end of file\n"));
        assert_eq!(partial_patch(PATCH, false, |_, _| false), None);
    }
}
