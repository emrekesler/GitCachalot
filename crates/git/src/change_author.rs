//! Give existing commits another author, for example after committing with the wrong profile.
//!
//! Like in `fixup`, no rebase is used: the same trees are committed again with the new author, so the
//! files and the index aren't touched, merges stay merges and there can be no conflicts. Only the
//! branch moves, in one step, once everything succeeded.

use std::collections::{HashMap, HashSet};
use std::path::Path;

use git2::{Commit, Oid, Repository, RepositoryState, Sort};

use crate::cli::GitEnv;
use crate::fixup::{error, lib, write_commit, Git, BUSY, SHALLOW};
use crate::ops::{short, OpError};

const NOT_IN_HISTORY: &str = "Nothing was changed: only commits in the checked-out branch's history can be changed.";

/// What the user needs to know before changing the author of some commits.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AuthorChange {
    pub ids: Vec<Oid>,
    /// Current authors (name, email) and how many of the commits each one has, most first.
    pub authors: Vec<((String, String), usize)>,
    /// Name and email a new commit would get; empty if git has none set.
    pub identity: (String, String),
    /// Some of the commits are in a remote branch, as far as the last fetch knows.
    pub pushed: bool,
}

pub fn author_change(workdir: &Path, env: &GitEnv, ids: Vec<Oid>) -> Result<AuthorChange, String> {
    let read = || -> Result<_, git2::Error> {
        let repo = Repository::open(workdir)?;
        let mut authors: Vec<((String, String), usize)> = Vec::new();
        let mut seen = HashMap::new();
        for id in &ids {
            let c = repo.find_commit(*id)?;
            let author = c.author();
            let text = |b: &[u8]| String::from_utf8_lossy(b).into_owned();
            let who = (text(author.name_bytes()), text(author.email_bytes()));
            let i = *seen.entry(who.clone()).or_insert(authors.len());
            if i == authors.len() {
                authors.push((who, 0));
            }
            authors[i].1 += 1;
        }
        authors.sort_by_key(|(_, n)| std::cmp::Reverse(*n));
        Ok((authors, any_pushed(&repo, &ids)?))
    };
    let (authors, pushed) = read().map_err(|e| e.message().to_owned())?;
    let git = Git(workdir, env);
    // Git's own order; the profile's identity is passed as `user.*`.
    let config = |key: &str| {
        let get = |section: &str| git.run(&["config", "--get", &format!("{section}.{key}")], &[], None).ok().filter(|v| !v.is_empty());
        get("author").or_else(|| get("user")).unwrap_or_default()
    };
    Ok(AuthorChange { ids, authors, identity: (config("name"), config("email")), pushed })
}

pub(crate) fn any_pushed(repo: &Repository, ids: &[Oid]) -> Result<bool, git2::Error> {
    let mut walk = repo.revwalk()?;
    for id in ids {
        walk.push(*id)?;
    }
    for r in repo.references_glob("refs/remotes/*")? {
        let r = r?;
        // `origin/HEAD` may point to a branch that is gone.
        if r.symbolic_target_bytes().is_none()
            && let Ok(c) = r.peel_to_commit()
        {
            walk.hide(c.id())?;
        }
    }
    let local = walk.collect::<Result<HashSet<_>, _>>()?;
    Ok(ids.iter().any(|id| !local.contains(id)))
}

/// Are all of these commits in the history of HEAD?
pub fn in_head_history(workdir: &Path, ids: &[Oid]) -> Result<bool, git2::Error> {
    let repo = Repository::open(workdir)?;
    let mut walk = repo.revwalk()?;
    for id in ids {
        walk.push(*id)?;
    }
    walk.hide_head()?;
    Ok(walk.next().is_none())
}

/// Characters git can't store in an author, or that no email address has, are refused.
pub fn valid_author(name: &str, email: &str) -> bool {
    let bad = |c: char| c.is_control() || matches!(c, '<' | '>');
    !name.trim().is_empty() && !name.trim().contains(bad) && !email.trim().is_empty() && !email.trim().contains(|c: char| bad(c) || c.is_whitespace())
}

