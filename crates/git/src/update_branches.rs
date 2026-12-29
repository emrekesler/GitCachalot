//! Fetches and then fast-forwards every local branch that isn't checked out; HEAD and the working directory stay as
//! they are.

use std::path::Path;

use git2::{BranchType, Repository, RepositoryState};

use crate::cli::GitEnv;
use crate::ops::{git, OpError};
use crate::worktree::load_worktrees;

/// What happened to the branches that were behind their upstream. `run_op` returns it as text; see `parse`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct BranchUpdates {
    pub updated: Vec<String>,
    /// Behind, but checked out here or in another worktree.
    pub checked_out: Vec<String>,
    /// They also have commits of their own.
    pub diverged: Vec<String>,
    /// Behind a branch with another name (as after `git switch -c x origin/main`); moving them may not be wanted.
    pub other_name: Vec<String>,
    /// Git's output if some remote couldn't be fetched, line by line.
    pub fetch_error: Vec<String>,
    /// Git's output for branches it refused to move, line by line.
    pub errors: Vec<String>,
}

impl BranchUpdates {
    fn lists(&mut self) -> [(&'static str, &mut Vec<String>); 6] {
        [
            ("updated", &mut self.updated),
            ("checked-out", &mut self.checked_out),
            ("diverged", &mut self.diverged),
            ("other-name", &mut self.other_name),
            ("fetch-error", &mut self.fetch_error),
            ("error", &mut self.errors),
        ]
    }

    /// One `kind value` per line.
    fn into_text(mut self) -> String {
        self.lists().iter().flat_map(|(kind, list)| list.iter().map(move |v| format!("{kind} {v}\n"))).collect()
    }

    /// Reads the output of `Op::UpdateBranches`.
    pub fn parse(text: &str) -> Self {
        let mut out = Self::default();
        for (kind, value) in text.lines().filter_map(|l| l.split_once(' ')) {
            if let Some((_, list)) = out.lists().into_iter().find(|(k, _)| *k == kind) {
                list.push(value.to_owned());
            }
        }
        out
    }
}

fn lib(e: git2::Error) -> OpError {
    OpError { message: e.message().to_owned(), rejected: false }
}

pub(crate) fn update_branches(path: &Path, env: &GitEnv) -> Result<String, OpError> {
    // A branch that is being rebased doesn't count as checked out.
    if Repository::discover(path).map_err(lib)?.state() != RepositoryState::Clean {
        return Err(OpError { message: "Resolve the conflicts or finish the operation in progress first.".into(), rejected: false });
    }
    // One remote that is down doesn't keep the branches of the others from moving.
    let fetched = git(path, env, true, &["fetch", "--all", "--prune"], &[], None);
    let (mut out, behind) = sort_branches(path).map_err(lib)?;
    for (branch, upstream) in behind {
        // Without `+`, git itself makes sure that it is a fast-forward and that no worktree is on the branch.
        let refspec = format!("{upstream}:refs/heads/{branch}");
        match git(path, env, false, &["fetch", "--quiet", "--no-prune", "--no-tags", "--no-recurse-submodules", "--", ".", &refspec], &[], None) {
            Ok(_) => out.updated.push(branch),
            Err(e) => out.errors.extend(format!("{branch}: {}", e.message).lines().map(str::to_owned)),
        }
    }
    if let Err(e) = fetched {
        if out.updated.is_empty() && out.errors.is_empty() {
            return Err(e);
        }
        out.fetch_error = e.message.lines().map(str::to_owned).collect();
    }
    Ok(out.into_text())
}

/// The branches that can be moved, with the full name of their upstream, and those that are behind but stay.
fn sort_branches(path: &Path) -> Result<(BranchUpdates, Vec<(String, String)>), git2::Error> {
    let repo = Repository::discover(path)?;
    let config = repo.config()?.snapshot()?;
    let worktrees = load_worktrees(&repo, repo.workdir().unwrap_or(path));
    let (mut out, mut behind) = (BranchUpdates::default(), Vec::new());
    for item in repo.branches(Some(BranchType::Local))? {
        let (branch, _) = item?;
        let (Ok(Some(name)), Some(tip)) = (branch.name(), branch.get().target()) else { continue };
        // Nothing to follow: no upstream, one that is a local branch, or one that was deleted.
        let Ok(upstream) = repo.branch_upstream_name(&format!("refs/heads/{name}")) else { continue };
        let Some(upstream) = upstream.as_str().ok().filter(|u| u.starts_with("refs/remotes/")) else { continue };
        let Ok(target) = repo.refname_to_id(upstream) else { continue };
        let (ahead, missing) = repo.graph_ahead_behind(tip, target)?;
        if missing == 0 {
            continue;
        }
        let same_name = config.get_string(&format!("branch.{name}.merge")).is_ok_and(|m| m == format!("refs/heads/{name}"));
        let name = name.to_owned();
        if ahead > 0 {
            // A branch with its own work that started at `origin/main` falls behind all the time.
            if same_name {
                out.diverged.push(name);
            }
        } else if branch.is_head() || worktrees.iter().any(|w| w.branch.as_ref() == Some(&name)) {
            out.checked_out.push(name);
        } else if !same_name {
            out.other_name.push(name);
        } else {
            behind.push((name, upstream.to_owned()));
        }
    }
    Ok((out, behind))
}

#[cfg(test)]
mod tests {
    use std::path::{Path, PathBuf};

