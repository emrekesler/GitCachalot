//! Stash only the staged changes; unstaged changes and untracked files stay as they are.
//!
//! `git stash push --staged` (Git 2.35+) is not used on purpose: when it can't take the staged changes out of a
//! file that has unstaged ones too, it fails after it has already added the entry to the list. Here the files
//! without the staged changes are worked out first, so a refusal changes nothing.

use std::fs;
use std::path::Path;

use git2::{Index, IndexEntry, IndexTime, MergeFileInput, Oid, Repository, RepositoryState, Tree};

use crate::cli::GitEnv;
use crate::fixup::{error, lib, Git, BUSY};
use crate::ops::{chunks, git_on_files, short, OpError};

/// A file in a tree: its mode and content.
type Version = Option<(i32, Oid)>;

const BLOB: i32 = 0o100_644;
const EXECUTABLE: i32 = 0o100_755;
const SUBMODULE: i32 = 0o160_000;

fn refused(why: &str, path: &str) -> OpError {
    error(format!("{why}\n{path}"))
}

/// Moves everything that is staged to a single stash entry. The entry is written before any file is changed.
pub(crate) fn push_staged(workdir: &Path, env: &GitEnv, message: Option<&str>) -> Result<String, OpError> {
    let git = Git(workdir, env);
    let repo = Repository::open(workdir).map_err(lib)?;
    if repo.state() != RepositoryState::Clean || repo.index().map_err(lib)?.has_conflicts() {
        return Err(error(BUSY));
    }
    let head = repo.head().and_then(|h| h.peel_to_commit()).map_err(lib)?;
    let head_tree = head.tree().map_err(lib)?;
    let tree = |id: &str| Oid::from_str(id).and_then(|id| repo.find_tree(id)).map_err(lib);
    // Also stops here while another git process holds the index, before anything is written.
    let staged = tree(&git.run(&["write-tree"], &[], None)?)?;
    let (head_id, head_tree_id, staged_id) = (head.id().to_string(), head_tree.id().to_string(), staged.id().to_string());
    // A rename is a deletion and an addition.
    let list = git.run(&["diff-tree", "-r", "--no-renames", "--name-only", "-z", &head_tree_id, &staged_id], &[], None)?;
    let paths: Vec<String> = list.split('\0').filter(|p| !p.is_empty()).map(str::to_owned).collect();
    if paths.is_empty() {
        return Err(error("There are no staged changes."));
    }
    let ignore_case = repo.config().and_then(|c| c.get_bool("core.ignorecase")).unwrap_or(false);
    check_paths(workdir, &paths, &head_tree, &staged, ignore_case)?;

    let on_disk = tree(&working_versions(&repo, &git, &staged_id, &paths)?)?;
    // What each file is to become: as it is on disk, without what is staged.
    let mut target = Index::new().map_err(lib)?;
    target.read_tree(&on_disk).map_err(lib)?;
    let mut changed = Vec::new();
    for path in &paths {
        let (base, ours, theirs) = (version(&staged, path), version(&on_disk, path), version(&head_tree, path));
        // Popping such an entry would delete the file from the disk.
        if base.is_none() && ours.is_some() {
            return Err(refused("Nothing was changed: git no longer tracks this file, but it is still on your disk. A stash can't keep that; unstage it first.", path));
        }
        let new = without_staged(&repo, base, ours, theirs)?.ok_or_else(|| {
            refused("Nothing was changed: this file also has unstaged changes that can't be separated from the staged ones. Stage or unstage all of its changes.", path)
        })?;
        if new == ours {
            continue;
        }
        match new {
            Some((mode, id)) => target.add(&entry(path, mode, id)).map_err(lib)?,
            None => target.remove(Path::new(path), 0).map_err(lib)?,
        }
        changed.push((path.clone(), new.is_none()));
    }
    let target = target.write_tree_to(&repo).map_err(lib)?;

    // The same format as git's: the parents of the entry are HEAD and what was in the index.
    let branch = git.run(&["symbolic-ref", "--short", "-q", "HEAD"], &[], None).unwrap_or_else(|_| "(no branch)".into());
    let at = format!("{branch}: {} {}", short(head.id()), head.summary().ok().flatten().unwrap_or_default());
    let message = message.map_or_else(|| format!("WIP on {at}"), |m| format!("On {branch}: {m}"));
    let index = git.run(&["commit-tree", &staged_id, "-p", &head_id, "-m", &format!("index on {at}")], &[], None)?;
    let stash = git.run(&["commit-tree", &staged_id, "-p", &head_id, "-p", &index, "-m", &message], &[], None)?;
    git.run(&["stash", "store", "-m", &message, &stash], &[], None)?;

    let half = |why: &str| error(format!("The staged changes are in the stash list, but they couldn't be taken out of all files. Nothing is lost; check the files.\n{why}"));
    // The files first: git only deletes those it still finds in the index.
    let files: Vec<String> = changed.iter().map(|(p, _)| p.clone()).collect();
    git_on_files(workdir, env, &["restore", &format!("--source={target}"), "--worktree"], &files).map_err(|e| half(&e.message))?;
    git_on_files(workdir, env, &["restore", &format!("--source={head_id}"), "--staged"], &paths).map_err(|e| half(&e.message))?;
    // Git only warns about a file it can't delete, for example because another program has it open.
    match changed.iter().find(|(p, deleted)| *deleted && fs::symlink_metadata(workdir.join(p)).is_ok()) {
        Some((path, _)) => Err(half(path)),
        None => Ok(String::new()),
    }
}