pub(crate) fn change_author(workdir: &Path, env: &GitEnv, ids: &[Oid], name: &str, email: &str) -> Result<String, OpError> {
    let (name, email) = (name.trim(), email.trim());
    if !valid_author(name, email) {
        return Err(error("Nothing was changed: this isn't a valid name and email."));
    }
    let git = Git(workdir, env);
    let repo = Repository::open(workdir).map_err(lib)?;
    if repo.state() != RepositoryState::Clean || repo.index().map_err(lib)?.has_conflicts() {
        return Err(error(BUSY));
    }
    let head = repo.head().and_then(|h| h.peel_to_commit()).map_err(lib)?.id();
    let sign = git.signs();
    let targets: HashSet<Oid> = ids.iter().copied().collect();
    let mut new_ids: HashMap<Oid, Oid> = HashMap::new();
    // Oldest first, so the new parents are known when a commit is written.
    for c in newest_part(&repo, head, &targets)?.iter().rev() {
        let author = c.author();
        let wrong = targets.contains(&c.id()) && (author.name_bytes(), author.email_bytes()) != (name.as_bytes(), email.as_bytes());
        let old_parents: Vec<Oid> = c.parent_ids().collect();
        if !wrong && !old_parents.iter().any(|p| new_ids.contains_key(p)) {
            continue;
        }
        // At the edge of a shallow clone the parents are hidden; rewriting would cut the history there.
        if old_parents.is_empty() && repo.is_shallow() {
            return Err(error(SHALLOW));
        }
        let parents: Vec<Oid> = old_parents.iter().map(|p| *new_ids.get(p).unwrap_or(p)).collect();
        let id = write_commit(&git, c, c.tree_id(), &parents, wrong.then_some((name, email)), sign)?;
        new_ids.insert(c.id(), id);
    }
    let Some(new) = new_ids.get(&head) else {
        return Err(error("Nothing was changed: the selected commits already have this author."));
    };
    let message = match ids {
        [one] => format!("change author: {}", short(*one)),
        _ => format!("change author: {} commits", targets.len()),
    };
    // Refused by git if HEAD moved in the meantime.
    git.run(&["update-ref", "-m", &message, "HEAD", &new.to_string(), &head.to_string()], &[], None)
}

/// The commits of `head`'s history that get a new SHA when these change: they and all that build on them.
pub(crate) fn rewritten(repo: &Repository, head: Oid, ids: &[Oid]) -> Result<Vec<Oid>, OpError> {
    let targets: HashSet<Oid> = ids.iter().copied().collect();
    let mut out = HashSet::new();
    for c in newest_part(repo, head, &targets)?.iter().rev() {
        if targets.contains(&c.id()) || c.parent_ids().any(|p| out.contains(&p)) {
            out.insert(c.id());
        }
    }
    Ok(out.into_iter().collect())
}