    use git2::Repository;

    use super::BranchUpdates;
    use crate::{ref_state, run_op, GitEnv, Op, OpError};

    struct Setup {
        root: PathBuf,
        env: GitEnv,
    }

    impl Setup {
        /// `work` with `main` checked out and pushed to `server.git`, and `other`, a colleague's clone.
        fn new(name: &str) -> Self {
            let root = std::env::temp_dir().join(format!("gc-update-branches-{name}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&root);
            let s = Self { root, env: GitEnv { identity: Some(("t".into(), "t@example.com".into())), ..GitEnv::default() } };
            Repository::init_bare(s.root.join("server.git")).unwrap();
            Repository::init(s.work()).unwrap();
            s.commit(&s.work(), "base");
            s.git(&s.work(), &["branch", "-M", "main"]);
            s.git(&s.work(), &["remote", "add", "origin", s.root.join("server.git").to_str().unwrap()]);
            s.git(&s.work(), &["push", "-u", "origin", "main"]);
            s.git(&s.root, &["clone", "--branch", "main", "--", "server.git", "other"]);
            s
        }

        fn work(&self) -> PathBuf {
            self.root.join("work")
        }

        fn git(&self, dir: &Path, args: &[&str]) -> String {
            super::git(dir, &self.env, false, args, &[], None).unwrap().trim().to_owned()
        }

        fn commit(&self, dir: &Path, name: &str) {
            std::fs::write(dir.join(name), name).unwrap();
            run_op(dir, &self.env, &Op::Commit { message: name.into(), amend: false, all: true }).unwrap();
        }

        /// A branch on the server and in `work`, pushed from there.
        fn branch(&self, name: &str) {
            self.git(&self.work(), &["branch", name, "main"]);
            self.git(&self.work(), &["push", "-u", "origin", name]);
        }

        /// The colleague adds a commit to the branch.
        fn theirs(&self, name: &str) {
            let other = self.root.join("other");
            self.git(&other, &["fetch"]);
            self.git(&other, &["switch", name]);
            let file = format!("theirs-{}", name.replace('/', "-"));
            std::fs::write(other.join(&file), self.git(&other, &["rev-parse", "HEAD"])).unwrap();
            run_op(&other, &self.env, &Op::Commit { message: file, amend: false, all: true }).unwrap();
            self.git(&other, &["push"]);
        }

        fn tip(&self, rev: &str) -> String {
            self.git(&self.work(), &["rev-parse", rev])
        }

        fn update(&self) -> Result<BranchUpdates, OpError> {
            run_op(&self.work(), &self.env, &Op::UpdateBranches).map(|t| BranchUpdates::parse(&t))
        }
    }

    impl Drop for Setup {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.root);
        }
    }

    fn names(list: &[&str]) -> Vec<String> {
        list.iter().map(|n| (*n).to_owned()).collect()
    }

