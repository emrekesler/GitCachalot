//! Patch files: save commits as one file that can be sent around, and bring in such a file (or a plain diff).

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};

use git2::{Oid, Repository, RepositoryState};

use crate::cli::{GitEnv, Output};
use crate::fixup::{error, lib, BUSY};
use crate::ops::{short, OpError};

/// Nobody mails patches this large; it is a file picked by mistake.
const MAX_SIZE: u64 = 100 * 1024 * 1024;

const DIRTY: &str = "There are uncommitted changes in the working directory; commit or stash them first.";

/// A patch file as it was read: what is applied is what was shown, even if the file changes afterwards.
#[derive(Clone)]
pub struct PatchFile {
    pub name: String,
    /// Oldest first; empty for a plain diff, which only changes the working directory.
    pub commits: Vec<PatchCommit>,
    pub files: Vec<PatchedFile>,
    data: Vec<u8>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PatchCommit {
    pub summary: String,
    pub author: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PatchedFile {
    pub path: String,
    /// Added and removed lines; `None` for a binary file.
    pub lines: Option<(usize, usize)>,
}

/// Without the content, which can be long.
impl std::fmt::Debug for PatchFile {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PatchFile").field("name", &self.name).field("commits", &self.commits.len()).finish_non_exhaustive()
    }
}

/// Runs git with raw input and returns its raw output: a patch may hold text in any encoding.
fn raw(workdir: &Path, env: &GitEnv, args: &[&str], input: Option<&[u8]>) -> Result<Vec<u8>, OpError> {
    let mut cmd = env.command(workdir, false);
    cmd.args(args);
    let out = crate::cli::run_raw(cmd, input).map_err(|e| error(format!("Couldn't run git: {e}")))?;
    if out.status.success() {
        return Ok(out.stdout);
    }
    let text = |b: &[u8]| String::from_utf8_lossy(b).into_owned();
    Err(error(reason(&Output { ok: false, stdout: text(&out.stdout), stderr: text(&out.stderr) })))
}

/// The lines that say what went wrong; the rest is advice for a terminal that doesn't fit here.
fn reason(out: &Output) -> String {
    let all = format!("{}\n{}", out.stderr, out.stdout);
    let told: Vec<&str> = all.lines().filter(|l| ["error: ", "fatal: ", "CONFLICT "].iter().any(|p| l.starts_with(p))).collect();
    if told.is_empty() { all.trim().to_owned() } else { told.join("\n") }
}

/// Writes these commits (oldest first) to one file in the format of `git format-patch`.
pub(crate) fn save_patch(workdir: &Path, env: &GitEnv, ids: &[Oid], to: &Path) -> Result<String, OpError> {
    let repo = Repository::open(workdir).map_err(lib)?;
    let mut all = Vec::new();
    for &id in ids {
        let commit = repo.find_commit(id).map_err(lib)?;
        if commit.parent_count() > 1 {
            return Err(error("Merge commits can't be saved as a patch."));
        }
        let before = commit.parent(0).ok().map(|p| p.tree_id());
        if before.map_or_else(|| commit.tree().is_ok_and(|t| t.is_empty()), |t| t == commit.tree_id()) {
            return Err(error(format!("No patch was saved: this commit changes no files.\n{}", short(id))));
        }
        // The user's settings for mails and diffs could make a patch that others can't apply.
        let args = [
            "-c", "format.useAutoBase=false", "format-patch", "--stdout", "--no-attach", "--no-thread", "--no-cover-letter", "--no-numbered", "--no-signoff",
            "--no-notes", "--subject-prefix=PATCH", "--binary", "--full-index", "-U3", "--no-color", "--no-ext-diff", "--no-textconv", "--submodule=short",
            "--src-prefix=a/", "--dst-prefix=b/", "-1", &id.to_string(),
        ];
        let patch = raw(workdir, env, &args, None)?;
        if !patch.starts_with(format!("From {id} ").as_bytes()) {
            return Err(error("Git returned an unexpected patch."));
        }
        all.extend(patch);
    }
    // Written only once complete, so that a failure leaves a file being replaced as it was.
    std::fs::write(to, all).map_err(|e| error(format!("Couldn't write the file.\n{}: {e}", to.display())))?;
    Ok(String::new())
}

/// A folder in the git directory that goes away again.
struct Scratch(PathBuf);

impl Scratch {
    fn new(repo: &Repository) -> std::io::Result<Self> {
        static NEXT: AtomicU32 = AtomicU32::new(0);
        let dir = repo.path().join(format!("gc-patch-{}-{}", std::process::id(), NEXT.fetch_add(1, Ordering::Relaxed)));
        std::fs::create_dir_all(&dir)?;
        Ok(Self(dir))
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// Reads a patch file and what is in it, without changing anything.
pub fn read_patch(workdir: &Path, env: &GitEnv, file: &Path) -> Result<PatchFile, String> {
    let shown = |e: std::io::Error| format!("Couldn't read the file.\n{}: {e}", file.display());
    if std::fs::metadata(file).map_err(shown)?.len() > MAX_SIZE {
        return Err("This file is too large to be a patch.".into());
    }
    let data = normalize(std::fs::read(file).map_err(shown)?)?;
    let name = file.file_name().unwrap_or_default().to_string_lossy().into_owned();
    let (commits, diff) = if is_mail(&data) { read_mails(workdir, env, &data).map_err(|e| e.message)? } else { (Vec::new(), data.clone()) };
    let files = files(workdir, env, &diff).map_err(|e| format!("Git can't read a patch from this file.\n{}", e.message))?;
    Ok(PatchFile { name, commits, files, data })
}

/// Removes what editors, browsers and shells add to a patch on its way.
fn normalize(data: Vec<u8>) -> Result<Vec<u8>, String> {
    if data.starts_with(&[0xff, 0xfe]) || data.starts_with(&[0xfe, 0xff]) {
        return Err("This file is UTF-16 text, which git can't read. Windows PowerShell writes it that way with '>'; create the patch with 'git diff --output=file.patch' instead.".into());
    }
    let data = data.strip_prefix(b"\xef\xbb\xbf").map(<[u8]>::to_vec).unwrap_or(data);
    // Git ends the header lines with LF, also when the files in the patch have CRLF. With CRLF here, the whole
    // file was converted, and files that really have CRLF now have one CR too many.
    let first = data.split(|&b| b == b'\n').next().unwrap_or_default();
    if !first.ends_with(b"\r") {
        return Ok(data);
    }
    let mut out = Vec::with_capacity(data.len());
    for (i, &b) in data.iter().enumerate() {
        if !(b == b'\r' && data.get(i + 1) == Some(&b'\n')) {
            out.push(b);
        }
    }
    Ok(out)
}

/// Whether it holds commits as mails (`git format-patch`, `.patch` on GitHub) and not just a diff.
fn is_mail(data: &[u8]) -> bool {
    if data.starts_with(b"From ") {
        return true;
    }
    let head: Vec<&[u8]> = data.split(|&b| b == b'\n').take_while(|l| !l.is_empty()).take(200).collect();
    let has = |key: &str| head.iter().any(|l| l.len() > key.len() && l[..key.len()].eq_ignore_ascii_case(key.as_bytes()));
    has("From: ") && has("Subject: ")
}

/// The commits in the mails, and all their diffs one after another.
fn read_mails(workdir: &Path, env: &GitEnv, data: &[u8]) -> Result<(Vec<PatchCommit>, Vec<u8>), OpError> {
    let io = |e: std::io::Error| error(e.to_string());
    let repo = Repository::open(workdir).map_err(lib)?;
    let dir = Scratch::new(&repo).map_err(io)?;
    let path = |name: &str| dir.0.join(name).to_string_lossy().into_owned();
    raw(workdir, env, &["mailsplit", "-d6", "-b", "--keep-cr", &format!("-o{}", dir.0.display())], Some(data))?;
    let (message, patch) = (path("message"), path("patch"));
    let (mut commits, mut diffs) = (Vec::new(), Vec::new());
    for n in 1.. {
        let mail = path(&format!("{n:06}"));
        if !Path::new(&mail).exists() {
            break;
        }
        let info = raw(workdir, env, &["mailinfo", "-b", "--no-scissors", &message, &patch], Some(&std::fs::read(mail).map_err(io)?))?;
        let info = String::from_utf8_lossy(&info);
        let field = |key: &str| info.lines().find_map(|l| l.strip_prefix(key)).unwrap_or_default().trim().to_owned();
        commits.push(PatchCommit { summary: field("Subject:"), author: field("Author:") });
        diffs.extend(std::fs::read(&patch).map_err(io)?);
    }
    if commits.is_empty() {
        return Err(error("Git can't read a patch from this file."));
    }
    Ok((commits, diffs))
}

/// The files the diff touches, each once.
fn files(workdir: &Path, env: &GitEnv, diff: &[u8]) -> Result<Vec<PatchedFile>, OpError> {
    let out = raw(workdir, env, &["apply", "--numstat", "-z", "-"], Some(diff))?;
    let mut files: Vec<PatchedFile> = Vec::new();
    for entry in String::from_utf8_lossy(&out).split('\0') {
        let mut parts = entry.splitn(3, '\t');
        let (Some(added), Some(removed), Some(path)) = (parts.next(), parts.next(), parts.next()) else { continue };
        let lines = added.parse().ok().zip(removed.parse().ok());
        match files.iter_mut().find(|f| f.path == path) {
            Some(f) => f.lines = f.lines.zip(lines).map(|((a, r), (a2, r2)): ((usize, usize), (usize, usize))| (a + a2, r + r2)),
            None => files.push(PatchedFile { path: path.to_owned(), lines }),
        }
    }
    Ok(files)
}

/// Adds the commits of the patch to the checked-out branch or, for a plain diff, changes the files without a
/// commit. All or nothing: when a part doesn't fit, everything is as it was before.
pub(crate) fn apply_patch(workdir: &Path, env: &GitEnv, patch: &PatchFile) -> Result<String, OpError> {
    let repo = Repository::open(workdir).map_err(lib)?;
    let index = repo.index().map_err(lib)?;
    if repo.state() != RepositoryState::Clean || index.has_conflicts() {
        return Err(error(BUSY));
    }
    // The three-way merge of `git am` writes over ignored files without asking.
    for f in &patch.files {
        if index.get_path(Path::new(&f.path), 0).is_none()
            && let Some(taken) = in_the_way(workdir, &f.path)
        {
            return Err(error(format!("Nothing was changed: the patch would write over a file that git doesn't track. Move it away first.\n{taken}")));
        }
    }
    let failed = |e: OpError| error(format!("Nothing was changed: git couldn't apply the patch.\n{}", e.message));
    if patch.commits.is_empty() {
        let apply = |more: &[&str]| raw(workdir, env, &[&["apply", "--whitespace=nowarn"], more, &["-"]].concat(), Some(&patch.data));
        apply(&["--check"]).map_err(failed)?;
        // It fits, so what can still fail is writing, for example to a file another program holds.
        apply(&[]).map_err(|e| error(format!("Not all files could be written; check your changes.\n{}", e.message)))?;
        return Ok(String::new());
    }

    // `git am --abort` puts the files back as they were in the commit.
    let clean = || raw(workdir, env, &["status", "--porcelain", "--untracked-files=no"], None).map(|s| s.is_empty());
    if !clean()? {
        return Err(error(DIRTY));
    }
    let head = || Repository::open(workdir).ok().and_then(|r| r.head().ok()?.target());
    let before = head();
    let args = ["am", "--3way", "--keep-non-patch", "--keep-cr", "--no-scissors", "--whitespace=nowarn"];
    if let Err(e) = raw(workdir, env, &args, Some(&patch.data)) {
        let running = || Repository::open(workdir).map_or(true, |r| r.state() != RepositoryState::Clean);
        let abort = if running() { raw(workdir, env, &["am", "--abort"], None).err() } else { None };
        if running() || head() != before || !clean().unwrap_or(false) {
            let abort = abort.map(|a| a.message).unwrap_or_default();
            return Err(error(format!("The patch stopped halfway and couldn't be taken back. Check the files, or run 'git am --abort' in a terminal.\n{}\n{abort}", e.message)));
        }
        return Err(failed(e));
    }
    if head() == before {
        return Err(error("Nothing was changed: the branch already has the changes in this patch."));
    }
    Ok(String::new())
}

/// What already is where this file has to go: something of that name, or a file in place of one of its folders.
fn in_the_way(workdir: &Path, path: &str) -> Option<String> {
    let full = workdir.join(path);
    if full.symlink_metadata().is_ok() {
        return Some(path.to_owned());
    }
    let folders = Path::new(path).ancestors().skip(1).filter(|p| !p.as_os_str().is_empty());
    folders.map(|p| (p, workdir.join(p))).find(|(_, p)| p.symlink_metadata().is_ok_and(|m| !m.is_dir())).map(|(p, _)| p.to_string_lossy().into_owned())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{init_repo, ref_state, run_op, Op};
    use std::sync::Arc;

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
        /// `work` with one commit (`a.txt`, ten lines) and `other`, a clone of it.
        fn new(name: &str) -> Self {
            let dir = std::env::temp_dir().join(format!("gc-patch-{name}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&dir);
            std::fs::create_dir_all(dir.join("work")).unwrap();
            let f = Self { dir, env: GitEnv { identity: Some(("Me".into(), "me@example.com".into())), ..GitEnv::default() } };
            init_repo(&f.dir.join("work"), &f.env).unwrap();
            f.configure("work");
            f.write("work", "a.txt", (1..=10).map(|i| format!("line {i}\n")).collect::<String>().as_bytes());
            f.write("work", ".gitignore", b"*.log\n");
            f.commit("work", "First");
            // Set while cloning: Git for Windows would already write the files with CRLF.
            f.git(".", &["clone", "-q", "-c", "core.autocrlf=false", "work", "other"]);
            f.configure("other");
            f
        }

        fn configure(&self, repo: &str) {
            for (k, v) in [("core.autocrlf", "false"), ("commit.gpgsign", "false")] {
                self.git(repo, &["config", k, v]);
            }
        }

        fn path(&self, name: &str) -> PathBuf {
            self.dir.join(name)
        }

        fn git(&self, repo: &str, args: &[&str]) -> String {
            String::from_utf8_lossy(&raw(&self.path(repo), &self.env, args, None).unwrap()).trim_end().to_owned()
        }

        fn write(&self, repo: &str, file: &str, text: &[u8]) {
            std::fs::write(self.path(repo).join(file), text).unwrap();
        }

        fn read(&self, repo: &str, file: &str) -> Vec<u8> {
            std::fs::read(self.path(repo).join(file)).unwrap()
        }

        fn commit(&self, repo: &str, message: &str) -> Oid {
            self.git(repo, &["add", "-A"]);
            self.git(repo, &["commit", "-q", "--allow-empty", "--author=Ayşe <ayse@example.com>", "-m", message]);
            Oid::from_str(&self.git(repo, &["rev-parse", "HEAD"])).unwrap()
        }

        fn save(&self, ids: &[Oid]) -> Result<PathBuf, String> {
            let to = self.path("x.patch");
            run_op(&self.path("work"), &self.env, &Op::SavePatch { ids: ids.to_vec(), to: to.clone() }).map(|_| to).map_err(|e| e.message)
        }

        fn open(&self, file: &Path) -> Result<PatchFile, String> {
            read_patch(&self.path("other"), &self.env, file)
        }

        fn apply(&self, patch: &PatchFile) -> Result<String, String> {
            run_op(&self.path("other"), &self.env, &Op::ApplyPatchFile(Arc::new(patch.clone()))).map_err(|e| e.message)
        }

        /// What must be the same after a refusal.
        fn state(&self) -> (String, String, bool) {
            (self.git("other", &["rev-parse", "HEAD"]), self.git("other", &["status", "--porcelain"]), self.path("other/.git/rebase-apply").exists())
        }
    }

    #[test]
    fn commits_arrive_as_they_were() {
        let f = Fixture::new("round-trip");
        // Settings that would make a patch others can't read.
        for (k, v) in [("diff.noprefix", "true"), ("format.attach", "x"), ("format.coverLetter", "true"), ("format.useAutoBase", "true"), ("format.signOff", "true"), ("diff.context", "0"), ("color.ui", "always")] {
            f.git("work", &["config", k, v]);
        }
        f.write("work", "ş [1].bin", &[0, 159, 146, 150, 13, 10]);
        f.write("work", "crlf.txt", b"one\r\ntwo\r\n");
        f.write("work", "latin.txt", b"caf\xe9\n");
        let one = f.commit("work", "[ui] Düğmeyi taşı\n\nBirinci satır.\n\nİkinci.");
        f.write("work", "crlf.txt", b"one\r\nthree\r\n");
        let two = f.commit("work", "Second");

        let patch = f.open(&f.save(&[one, two]).unwrap()).unwrap();
        let commit = |s: &str| PatchCommit { summary: s.into(), author: "Ayşe".into() };
        assert_eq!(patch.commits, [commit("[ui] Düğmeyi taşı"), commit("Second")]);
        assert!(patch.files.contains(&PatchedFile { path: "crlf.txt".into(), lines: Some((3, 1)) }), "{:?}", patch.files);
        assert!(patch.files.contains(&PatchedFile { path: "ş [1].bin".into(), lines: None }), "{:?}", patch.files);
        assert!(!std::fs::read_dir(f.path("other/.git")).unwrap().flatten().any(|e| e.file_name().to_string_lossy().starts_with("gc-patch")));

        f.apply(&patch).unwrap();
        let log = |repo: &str| f.git(repo, &["log", "--format=%an %ae %at %B %T"]);
        assert_eq!(log("other"), log("work"));
        assert_eq!(f.git("other", &["log", "-1", "--format=%cn"]), "Me");
        assert_eq!(f.state().1, "");
        let before = f.state();
        f.apply(&patch).unwrap_err();
        assert_eq!(f.state(), before);
    }

    #[test]
    fn the_first_commit_fits_an_empty_repository() {
        let f = Fixture::new("root");
        let first = Oid::from_str(&f.git("work", &["rev-parse", "HEAD"])).unwrap();
        let file = f.save(&[first]).unwrap();
        std::fs::create_dir_all(f.path("empty")).unwrap();
        init_repo(&f.path("empty"), &f.env).unwrap();
        f.configure("empty");
        let patch = read_patch(&f.path("empty"), &f.env, &file).unwrap();
        run_op(&f.path("empty"), &f.env, &Op::ApplyPatchFile(Arc::new(patch))).unwrap();
        assert_eq!(f.git("empty", &["rev-parse", "HEAD^{tree}"]), f.git("work", &["rev-parse", "HEAD^{tree}"]));
    }

    #[test]
    fn what_a_patch_cannot_hold_is_not_saved() {
        let f = Fixture::new("save-refused");
        let empty = f.commit("work", "Nothing");
        std::fs::write(f.path("x.patch"), "mine").unwrap();
        assert!(f.save(&[empty]).unwrap_err().contains("changes no files"));
        f.git("work", &["switch", "-qc", "side", "HEAD~1"]);
        f.write("work", "s.txt", b"s\n");
        f.commit("work", "Side");
        f.git("work", &["merge", "-q", "--no-ff", "-m", "Merge", empty.to_string().as_str()]);
        let merge = Oid::from_str(&f.git("work", &["rev-parse", "HEAD"])).unwrap();
        assert!(f.save(&[merge]).unwrap_err().contains("Merge commits"));
        assert_eq!(std::fs::read(f.path("x.patch")).unwrap(), b"mine", "the old file is still there");
        let to = f.path("missing/x.patch");
        let good = Oid::from_str(&f.git("work", &["rev-parse", "HEAD^1"])).unwrap();
        assert!(run_op(&f.path("work"), &f.env, &Op::SavePatch { ids: vec![good], to }).unwrap_err().message.starts_with("Couldn't write the file."));
    }

    #[test]
    fn commits_that_do_not_fit_change_nothing() {
        let f = Fixture::new("all-or-nothing");
        f.write("work", "new.txt", b"new\n");
        let one = f.commit("work", "Fits");
        f.write("work", "a.txt", b"theirs\n");
        let two = f.commit("work", "Conflicts");
        let patch = f.open(&f.save(&[one, two]).unwrap()).unwrap();
        f.write("other", "a.txt", b"ours\n");
        f.commit("other", "Ours");
        f.write("other", "notes.txt", b"untracked\n");
        let before = f.state();
        let e = f.apply(&patch).unwrap_err();
        assert!(e.starts_with("Nothing was changed: git couldn't apply the patch") && !e.contains("git am"), "{e}");
        assert_eq!(f.state(), before);
        assert_eq!((f.read("other", "a.txt"), f.read("other", "notes.txt")), (b"ours\n".to_vec(), b"untracked\n".to_vec()));

        // Uncommitted work stands in the way of commits.
        f.write("other", "a.txt", b"unsaved\n");
        assert_eq!(f.apply(&patch).unwrap_err(), DIRTY);
        assert_eq!(f.read("other", "a.txt"), b"unsaved\n");
    }

    #[test]
    fn untracked_and_ignored_files_are_not_overwritten() {
        let f = Fixture::new("in-the-way");
        f.write("work", "debug.log", b"theirs\n");
        std::fs::create_dir(f.path("work/out")).unwrap();
        f.write("work", "out/x.txt", b"x\n");
        f.git("work", &["add", "-f", "debug.log"]);
        let id = f.commit("work", "Add files");
        let patch = f.open(&f.save(&[id]).unwrap()).unwrap();
        f.write("other", "debug.log", b"mine\n");
        let before = f.state();
        assert!(f.apply(&patch).unwrap_err().ends_with("Move it away first.\ndebug.log"));
        assert_eq!((f.state(), f.read("other", "debug.log")), (before, b"mine\n".to_vec()));
        std::fs::remove_file(f.path("other/debug.log")).unwrap();
        f.write("other", "out", b"mine\n");
        assert!(f.apply(&patch).unwrap_err().ends_with("\nout"));
        assert_eq!(f.read("other", "out"), b"mine\n");
        std::fs::remove_file(f.path("other/out")).unwrap();
        f.apply(&patch).unwrap();
        assert!(f.apply(&patch).unwrap_err().contains("already has the changes"));
    }

    #[test]
    fn a_plain_diff_changes_only_the_files() {
        let f = Fixture::new("diff");
        let text = String::from_utf8(f.read("work", "a.txt")).unwrap();
        f.write("work", "a.txt", text.replace("line 9\n", "line nine\n").as_bytes());
        let diff = f.git("work", &["diff"]) + "\n";
        let file = f.path("x.diff");
        // As a browser or an editor on Windows may leave it.
        std::fs::write(&file, format!("\u{feff}{}", diff.replace('\n', "\r\n"))).unwrap();
        let patch = f.open(&file).unwrap();
        assert!(patch.commits.is_empty());
        assert_eq!(patch.files, [PatchedFile { path: "a.txt".into(), lines: Some((1, 1)) }]);
        // Other uncommitted changes, in the same file too, stay.
        f.write("other", "a.txt", text.replace("line 1\n", "line one\n").as_bytes());
        let head = f.state().0;
        f.apply(&patch).unwrap();
        assert_eq!(String::from_utf8(f.read("other", "a.txt")).unwrap(), text.replace("line 1\n", "line one\n").replace("line 9\n", "line nine\n"));
        assert_eq!(f.state(), (head, " M a.txt".into(), false));
        assert!(f.apply(&patch).unwrap_err().contains("patch does not apply"));
        assert!(!Op::ApplyPatchFile(Arc::new(patch)).undoable());
    }

    #[test]
    fn a_mail_with_windows_line_ends_keeps_the_files_as_they_are() {
        let f = Fixture::new("crlf-mail");
        f.write("work", "win.txt", b"one\r\n");
        f.write("work", "unix.txt", b"one\n");
        let id = f.commit("work", "Both");
        let file = f.save(&[id]).unwrap();
        let text = std::fs::read_to_string(&file).unwrap();
        std::fs::write(&file, text.replace('\n', "\r\n")).unwrap();
        f.apply(&f.open(&file).unwrap()).unwrap();
        assert_eq!((f.read("other", "win.txt"), f.read("other", "unix.txt")), (b"one\r\n".to_vec(), b"one\n".to_vec()));
    }

    /// The usual setting on Windows: LF in the commits, CRLF in the working directory.
    #[test]
    fn patches_fit_files_checked_out_with_crlf() {
        let f = Fixture::new("autocrlf");
        f.git("other", &["config", "core.autocrlf", "true"]);
        std::fs::remove_file(f.path("other/a.txt")).unwrap();
        f.git("other", &["checkout", "--", "a.txt"]);
        let text = String::from_utf8(f.read("work", "a.txt")).unwrap();
        assert_eq!(f.read("other", "a.txt"), text.replace('\n', "\r\n").as_bytes());
        f.write("work", "a.txt", text.replace("line 2\n", "line two\n").as_bytes());
        let id = f.commit("work", "Two");
        f.write("work", "a.txt", text.replace("line 2\n", "line two\n").replace("line 9\n", "line nine\n").as_bytes());
        std::fs::write(f.path("x.diff"), f.git("work", &["diff"]) + "\n").unwrap();
        f.apply(&f.open(&f.save(&[id]).unwrap()).unwrap()).unwrap();
        assert_eq!(f.state().1, "");
        assert_eq!(f.git("other", &["rev-parse", "HEAD^{tree}"]), f.git("work", &["rev-parse", "HEAD^{tree}"]));
        f.apply(&f.open(&f.path("x.diff")).unwrap()).unwrap();
        assert_eq!(f.git("other", &["diff", "--numstat"]), "1\t1\ta.txt");
    }

    #[cfg(unix)]
    #[test]
    fn a_patch_that_cannot_be_taken_back_is_not_called_unchanged() {
        use std::os::unix::fs::PermissionsExt;
        let f = Fixture::new("stuck");
        f.write("work", "new.txt", b"new\n");
        let id = f.commit("work", "New");
        let patch = f.open(&f.save(&[id]).unwrap()).unwrap();
        let hook = f.path("other/.git/hooks/pre-applypatch");
        std::fs::create_dir_all(hook.parent().unwrap()).unwrap();
        // As if another program held the index when the patch is taken back.
        std::fs::write(&hook, "#!/bin/sh\ntouch .git/index.lock\nexit 1\n").unwrap();
        std::fs::set_permissions(&hook, std::fs::Permissions::from_mode(0o755)).unwrap();
        let e = f.apply(&patch).unwrap_err();
        assert!(e.starts_with("The patch stopped halfway") && e.contains("index.lock"), "{e}");
    }

    #[test]
    fn other_files_and_a_busy_repository_are_refused() {
        let f = Fixture::new("refused");
        let open = |data: &[u8]| {
            std::fs::write(f.path("x.patch"), data).unwrap();
            f.open(&f.path("x.patch")).unwrap_err()
        };
        assert!(open(b"just text\n").starts_with("Git can't read a patch from this file."));
        assert!(open(b"").starts_with("Git can't read a patch from this file."));
        assert!(open(b"\xff\xfed\0i\0f\0f\0").contains("UTF-16"));
        assert!(f.open(&f.path("missing")).unwrap_err().starts_with("Couldn't read the file."));

        f.write("work", "new.txt", b"new\n");
        let id = f.commit("work", "New");
        let patch = f.open(&f.save(&[id]).unwrap()).unwrap();
        let start = ref_state(&f.path("other")).unwrap().head.unwrap();
        f.git("other", &["switch", "-qc", "side"]);
        f.write("other", "s.txt", b"s\n");
        f.commit("other", "Side");
        f.git("other", &["switch", "-q", &start]);
        f.git("other", &["merge", "-q", "--no-ff", "--no-commit", "side"]);
        assert_eq!(f.apply(&patch).unwrap_err(), BUSY);
        assert!(f.path("other/.git/MERGE_HEAD").exists());
    }
}
