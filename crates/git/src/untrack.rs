//! Stop tracking a file or a folder without deleting it (`git rm --cached`), optionally adding it to `.gitignore`.
//! Only the index and `.gitignore` change; the user commits the result.

use std::path::Path;

use crate::cli::GitEnv;
use crate::discard::stdout;
use crate::ignore::{append_ignore, ignore_patterns};
use crate::ops::{git, OpError};

/// What stopping to track `path` would do, to show before asking.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UntrackInfo {
    pub path: String,
    /// Number of tracked files if `path` is a folder.
    pub folder: Option<usize>,
    /// An ignore rule already covers everything that would be untracked.
    pub ignored: bool,
    /// The `.gitignore` rule for exactly this path; `None` if one can't be written.
    pub pattern: Option<String>,
}

fn error(message: &str) -> OpError {
    OpError { message: message.into(), rejected: false }
}

/// Refuses, without changing anything, whatever `untrack` couldn't do completely.
pub fn untrack_info(repo: &Path, env: &GitEnv, path: &str) -> Result<UntrackInfo, OpError> {
    let list = stdout(repo, env, &["--literal-pathspecs", "ls-files", "-s", "-v", "-z", "--", path])?;
    let (mut files, mut folder) = (0, false);
    // "<tag> <mode> <sha> <stage>\t<path>"
    for (meta, name) in list.split('\0').filter_map(|l| l.split_once('\t')) {
        let fields: Vec<&str> = meta.split(' ').collect();
        if fields.last() != Some(&"0") {
            return Err(error("Resolve the conflicts or finish the operation in progress first."));
        }
        if fields.get(1) == Some(&"160000") {
            return Err(error("A submodule can't be untracked here; nothing changed."));
        }
        // Git would leave these tracked and untrack the rest.
        if fields.first().is_some_and(|tag| tag.eq_ignore_ascii_case("s")) {
            return Err(error("Some of these files are left out of the working directory (sparse checkout or skip-worktree); nothing changed."));
        }
        files += 1;
        folder |= name != path;
    }
    if files == 0 {
        return Err(error("Git doesn't track this path in the checked-out branch; nothing changed."));
    }
    // A dry run makes the same checks as the real one.
    remove(repo, env, path, true)?;
    let rule_for = if folder { format!("{path}/") } else { path.to_owned() };
    // `.gitignore` can't be the place for a rule about itself: it is staged together with the rule.
    let pattern = if path == ".gitignore" { None } else { ignore_patterns(&rule_for).into_iter().next() };
    Ok(UntrackInfo { path: path.into(), folder: folder.then_some(files), ignored: ignored(repo, env, path)? == files, pattern })
}

fn remove(repo: &Path, env: &GitEnv, path: &str, dry_run: bool) -> Result<String, OpError> {
    let mut args = vec!["--literal-pathspecs", "rm", "-r", "--cached", "--quiet"];
    if dry_run {
        args.push("--dry-run");
    }
    args.extend(["--", path]);
    // Never `--force`: git refuses when the staged version exists nowhere else.
    git(repo, env, false, &args, &[], None).map_err(|e| {
        if e.message.contains("staged content different") {
            error("Some staged changes would be lost, because the file was changed again after staging. Commit or unstage them first; nothing changed.")
        } else {
            e
        }
    })
}

/// How many of the tracked files at `path` an ignore rule covers.
fn ignored(repo: &Path, env: &GitEnv, path: &str) -> Result<usize, OpError> {
    let list = stdout(repo, env, &["--literal-pathspecs", "ls-files", "--cached", "--ignored", "--exclude-standard", "-z", "--", path])?;
    Ok(list.split('\0').filter(|p| !p.is_empty()).count())
}