    #[test]
    fn moves_only_branches_that_are_just_behind() {
        let s = Setup::new("sorts");
        let work = s.work();
        for name in ["dev", "özellik/a.b", "same", "mine", "gone", "tree"] {
            s.branch(name);
        }
        // Commits on both sides, in a branch that isn't checked out.
        s.git(&work, &["switch", "mine"]);
        s.commit(&work, "my-work");
        // Started at `origin/main`, which git then makes the upstream; one of them has work of its own.
        s.git(&work, &["switch", "-c", "started", "origin/main"]);
        s.commit(&work, "started-work");
        s.git(&work, &["branch", "marker", "origin/main"]);
        s.git(&work, &["branch", "local-only", "main"]);
        s.git(&work, &["branch", "--track", "follows-local", "main"]);
        s.git(&work, &["switch", "main"]);
        s.git(&work, &["worktree", "add", s.root.join("tree").to_str().unwrap(), "tree"]);
        for name in ["main", "dev", "özellik/a.b", "mine", "tree"] {
            s.theirs(name);
        }
        s.git(&s.root.join("server.git"), &["update-ref", "-d", "refs/heads/gone"]);
        std::fs::write(work.join("base"), "changed").unwrap();
        std::fs::write(work.join("untracked"), "kept").unwrap();
        let stay = ["main", "same", "mine", "gone", "tree", "started", "marker", "local-only", "follows-local"];
        let tips: Vec<_> = stay.iter().map(|b| s.tip(b)).collect();
        let before = ref_state(&work).unwrap();

        let done = s.update().unwrap();
        assert_eq!(
            done,
            BranchUpdates {
                updated: names(&["dev", "özellik/a.b"]),
                checked_out: names(&["main", "tree"]),
                diverged: names(&["mine"]),
                other_name: names(&["marker"]),
                ..BranchUpdates::default()
            }
        );
        for name in ["dev", "özellik/a.b"] {
            assert_eq!(s.tip(name), s.tip(&format!("origin/{name}")));
            assert_ne!(s.tip(name), before.branches[name].to_string());
        }
        assert_eq!(stay.iter().map(|b| s.tip(b)).collect::<Vec<_>>(), tips);
        assert_eq!(std::fs::read_to_string(work.join("base")).unwrap(), "changed");
        assert!(work.join("untracked").exists());

        // The second time there is nothing left to move; Undo puts all of them back, with local changes present.
        assert_eq!(s.update().unwrap().updated, names(&[]));
        assert!(Op::UpdateBranches.undoable());
        run_op(&work, &s.env, &Op::Restore { label: String::new(), to: before.clone(), soft: false, undo: true }).unwrap();
        assert_eq!(ref_state(&work).unwrap(), before);
    }

    #[test]
    fn a_remote_that_is_down_does_not_stop_the_others() {
        let s = Setup::new("down");
        s.branch("dev");
        s.theirs("dev");
        s.git(&s.work(), &["remote", "add", "broken", s.root.join("nowhere").to_str().unwrap()]);
        let done = s.update().unwrap();
        assert_eq!(done.updated, names(&["dev"]));
        assert!(done.fetch_error.iter().any(|l| l.contains("nowhere")), "{done:?}");
        // With nothing to show for it, it is simply a failed fetch.
        assert!(s.update().unwrap_err().message.contains("nowhere"));
    }

    #[test]
    fn a_branch_git_cannot_move_is_reported() {
        let s = Setup::new("locked");
        for name in ["dev", "locked"] {
            s.branch(name);
            s.theirs(name);
        }
        // As if another git process were writing it.
        std::fs::write(s.work().join(".git/refs/heads/locked.lock"), "").unwrap();
        let done = s.update().unwrap();
        assert_eq!(done.updated, names(&["dev"]));
        assert!(done.errors[0].starts_with("locked: "), "{done:?}");
        assert!(done.errors.iter().any(|l| l.contains("locked.lock")), "{done:?}");
    }

    #[test]
    fn works_when_detached_or_shallow_and_waits_for_a_rebase() {
        let s = Setup::new("states");
        let work = s.work();
        s.branch("dev");
        s.theirs("dev");
        s.git(&work, &["switch", "--detach"]);
        assert_eq!(s.update().unwrap().updated, names(&["dev"]));

        s.theirs("dev");
        s.git(&work, &["switch", "-c", "clash", "main"]);
        std::fs::write(work.join("theirs-dev"), "mine").unwrap();
        s.git(&work, &["add", "-A"]);
        s.git(&work, &["commit", "-m", "clash"]);
        assert!(run_op(&work, &s.env, &Op::Rebase("dev".into())).is_err());
        let tip = s.tip("dev");
        assert!(s.update().unwrap_err().message.contains("operation in progress"));
        assert_eq!(s.tip("dev"), tip);

        // Only the newest commit is here; `file://`, because `--depth` is ignored for a plain path.
        let url = format!("file://{}{}", if cfg!(windows) { "/" } else { "" }, crate::slash(&s.root.join("server.git")));
        let shallow = s.root.join("shallow");
        s.git(&s.root, &["clone", "--depth", "1", "--no-single-branch", "--branch", "main", "--", &url, "shallow"]);
        s.git(&shallow, &["branch", "--track", "dev", "origin/dev"]);
        s.theirs("dev");
        let text = run_op(&shallow, &s.env, &Op::UpdateBranches).unwrap();
        assert_eq!(BranchUpdates::parse(&text).updated, names(&["dev"]), "{text}");
    }

    #[test]
    fn without_remotes_or_commits_there_is_nothing_to_do() {
        let s = Setup::new("empty");
        let empty = s.root.join("empty");
        Repository::init(&empty).unwrap();
        assert_eq!(run_op(&empty, &s.env, &Op::UpdateBranches).unwrap(), "");
    }
}