/// Refuses what can't be put back without a risk for something else on disk.
fn check_paths(workdir: &Path, paths: &[String], head: &Tree, staged: &Tree, ignore_case: bool) -> Result<(), OpError> {
    let mut seen = std::collections::HashSet::new();
    for path in paths {
        if path.contains(char::REPLACEMENT_CHARACTER) {
            return Err(refused("Nothing was changed: the name of a staged file isn't stored as UTF-8.", path));
        }
        if [head, staged].into_iter().any(|t| version(t, path).is_some_and(|(mode, _)| mode == SUBMODULE)) {
            return Err(refused("Nothing was changed: a staged submodule can't be stashed. Unstage it first.", path));
        }
        // On Windows and macOS both names are the same file.
        if ignore_case && !seen.insert(path.to_lowercase()) {
            return Err(refused("Nothing was changed: a staged rename changes only upper and lower case, which can't be stashed here. Commit it instead.", path));
        }
        // Git would replace a file where a folder has to be, and the other way round, whatever is in there.
        let is_dir = |p: &Path| fs::symlink_metadata(workdir.join(p)).ok().map(|m| m.is_dir());
        let target = Path::new(path);
        let mut folders = target.ancestors().skip(1).filter(|p| !p.as_os_str().is_empty());
        if is_dir(target) == Some(true) || folders.any(|p| is_dir(p) == Some(false)) {
            return Err(refused("A file and a folder are in each other's way at this path; move it first.", path));
        }
    }
    Ok(())
}

/// The tree with what is staged, except that these files are as they are on disk. The index isn't touched.
fn working_versions(repo: &Repository, git: &Git, staged: &str, paths: &[String]) -> Result<String, OpError> {
    let tmp = repo.path().join("gc-stash-index");
    let _ = fs::remove_file(&tmp);
    let tree = (|| {
        let file = tmp.to_str().ok_or_else(|| error("The path of the repository isn't valid Unicode."))?;
        let vars = [("GIT_INDEX_FILE", file)];
        git.run(&["read-tree", staged], &vars, None)?;
        for part in chunks(paths) {
            let args: Vec<&str> = ["update-index", "--add", "--remove", "--"].into_iter().chain(part.iter().map(String::as_str)).collect();
            git.run(&args, &vars, None)?;
        }
        git.run(&["write-tree"], &vars, None)
    })();
    let _ = fs::remove_file(&tmp);
    tree
}

fn version(tree: &Tree, path: &str) -> Version {
    tree.get_path(Path::new(path)).ok().map(|e| (e.filemode(), e.id()))
}