/// `ignore`: the rule to add to `.gitignore`. The rule goes first, so that a failure never leaves the files
/// untracked but unprotected.
pub(crate) fn untrack(repo: &Path, env: &GitEnv, path: &str, ignore: Option<&str>) -> Result<String, OpError> {
    let files = untrack_info(repo, env, path)?.folder.unwrap_or(1);
    let mut stage_rule = false;
    if let Some(pattern) = ignore {
        let status = || stdout(repo, env, &["status", "--porcelain", "--ignored", "--", ".gitignore"]);
        let before = status()?;
        append_ignore(repo, pattern).map_err(|e| error(&e))?;
        // The user's own unstaged edits in `.gitignore` aren't staged along with the rule, nor is a `.gitignore`
        // that is itself ignored.
        stage_rule = (before.is_empty() || before.as_bytes().get(1) == Some(&b' ')) && !status()?.starts_with("!!");
        if ignored(repo, env, path)? != files {
            return Err(error("The rule was added to .gitignore, but another ignore rule overrides it. The files are still tracked."));
        }
    }
    remove(repo, env, path, false)?;
    if stage_rule {
        git(repo, env, false, &["add", "--", ".gitignore"], &[], None)?;
    }
    Ok(String::new())
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use super::*;
    use crate::{run_op, Op};

    struct Repo(PathBuf, GitEnv);

    impl Repo {
        /// `config.ini`, `bin/a.dll`, `bin/deep/[b].dll`, `bin2/c` and `b` are committed.
        fn new(name: &str) -> Self {
            let dir = std::env::temp_dir().join(format!("gc-untrack-{name}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&dir);
            git2::Repository::init(&dir).unwrap().config().unwrap().set_bool("core.autocrlf", false).unwrap();
            let r = Self(dir, GitEnv { identity: Some(("t".into(), "t@example.com".into())), ..GitEnv::default() });
            for f in ["config.ini", "bin/a.dll", "bin/deep/[b].dll", "bin2/c", "b"] {
                r.write(f, "one\n");
            }
            r.commit();
            r
        }

        fn write(&self, path: &str, text: &str) {
            let path = self.0.join(path);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, text).unwrap();
        }

        fn read(&self, path: &str) -> String {
            std::fs::read_to_string(self.0.join(path)).unwrap()
        }

        fn commit(&self) {
            run_op(&self.0, &self.1, &Op::Commit { message: "c".into(), amend: false, all: true }).unwrap();
        }

        fn git(&self, args: &[&str]) -> String {
            stdout(&self.0, &self.1, args).unwrap()
        }

        fn status(&self) -> String {
            self.git(&["status", "--porcelain", "--untracked-files=all"])
        }

        fn info(&self, path: &str) -> Result<UntrackInfo, String> {
            untrack_info(&self.0, &self.1, path).map_err(|e| e.message)
        }

        fn untrack(&self, path: &str, ignore: Option<&str>) -> Result<(), String> {
            run_op(&self.0, &self.1, &Op::Untrack { path: path.into(), ignore: ignore.map(str::to_owned) }).map(|_| ()).map_err(|e| e.message)
        }
    }

    impl Drop for Repo {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn keeps_the_file_with_its_edits_and_ignores_it() {
        let r = Repo::new("file");
        r.write("config.ini", "mine\n");
        let info = r.info("config.ini").unwrap();
        assert_eq!(info, UntrackInfo { path: "config.ini".into(), folder: None, ignored: false, pattern: Some("/config.ini".into()) });
        r.untrack("config.ini", info.pattern.as_deref()).unwrap();
        assert_eq!(r.read("config.ini"), "mine\n");
        assert_eq!(r.status(), "A  .gitignore\nD  config.ini\n");
        r.commit();
        assert_eq!(r.status(), "");
        assert_eq!(r.read("config.ini"), "mine\n");
        assert!(r.info("config.ini").unwrap_err().contains("doesn't track"));
    }

    /// Between this and the commit, the only copy of the edits is a file git ignores.
    #[test]
    fn a_stash_before_the_commit_keeps_the_edits() {
        let r = Repo::new("stash");
        r.write("config.ini", "mine\n");
        r.untrack("config.ini", Some("/config.ini")).unwrap();
        run_op(&r.0, &r.1, &Op::StashPush(None)).unwrap();
        let id = git2::Oid::from_str(r.git(&["rev-parse", "stash@{0}"]).trim()).unwrap();
        run_op(&r.0, &r.1, &Op::StashPop(0, id)).unwrap();
        assert_eq!(r.read("config.ini"), "mine\n");
    }

    #[test]
    fn a_folder_goes_as_a_whole_and_takes_nothing_else() {
        let r = Repo::new("folder");
        // One of them is gone from the disk; it doesn't stand in the way.
        std::fs::remove_file(r.0.join("bin/a.dll")).unwrap();
        let info = r.info("bin").unwrap();
        assert_eq!((info.folder, info.pattern.as_deref()), (Some(2), Some("/bin/")));
        r.untrack("bin", Some("/bin/")).unwrap();
        assert_eq!(r.git(&["ls-files"]), ".gitignore\nb\nbin2/c\nconfig.ini\n");
        assert_eq!(r.read("bin/deep/[b].dll"), "one\n");
    }

    #[test]
    fn special_characters_are_not_a_pattern() {
        let r = Repo::new("glob");
        r.write("bin/deep/b.dll", "one\n");
        r.commit();
        let info = r.info("bin/deep/[b].dll").unwrap();
        assert_eq!(info.folder, None);
        r.untrack(&info.path, info.pattern.as_deref()).unwrap();
        assert_eq!(r.git(&["ls-files", "bin"]), "bin/a.dll\nbin/deep/b.dll\n");
    }

    #[test]
    fn notices_rules_that_already_cover_it() {
        let r = Repo::new("covered");
        r.write(".gitignore", "/bin/\n*.ini\n");
        assert!(r.info("bin").unwrap().ignored && r.info("config.ini").unwrap().ignored);
        r.write(".gitignore", "a.dll\n");
        assert!(!r.info("bin").unwrap().ignored, "only a part of it is ignored");
        // Without a rule it is simply a new file again.
        r.untrack("b", None).unwrap();
        assert_eq!(r.status(), "D  b\n?? .gitignore\n?? b\n");
        assert_eq!(r.info(".gitignore").unwrap_err(), r.info("b").unwrap_err());
        r.commit();
        assert_eq!(r.info(".gitignore").unwrap().pattern, None);
    }

    #[test]
    fn the_users_own_edits_in_gitignore_stay_unstaged() {
        let r = Repo::new("edits");
        r.write(".gitignore", "x\n");
        r.commit();
        r.write(".gitignore", "x\ny\n");
        r.untrack("b", Some("/b")).unwrap();
        assert_eq!(r.status(), " M .gitignore\nD  b\n");
        assert_eq!(r.read(".gitignore"), "x\ny\n/b\n");
    }

    #[test]
    fn refuses_when_a_staged_version_would_be_lost() {
        let r = Repo::new("staged");
        r.write("bin/a.dll", "staged\n");
        r.git(&["add", "."]);
        r.write("bin/a.dll", "later\n");
        let before = r.status();
        for path in ["bin/a.dll", "bin"] {
            assert!(r.info(path).unwrap_err().contains("staged changes would be lost"));
            assert!(r.untrack(path, Some("/bin/")).is_err());
        }
        assert_eq!(r.status(), before);
        assert!(!r.0.join(".gitignore").exists());
    }

    #[test]
    fn refuses_when_the_rule_is_overridden_or_files_are_hidden() {
        let r = Repo::new("refuse");
        r.write("bin/.gitignore", "!a.dll\n");
        // `/bin/` itself wins over a rule inside the folder, a rule for one file doesn't.
        assert!(r.untrack("bin/a.dll", Some("/bin/a.dll")).unwrap_err().contains("still tracked"));
        assert!(r.git(&["ls-files", "bin"]).contains("bin/a.dll"));

        r.git(&["update-index", "--skip-worktree", "bin/a.dll"]);
        assert!(r.untrack("bin", None).unwrap_err().contains("skip-worktree"));
        r.git(&["update-index", "--assume-unchanged", "bin/a.dll"]);
        assert!(r.untrack("bin", None).unwrap_err().contains("skip-worktree"));
        assert_eq!(r.git(&["ls-files", "bin"]).lines().count(), 2);
    }

    #[test]
    fn an_ignored_gitignore_is_not_staged() {
        let r = Repo::new("excluded");
        std::fs::write(r.0.join(".git/info/exclude"), ".gitignore\n").unwrap();
        r.untrack("b", Some("/b")).unwrap();
        assert_eq!(r.status(), "D  b\n");
        assert_eq!(r.read(".gitignore"), "/b\n");
    }

    #[test]
    fn refuses_conflicts_and_submodules() {
        let r = Repo::new("conflict");
        let main = r.git(&["symbolic-ref", "--short", "HEAD"]);
        r.git(&["switch", "-q", "-c", "side"]);
        r.write("bin/a.dll", "side\n");
        r.commit();
        r.git(&["switch", "-q", main.trim()]);
        r.write("bin/a.dll", "main\n");
        r.commit();
        assert!(run_op(&r.0, &r.1, &Op::Merge("side".into())).is_err());
        assert!(r.untrack("bin", None).unwrap_err().contains("conflicts"));
        assert_eq!(r.git(&["ls-files", "-u"]).lines().count(), 3);
        r.git(&["merge", "--abort"]);

        let head = r.git(&["rev-parse", "HEAD"]);
        r.git(&["update-index", "--add", "--cacheinfo", &format!("160000,{},lib/sub", head.trim())]);
        assert!(r.untrack("lib", None).unwrap_err().contains("submodule"));
        assert!(r.git(&["ls-files"]).contains("lib/sub"));
    }
}
