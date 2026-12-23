//! Renaming a stash.
//!
//! Git has no command for it. Dropping the entry and storing it again would move it to the top of the
//! list (so Pop would take another one than before) and could lose it halfway. The name only lives in
//! the reflog of `refs/stash`, so that is rewritten: same commits, same order, same dates.

use std::path::Path;

use git2::{Oid, Repository};

use crate::ops::OpError;

const STASH_REF: &str = "refs/stash";

/// Splits git's stash message into the part that tells the branch (`On main: `) and the user's own name.
/// The name is empty for an unnamed stash (`WIP on main: 1a2b3c4 subject`).
fn split_message(message: &str) -> (String, &str) {
    let unnamed = message.strip_prefix("WIP on ");
    if let Some((branch, name)) = unnamed.or_else(|| message.strip_prefix("On ")).and_then(|m| m.split_once(": "))
        // Branch names have no spaces; anything else is a sentence that happens to start with "On".
        && (branch == "(no branch)" || !branch.contains(char::is_whitespace))
    {
        return (format!("On {branch}: "), if unnamed.is_some() { "" } else { name });
    }
    (String::new(), message)
}

/// The name the user gave to a stash; empty if there is none.
pub fn stash_name(message: &str) -> &str {
    split_message(message).1
}

/// Gives the stash at `index` a new name and keeps the note about its branch. `id` is the stash the user
/// picked: if another one is there by now, nothing changes.
pub(crate) fn rename_stash(workdir: &Path, index: usize, id: Oid, name: &str) -> Result<String, OpError> {
    let error = |message: &str| OpError { message: message.into(), rejected: false };
    let git = |e: git2::Error| error(e.message());
    // Git keeps one line per entry.
    let name = name.split_whitespace().collect::<Vec<_>>().join(" ");
    if name.is_empty() {
        return Err(error("Enter a name for the stash."));
    }
    let repo = Repository::open(workdir).map_err(git)?;
    // While this is held no other git process can add or drop a stash.
    let mut tx = repo.transaction().map_err(git)?;
    tx.lock_ref(STASH_REF).map_err(git)?;
    let changed = || error("The stash list changed; refresh it and try again.");
    // Reading the reflog of a missing ref would create an empty file.
    repo.find_reference(STASH_REF).map_err(|_| changed())?;
    let mut log = repo.reflog(STASH_REF).map_err(git)?;
    let mut entries: Vec<_> = log
        .iter()
        .map(|e| (e.id_new(), e.committer().to_owned(), e.message_bytes().map(|m| String::from_utf8_lossy(m).into_owned())))
        .collect();
    let (_, _, message) = entries.get_mut(index).filter(|e| e.0 == id).ok_or_else(changed)?;
    *message = Some(split_message(message.as_deref().unwrap_or_default()).0 + &name);
    while !log.is_empty() {
        log.remove(0, false).map_err(git)?;
    }
    for (id, committer, message) in entries.iter().rev() {
        log.append(*id, committer, message.as_deref()).map_err(git)?;
    }
    tx.set_reflog(STASH_REF, log).map_err(git)?;
    tx.commit().map_err(git)?;
    Ok(String::new())
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::path::PathBuf;

    use super::*;
    use crate::{load, run, run_op, GitEnv, Op, Stash};

    struct Fixture {
        root: PathBuf,
        dir: PathBuf,
        env: GitEnv,
    }

    impl Fixture {
        fn new(name: &str) -> Self {
            let root = std::env::temp_dir().join(format!("gc-rename-stash-{name}-{}", std::process::id()));
            let _ = fs::remove_dir_all(&root);
            let dir = root.join("repo");
            fs::create_dir_all(&dir).unwrap();
            let env = GitEnv { identity: Some(("t".into(), "t@example.com".into())), ..GitEnv::default() };
            let f = Fixture { root, dir, env };
            f.git(&["init", "-q", "-b", "feature/ğ"]);
            f.git(&["config", "core.autocrlf", "false"]);
            fs::write(f.dir.join("a.txt"), "one\n").unwrap();
            f.op(Op::Commit { message: "first: commit".into(), amend: false, all: true }).unwrap();
            f
        }

        fn op(&self, op: Op) -> Result<String, OpError> {
            run_op(&self.dir, &self.env, &op)
        }

        fn git(&self, args: &[&str]) -> String {
            let mut cmd = self.env.command(&self.dir, false);
            cmd.args(args);
            let out = run(cmd, None).unwrap();
            assert!(out.ok, "{}", out.stderr);
            out.stdout
        }

        fn stash(&self, text: &str, message: Option<&str>) {
            fs::write(self.dir.join("a.txt"), text).unwrap();
            self.op(Op::StashPush(message.map(str::to_owned))).unwrap();
        }

        fn stashes(&self) -> Vec<Stash> {
            load(&self.dir, 100).unwrap().stashes
        }

        fn rename(&self, s: &Stash, name: &str) -> Result<String, OpError> {
            self.op(Op::RenameStash { index: s.index, id: s.id, name: name.into() })
        }

        /// Everything git itself knows about the list except the names.
        fn list(&self) -> String {
            self.git(&["log", "-g", "--date=raw", "--format=%H %gd %gn %ge", "refs/stash", "--"])
        }
    }

    impl Drop for Fixture {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.root);
        }
    }

    #[test]
    fn splits_the_branch_from_the_name() {
        assert_eq!(split_message("WIP on main: 1a2b3c4 fix: x"), ("On main: ".into(), ""));
        assert_eq!(split_message("On feature/x: my: name"), ("On feature/x: ".into(), "my: name"));
        assert_eq!(split_message("On (no branch): x"), ("On (no branch): ".into(), "x"));
        assert_eq!(split_message("WIP on (no branch): 1a2b3c4 y"), ("On (no branch): ".into(), ""));
        for other in ["autostash", "On second thought: keep it", "Only this", "On main", ""] {
            assert_eq!(split_message(other), (String::new(), other));
        }
    }

    #[test]
    fn renames_only_the_chosen_stash_and_keeps_order_and_dates() {
        let f = Fixture::new("order");
        // An empty e-mail is valid for git, but libgit2 refuses to create such a signature.
        f.git(&["-c", "user.email=", "commit", "--allow-empty", "-qm", "x"]);
        fs::write(f.dir.join("a.txt"), "two\n").unwrap();
        f.git(&["-c", "user.email=", "stash", "push", "-q"]);
        f.stash("three\n", None);
        f.stash("four\n", Some("newest"));
        let (list, before) = (f.list(), f.stashes());
        assert_eq!(before.len(), 3);

        f.rename(&before[1], "  login \n form: ğ ").unwrap();
        assert_eq!(f.list(), list);
        let after = f.stashes();
        assert_eq!(after[1].message, "On feature/ğ: login form: ğ");
        assert_eq!((&after[0].message, &after[2].message), (&before[0].message, &before[2].message));
        assert_eq!(f.git(&["stash", "list", "--format=%gs", "-1", "--skip=1"]).trim(), after[1].message);

        // The oldest and the newest one, and a second time; `git gc` packs the ref.
        f.git(&["pack-refs", "--all"]);
        f.rename(&after[2], "oldest").unwrap();
        f.rename(&after[0], "again").unwrap();
        f.rename(&after[0], "once more").unwrap();
        assert_eq!(f.list(), list);
        assert_eq!(f.stashes()[0].message, "On feature/ğ: once more");

        // Git's own drop and pop still work on the rewritten list.
        f.op(Op::StashDrop(1, before[1].id)).unwrap();
        f.op(Op::StashPop(0, before[0].id)).unwrap();
        assert_eq!(fs::read_to_string(f.dir.join("a.txt")).unwrap(), "four\n");
        let left = f.stashes();
        assert_eq!(left.len(), 1);
        assert_eq!((left[0].id, left[0].message.as_str()), (before[2].id, "On feature/ğ: oldest"));
    }

    #[test]
    fn refuses_when_the_list_changed_or_is_locked() {
        let f = Fixture::new("changed");
        f.stash("two\n", Some("old"));
        let old = f.stashes().remove(0);
        assert!(f.rename(&old, "  ").is_err());
        f.stash("three\n", Some("new"));
        let e = f.rename(&old, "x").unwrap_err();
        assert!(e.message.contains("stash list changed"), "{}", e.message);
        assert_eq!(f.stashes().iter().map(|s| stash_name(&s.message)).collect::<Vec<_>>(), ["new", "old"]);

        // Another git process is working on the list.
        let lock = f.dir.join(".git/refs/stash.lock");
        fs::write(&lock, "").unwrap();
        assert!(f.rename(&f.stashes()[0], "x").is_err());
        assert!(lock.exists());
        fs::remove_file(&lock).unwrap();
        f.git(&["stash", "clear"]);
        assert!(f.rename(&old, "x").is_err());
        assert!(!lock.exists());
        // Stashing still works after a refusal.
        f.stash("four\n", Some("later"));
        assert_eq!(f.stashes().len(), 1);
    }

    #[test]
    fn renames_from_a_linked_worktree() {
        let f = Fixture::new("worktree");
        f.stash("two\n", None);
        f.git(&["worktree", "add", "-q", "-b", "side", "../side"]);
        let s = f.stashes().remove(0);
        run_op(&f.root.join("side"), &f.env, &Op::RenameStash { index: 0, id: s.id, name: "named".into() }).unwrap();
        assert_eq!(f.stashes()[0].message, "On feature/ğ: named");
        assert!(!f.dir.join(".git/refs/stash.lock").exists());
    }
}