/// The history of `head` down to the last of `targets`, children always before their parents. Everything
/// that descends from a target is in it.
fn newest_part<'r>(repo: &'r Repository, head: Oid, targets: &HashSet<Oid>) -> Result<Vec<Commit<'r>>, OpError> {
    let mut walk = repo.revwalk().map_err(lib)?;
    walk.set_sorting(Sort::TOPOLOGICAL).map_err(lib)?;
    walk.push(head).map_err(lib)?;
    let (mut out, mut missing) = (Vec::new(), targets.len());
    while missing > 0 {
        let id = walk.next().ok_or_else(|| error(NOT_IN_HISTORY))?.map_err(lib)?;
        out.push(repo.find_commit(id).map_err(lib)?);
        missing -= usize::from(targets.contains(&id));
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::path::PathBuf;

    use super::*;
    use crate::cli::run;
    use crate::{ref_state, run_op, Op};

    struct Repo {
        dir: PathBuf,
        env: GitEnv,
    }

    impl Repo {
        fn new(name: &str) -> Self {
            let dir = std::env::temp_dir().join(format!("gc-author-{name}-{}", std::process::id()));
            let _ = fs::remove_dir_all(&dir);
            let mut config = Repository::init(&dir).unwrap().config().unwrap();
            config.set_bool("core.autocrlf", false).unwrap();
            config.set_bool("commit.gpgsign", false).unwrap();
            Self { dir, env: GitEnv { identity: Some(("Work Ğ".into(), "work@example.com".into())), ..GitEnv::default() } }
        }

        fn git(&self, args: &[&str]) -> String {
            let mut cmd = self.env.command(&self.dir, false);
            cmd.args(args);
            let out = run(cmd, None).unwrap();
            assert!(out.ok, "{args:?}: {}", out.stderr);
            out.stdout.trim_end().to_owned()
        }

        /// A commit by "Home" that adds one file.
        fn commit(&self, name: &str) -> Oid {
            fs::write(self.dir.join(name), format!("{name}\n")).unwrap();
            self.git(&["add", "-A"]);
            self.git(&["commit", "-q", "--date=@1000000000 -0330", "--author=Home <home@example.com>", "-m", &format!("# {name}\n\nbody ğ")]);
            self.id("HEAD")
        }

        fn id(&self, rev: &str) -> Oid {
            Oid::from_str(&self.git(&["rev-parse", rev])).unwrap()
        }

        fn authors(&self, rev: &str) -> String {
            self.git(&["log", "--topo-order", "--format=%s %an <%ae>", rev])
        }

        fn change(&self, ids: &[Oid]) -> Result<String, OpError> {
            run_op(&self.dir, &self.env, &self.op(ids))
        }

        fn op(&self, ids: &[Oid]) -> Op {
            Op::ChangeAuthor { ids: ids.to_vec(), name: " Work Ğ ".into(), email: "work@example.com".into() }
        }

        /// The change is refused and neither the branch nor the index moves.
        fn refuses(&self, ids: &[Oid], reason: &str) {
            let state = || (self.id("HEAD"), self.git(&["status", "--porcelain"]));
            let before = state();
            let e = self.change(ids).unwrap_err().message;
            assert!(e.contains(reason), "{e}");
            assert_eq!(state(), before);
        }
    }

    impl Drop for Repo {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.dir);
        }
    }

    #[test]
    fn changes_only_the_author_of_the_chosen_commits() {
        let r = Repo::new("basic");
        let a = r.commit("a");
        r.commit("b");
        let c = r.commit("c");
        r.commit("d");
        fs::write(r.dir.join("a"), "staged\n").unwrap();
        r.git(&["add", "-A"]);
        fs::write(r.dir.join("b"), "unstaged\n").unwrap();
        fs::write(r.dir.join("new"), "untracked\n").unwrap();
        let (before, status) = (ref_state(&r.dir).unwrap(), r.git(&["status", "--porcelain"]));
        let tree = r.id("HEAD^{tree}");

        r.change(&[c, a]).unwrap();
        let work = "Work Ğ <work@example.com>";
        let home = "Home <home@example.com>";
        assert_eq!(r.authors("HEAD"), format!("# d {home}\n# c {work}\n# b {home}\n# a {work}"));
        assert_eq!(r.git(&["log", "-1", "--format=%ad|%B", "--date=raw", "HEAD~1"]), "1000000000 -0330|# c\n\nbody ğ");
        assert_eq!((r.id("HEAD^{tree}"), r.git(&["status", "--porcelain"])), (tree, status.clone()));
        assert_eq!(r.git(&["fsck", "--strict"]), "");

        // Undo works next to uncommitted changes and leaves them alone.
        let op = r.op(&[]);
        assert!(op.undoable() && op.soft_undo());
        run_op(&r.dir, &r.env, &Op::Restore { label: String::new(), to: before.clone(), soft: op.soft_undo(), undo: true }).unwrap();
        assert_eq!((ref_state(&r.dir).unwrap(), r.git(&["status", "--porcelain"])), (before, status));
    }

    #[test]
    fn keeps_older_commits_and_other_branches() {
        let r = Repo::new("older");
        let a = r.commit("a");
        let b = r.commit("b");
        r.git(&["branch", "other"]);
        r.change(&[b]).unwrap();
        assert_eq!((r.id("HEAD~1"), r.id("other")), (a, b));
        // Already right: the newer commits aren't rewritten for nothing.
        r.refuses(&[r.id("HEAD")], "already have this author");
        // Detached: the branch stays.
        let tip = r.id("HEAD");
        r.git(&["switch", "-q", "--detach"]);
        r.change(&[a]).unwrap();
        assert!(r.authors("HEAD").ends_with("# a Work Ğ <work@example.com>"));
        r.git(&["switch", "-q", "-"]);
        assert_eq!(r.id("HEAD"), tip);
    }

    #[test]
    fn keeps_merges() {
        let r = Repo::new("merge");
        r.commit("a");
        let main = r.git(&["branch", "--show-current"]);
        r.git(&["switch", "-q", "-c", "side"]);
        let s = r.commit("s");
        r.git(&["switch", "-q", &main]);
        let m = r.commit("m");
        r.git(&["merge", "-q", "--no-ff", "-m", "merge", "side"]);
        r.commit("z");
        r.change(&[s]).unwrap();
        assert_eq!(r.id("HEAD~1^1"), m, "the side without a change stays the same");
        assert_eq!(r.git(&["log", "-1", "--format=%an", "HEAD~1^2"]), "Work Ğ");
        assert_eq!(r.id("side"), s);

        // The merge itself, and both sides at once.
        let tree = r.id("HEAD^{tree}");
        let ids = [r.id("HEAD~1"), m];
        run_op(&r.dir, &r.env, &Op::ChangeAuthor { ids: ids.to_vec(), name: "X".into(), email: "x@example.com".into() }).unwrap();
        assert_eq!(r.git(&["log", "-1", "--format=%s %an", "HEAD~1"]), "merge X");
        assert_eq!(r.git(&["log", "-1", "--format=%an", "HEAD~1^1"]), "X");
        assert_eq!(r.git(&["log", "-1", "--format=%an", "HEAD~1^2"]), "Work Ğ");
        assert_eq!(r.id("HEAD^{tree}"), tree);
    }

    #[test]
    fn refuses_without_changing_anything() {
        let r = Repo::new("refuse");
        let a = r.commit("a");
        let main = r.git(&["branch", "--show-current"]);
        r.git(&["switch", "-q", "-c", "side"]);
        let side = r.commit("s");
        r.git(&["switch", "-q", &main]);
        r.commit("b");
        assert!(in_head_history(&r.dir, &[a]).unwrap());
        assert!(!in_head_history(&r.dir, &[a, side]).unwrap());
        r.refuses(&[a, side], "history");
        let e = run_op(&r.dir, &r.env, &Op::ChangeAuthor { ids: vec![a], name: "a <b".into(), email: "x".into() }).unwrap_err().message;
        assert!(e.contains("valid name"), "{e}");
        // What a shallow clone looks like: the parent exists on the server only.
        fs::write(r.dir.join(".git/shallow"), format!("{}\n", r.id("HEAD"))).unwrap();
        r.refuses(&[r.id("HEAD")], "shallow");
        fs::remove_file(r.dir.join(".git/shallow")).unwrap();
        // In the middle of another operation.
        r.git(&["merge", "-q", "--no-commit", "--no-ff", "side"]);
        r.refuses(&[a], "in progress");
    }

    #[test]
    fn checks_the_name_and_email() {
        assert!(valid_author("Ayşe Ö", " a@example.com "));
        for (name, email) in [("", "a@x.com"), ("  ", "a@x.com"), ("A", ""), ("A <", "a@x.com"), ("A\nB", "a@x.com"), ("A", "a b@x.com"), ("A", "<a@x.com>")] {
            assert!(!valid_author(name, email), "{name:?} {email:?}");
        }
    }

    #[test]
    fn tells_who_wrote_the_commits_and_whether_they_are_pushed() {
        let r = Repo::new("info");
        let a = r.commit("a");
        r.git(&["update-ref", "refs/remotes/origin/main", &a.to_string()]);
        // The remote's default branch was renamed.
        r.git(&["symbolic-ref", "refs/remotes/origin/HEAD", "refs/remotes/origin/gone"]);
        let b = r.commit("b");
        r.git(&["commit", "-q", "--allow-empty", "-m", "c"]);
        let c = r.id("HEAD");
        let who = |n: &str, e: &str| (n.to_owned(), e.to_owned());
        let info = author_change(&r.dir, &r.env, vec![c, b]).unwrap();
        assert_eq!((info.identity.clone(), info.pushed), (who("Work Ğ", "work@example.com"), false));
        let info = author_change(&r.dir, &r.env, vec![c, b, a]).unwrap();
        assert_eq!(info.authors, [(who("Home", "home@example.com"), 2), (who("Work Ğ", "work@example.com"), 1)]);
        assert!(info.pushed);
        // Without an identity in the profile git's own settings count.
        r.git(&["config", "user.name", "Local"]);
        r.git(&["config", "user.email", "local@example.com"]);
        let info = author_change(&r.dir, &GitEnv::default(), vec![a]).unwrap();
        assert_eq!(info.identity, who("Local", "local@example.com"));
    }
}