fn entry(path: &str, mode: i32, id: Oid) -> IndexEntry {
    let zero = IndexTime::new(0, 0);
    IndexEntry { ctime: zero, mtime: zero, dev: 0, ino: 0, mode: mode as u32, uid: 0, gid: 0, file_size: 0, id, flags: 0, flags_extended: 0, path: path.into() }
}

/// Takes the change from `head` to `staged` back out of `disk`; `None` if the unstaged changes are in the way.
fn without_staged(repo: &Repository, staged: Version, disk: Version, head: Version) -> Result<Option<Version>, OpError> {
    if disk == staged || disk == head {
        return Ok(Some(head));
    }
    let (Some(s), Some(d), Some(h)) = (staged, disk, head) else { return Ok(None) };
    if [s, d, h].iter().any(|(mode, _)| ![BLOB, EXECUTABLE].contains(mode)) {
        return Ok(None);
    }
    let blob = |(_, id): (i32, Oid)| repo.find_blob(id).map_err(lib);
    let blobs = [blob(s)?, blob(d)?, blob(h)?];
    let mode = if d.0 == s.0 { h.0 } else { d.0 };
    // Not `merge_trees`: a merge driver such as `union` would mix both versions instead of reporting a conflict.
    let id = if d.1 == s.1 {
        h.1
    } else if h.1 == s.1 || h.1 == d.1 {
        d.1
    } else if blobs.iter().any(git2::Blob::is_binary) {
        return Ok(None);
    } else {
        let [base, ours, theirs] = blobs.each_ref().map(|b| {
            let mut input = MergeFileInput::new();
            input.content(b.content());
            input
        });
        let merged = git2::merge_file(&base, &ours, &theirs, None).map_err(lib)?;
        if !merged.is_automergeable() {
            return Ok(None);
        }
        repo.blob(merged.content()).map_err(lib)?
    };
    Ok(Some(Some((mode, id))))
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use super::*;
    use crate::{load, run_op, Op};

    struct Fixture {
        dir: PathBuf,
        env: GitEnv,
    }

    const LINES: &str = "1\n2\n3\n4\n5\n6\n";

    impl Fixture {
        fn empty(name: &str) -> Self {
            let dir = std::env::temp_dir().join(format!("gc-stash-staged-{name}-{}", std::process::id()));
            let _ = fs::remove_dir_all(&dir);
            Repository::init(&dir).unwrap().config().unwrap().set_bool("core.autocrlf", false).unwrap();
            Fixture { dir, env: GitEnv { identity: Some(("t".into(), "t@example.com".into())), ..GitEnv::default() } }
        }

        /// A repository with `a.txt` (six lines), `b.txt` and `sub/a[1].txt` committed.
        fn new(name: &str) -> Self {
            let f = Self::empty(name);
            for (p, text) in [("a.txt", LINES), ("b.txt", "b\n"), ("sub/a[1].txt", "one\n"), ("sub/a1.txt", "glob\n")] {
                f.write(p, text);
            }
            f.commit("first");
            f
        }

        fn write(&self, path: &str, text: &str) {
            fs::create_dir_all(self.dir.join(path).parent().unwrap()).unwrap();
            fs::write(self.dir.join(path), text).unwrap();
        }

        fn read(&self, path: &str) -> String {
            fs::read_to_string(self.dir.join(path)).unwrap()
        }

        fn git(&self, args: &[&str]) -> String {
            Git(&self.dir, &self.env).run(args, &[], None).unwrap()
        }

        fn commit(&self, message: &str) {
            self.git(&["add", "-A"]);
            self.git(&["commit", "-q", "-m", message]);
        }

        fn status(&self) -> String {
            self.git(&["status", "--porcelain", "--untracked-files=all"])
        }

        fn stash(&self) -> Result<String, OpError> {
            run_op(&self.dir, &self.env, &Op::StashStaged { message: None })
        }

        /// The stash is refused; neither the index, the files nor the list change.
        fn refuses(&self, reason: &str) {
            let state = || (self.git(&["write-tree"]), self.status(), self.git(&["diff", "--binary"]), self.git(&["stash", "list"]));
            let before = state();
            let e = self.stash().unwrap_err().message;
            assert!(e.contains(reason), "{e}");
            assert_eq!(state(), before);
            assert!(!self.dir.join(".git/gc-stash-index").exists());
        }
    }

    impl Drop for Fixture {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.dir);
        }
    }

    #[test]
    fn leaves_unstaged_changes_and_untracked_files() {
        let f = Fixture::new("basic");
        f.write("a.txt", "staged\n2\n3\n4\n5\n6\n");
        f.write("sub/a[1].txt", "staged\n");
        f.write("new/dir/n.txt", "new\n");
        f.git(&["add", "-A"]);
        // In the same file as a staged change, in another one, and in a file whose name the pattern `a[1].txt` matches.
        f.write("a.txt", "staged\n2\n3\n4\n5\nunstaged\n");
        f.write("b.txt", "unstaged\n");
        f.write("sub/a1.txt", "unstaged\n");
        f.write("untracked.txt", "untracked\n");

        run_op(&f.dir, &f.env, &Op::StashStaged { message: Some("half".into()) }).unwrap();
        assert_eq!(f.read("a.txt"), "1\n2\n3\n4\n5\nunstaged\n");
        assert_eq!(f.read("sub/a[1].txt"), "one\n");
        assert!(!f.dir.join("new").exists(), "empty folders go too");
        assert_eq!(f.status(), " M a.txt\n M b.txt\n M sub/a1.txt\n?? untracked.txt");
        assert!(f.git(&["stash", "list"]).ends_with(": half"));
        assert_eq!(f.git(&["show", "stash@{0}:a.txt"]), "staged\n2\n3\n4\n5\n6");
        let snap = load(&f.dir, 100).unwrap();
        let files = crate::commit_details(&f.dir, snap.stashes[0].id).unwrap().files;
        assert_eq!(files.iter().map(|c| c.path.as_str()).collect::<Vec<_>>(), ["a.txt", "new/dir/n.txt", "sub/a[1].txt"]);

        // Committing the rest and popping gives everything back.
        f.commit("rest");
        run_op(&f.dir, &f.env, &Op::StashPop(0, snap.stashes[0].id)).unwrap();
        assert_eq!(f.read("a.txt"), "staged\n2\n3\n4\n5\nunstaged\n");
        assert_eq!((f.read("sub/a[1].txt"), f.read("new/dir/n.txt")), ("staged\n".into(), "new\n".into()));
        assert_eq!(f.git(&["stash", "list"]), "");
    }

    #[test]
    fn puts_renamed_and_deleted_files_back() {
        let f = Fixture::new("rename");
        f.git(&["mv", "a.txt", "moved.txt"]);
        f.git(&["rm", "-q", "b.txt"]);
        let before = f.status();
        f.stash().unwrap();
        assert_eq!(f.status(), "");
        assert_eq!((f.read("a.txt"), f.read("b.txt")), (LINES.into(), "b\n".into()));
        assert!(!f.dir.join("moved.txt").exists());
        assert!(f.git(&["stash", "list"]).contains("WIP on "));
        f.git(&["stash", "pop", "-q", "--index"]);
        assert_eq!(f.status(), before);
    }

    #[test]
    fn keeps_the_line_endings_on_disk() {
        let f = Fixture::new("crlf");
        f.git(&["config", "core.autocrlf", "true"]);
        f.write("a.txt", "staged\r\n2\r\n3\r\n4\r\n5\r\n6\r\n");
        f.git(&["add", "a.txt"]);
        f.write("a.txt", "staged\r\n2\r\n3\r\n4\r\n5\r\nunstaged\r\n");
        f.stash().unwrap();
        assert_eq!(f.read("a.txt"), "1\r\n2\r\n3\r\n4\r\n5\r\nunstaged\r\n");
    }

    #[test]
    fn refuses_what_it_cannot_separate() {
        let f = Fixture::new("overlap");
        f.refuses("no staged changes");
        f.write("b.txt", "staged\n");
        f.write("a.txt", "staged\n2\n3\n4\n5\n6\n");
        f.git(&["add", "-A"]);
        f.write("a.txt", "staged, then edited\n2\n3\n4\n5\n6\n");
        f.refuses("a.txt");
        // Such a merge driver would write both versions of the line into the file.
        f.write(".git/info/attributes", "*.txt merge=union\n");
        f.refuses("can't be separated");
        // A new file that was edited after it was staged.
        f.git(&["reset", "-q", "--hard"]);
        f.write("new.txt", "staged\n");
        f.git(&["add", "-A"]);
        f.write("new.txt", "edited\n");
        f.refuses("new.txt");
        // Binary content is never merged.
        f.git(&["reset", "-q", "--hard"]);
        f.write("bin", "\0\n1\n2\n3\n");
        f.commit("binary");
        f.write("bin", "\0staged\n1\n2\n3\n");
        f.git(&["add", "-A"]);
        f.write("bin", "\0staged\n1\n2\nedited\n");
        f.refuses("bin");
    }

    /// Files git knows nothing about must survive.
    #[test]
    fn never_overwrites_untracked_files() {
        let f = Fixture::new("untracked");
        // No longer tracked: popping the stash would delete it from the disk, edited or not.
        f.git(&["rm", "-q", "--cached", "b.txt"]);
        f.refuses("no longer tracks this file");
        f.write("b.txt", "edited since\n");
        f.refuses("no longer tracks this file");
        // A file where the deleted file's folder was.
        f.git(&["reset", "-q", "--hard"]);
        f.git(&["rm", "-q", "-r", "sub"]);
        f.write("sub", "mine\n");
        f.refuses("each other's way");
        assert_eq!(f.read("sub"), "mine\n");
        // A folder where the deleted file was.
        fs::remove_file(f.dir.join("sub")).unwrap();
        f.git(&["reset", "-q", "--hard"]);
        f.git(&["rm", "-q", "b.txt"]);
        f.write("b.txt/mine", "mine\n");
        f.refuses("each other's way");
        assert_eq!(f.read("b.txt/mine"), "mine\n");
    }

    #[test]
    fn refuses_in_special_states() {
        let f = Fixture::empty("states");
        f.write("a.txt", LINES);
        f.git(&["add", "-A"]);
        assert!(f.stash().is_err(), "no commit yet");
        assert_eq!(f.status(), "A  a.txt");
        f.commit("first");
        // Only the letter case of a name changes, on a disk that ignores it.
        f.git(&["config", "core.ignorecase", "true"]);
        f.git(&["mv", "-f", "a.txt", "A.txt"]);
        f.refuses("upper and lower case");
        f.git(&["reset", "-q", "--hard"]);
        // Another git process is at work.
        f.write("a.txt", "staged\n");
        f.git(&["add", "-A"]);
        f.write(".git/index.lock", "");
        assert!(f.stash().unwrap_err().message.contains("index.lock"));
        fs::remove_file(f.dir.join(".git/index.lock")).unwrap();
        assert_eq!((f.status(), f.read("a.txt"), f.git(&["stash", "list"])), ("M  a.txt".into(), "staged\n".into(), String::new()));
        f.git(&["reset", "-q", "--hard"]);
        // A submodule.
        let head = f.git(&["rev-parse", "HEAD"]);
        f.git(&["update-index", "--add", "--cacheinfo", &format!("160000,{head},module")]);
        f.refuses("submodule");
        f.git(&["reset", "-q", "--hard"]);
        // In the middle of a merge.
        f.git(&["switch", "-q", "-c", "side"]);
        f.write("side.txt", "side\n");
        f.commit("side");
        f.git(&["switch", "-q", "-"]);
        f.git(&["merge", "-q", "--no-ff", "--no-commit", "side"]);
        f.refuses("in progress");
    }

    #[test]
    fn works_detached_and_in_a_linked_worktree() {
        let f = Fixture::new("worktree");
        let dir = f.dir.join("linked ğ");
        f.git(&["worktree", "add", "-q", "--detach", dir.to_str().unwrap()]);
        let w = Fixture { dir, env: f.env.clone() };
        w.write("b.txt", "staged\n");
        w.git(&["add", "-A"]);
        w.stash().unwrap();
        assert_eq!((w.status(), w.read("b.txt")), (String::new(), "b\n".into()));
        assert!(w.git(&["stash", "list"]).contains("WIP on (no branch)"));
    }
}
