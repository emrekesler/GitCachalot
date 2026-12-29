use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use git2::{BranchType, Oid, Repository, RepositoryState};

use crate::cli::{run, slash, GitEnv, SEQ_EDITOR_ARG, TODO_ENV};
use crate::commit_hooks::{commit, commit_without_hooks, HeadState, NO_REASON};
use crate::discard::stdout;
use crate::restore_file::restore_file;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TodoAction {
    Pick,
    Reword,
    Squash,
    Fixup,
    Drop,
    /// Stops at the commit; after changes/an amend it goes on with "Continue".
    Edit,
}

impl TodoAction {
    pub const ALL: [TodoAction; 6] = [Self::Pick, Self::Reword, Self::Edit, Self::Squash, Self::Fixup, Self::Drop];

    pub fn label(self) -> &'static str {
        match self {
            Self::Pick => "pick",
            Self::Reword => "reword",
            Self::Squash => "squash",
            Self::Fixup => "fixup",
            Self::Drop => "drop",
            Self::Edit => "edit",
        }
    }
}

#[derive(Debug, Clone)]
pub struct TodoItem {
    pub action: TodoAction,
    pub id: Oid,
    pub summary: String,
    /// New message for `Reword`.
    pub message: String,
}

/// Kind of `git reset`: soft leaves the changes staged, mixed leaves them in the working directory; hard deletes
/// them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ResetMode {
    Soft,
    Mixed,
    Hard,
}

/// Renaming a local branch.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Rename {
    pub from: String,
    pub to: String,
    /// If set (e.g. `origin/old`), tracking is dropped: the next push goes to the new name. Undo links it again.
    pub untrack: Option<String>,
}

/// Write operations triggered by the UI. All of them run through the git CLI.
#[derive(Debug, Clone)]
pub enum Op {
    Fetch,
    FetchRemote(String),
    AddRemote { name: String, url: String },
    /// `new_name` / `url`: only what changes. Renaming moves tracking branches and upstreams with it.
    EditRemote { name: String, new_name: Option<String>, url: Option<String> },
    /// Also drops its tracking branches and the upstream of local branches; the server is untouched.
    RemoveRemote(String),
    Pull { rebase: bool },
    Push { force: bool, set_upstream: Option<(String, String)> },
    /// Fast-forwards a local branch that isn't checked out to its upstream.
    UpdateBranch(String),
    /// Fetches and fast-forwards every local branch that isn't checked out. The output is read with
    /// `BranchUpdates::parse`.
    UpdateBranches,
    /// Pushes a local branch that isn't checked out; never forces.
    PushBranch(String),
    /// Pushes a local branch only up to its commit `id`; never forces.
    PushUpTo { branch: String, id: Oid },
    Checkout(String),
    CheckoutRemote(String),
    /// Fetches `head` (a full ref) from `source` (a remote or a URL) and switches to it as the local `branch`, which
    /// may exist already.
    CheckoutPullRequest { branch: String, source: String, head: String },
    CheckoutDetached(Oid),
    CreateBranch { name: String, at: String, checkout: bool },
    /// Deletes local branches with one command (`-D`: the UI warns about a possible loss by looking at the unpushed
    /// commits).
    DeleteBranches(Vec<String>),
    /// An annotated tag if there is a `message`, otherwise a lightweight one.
    CreateTag { name: String, at: Oid, message: Option<String> },
    PushTag { remote: String, name: String },
    /// If `remote` is given, the tag is deleted there first (if the tag there is a different one, nothing is
    /// deleted).
    DeleteTag { name: String, remote: Option<String> },
    /// Doesn't overwrite an existing branch.
    RenameBranch(Rename),
    /// `upstream`: the full ref to track (`refs/remotes/origin/x`); `None` stops tracking.
    SetUpstream { branch: String, upstream: Option<String> },
    /// Creates a merge commit even when a fast-forward is possible.
    Merge(String),
    /// Moves forward without creating a commit; git refuses if the branches have diverged.
    FastForward(String),
    /// Commits everything commit `source` (branch `name`) adds as one new commit on `into`, which must still be
    /// checked out at `onto`. A conflict or a refused commit leaves everything as it was.
    SquashMerge { source: Oid, name: String, into: String, onto: Oid, message: String },
    Rebase(String),
    /// Switches to `target` and merges `source` (drag and drop while the target isn't checked out).
    CheckoutAndMerge { target: String, source: String },
    /// Rebases `branch` onto `onto` (`git rebase onto branch` switches to the branch first).
    RebaseBranch { branch: String, onto: String },
    InteractiveRebase { onto: String, items: Vec<TodoItem> },
    RebaseContinue,
    RebaseSkip,
    RebaseAbort,
    MergeContinue,
    MergeAbort,
    /// Applies the commits in the given order (oldest to newest).
    CherryPick(Vec<Oid>),
    /// Adds the reverse of each commit as a new commit, in the given order (newest to oldest).
    Revert(Vec<Oid>),
    /// Commits the cherry-pick/revert stopped by a conflict and goes on with the later commits (`revert`: which one).
    SequenceContinue { revert: bool },
    /// Leaves out the commit at which several cherry-picks/reverts stopped and goes on with the later ones.
    SequenceSkip,
    /// Aborts a cherry-pick/revert stopped by a conflict (`revert`: which one).
    SequenceAbort { revert: bool },
    /// Moves the checked-out branch (or HEAD) to the commit.
    Reset { to: Oid, mode: ResetMode },
    /// Moves the local `branch` from its commit `from` to `to`, the commit of its remote branch `upstream` (a full ref).
    /// Refused if one of them has moved. Uncommitted changes are kept.
    ResetToUpstream { branch: String, from: Oid, upstream: String, to: Oid },
    Stage(Vec<String>),
    StageAll,
    Unstage(Vec<String>),
    UnstageAll,
    TakeSide { path: String, ours: bool },
    /// Puts files that were already resolved back into conflict; what they hold now is lost. Refused unless all of them
    /// are still as in the snapshot.
    ReopenConflicts(Vec<crate::ResolvedConflict>),
    /// Apply a partial patch: `cached` to the index, `reverse` to take it back (unstage/discard).
    ApplyPatch { patch: String, cached: bool, reverse: bool },
    /// Writes these commits (oldest first) to the file `to`; the repository stays as it is.
    SavePatch { ids: Vec<Oid>, to: PathBuf },
    /// Adds the commits of a patch file to the checked-out branch; a plain diff only changes the files.
    ApplyPatchFile(Arc<crate::PatchFile>),
    /// Discard the unstaged changes in the file; an untracked file is deleted.
    Discard { path: String, untracked: bool },
    /// Same as `Discard` for exactly these files (a folder): `tracked` go back to their staged or committed version.
    DiscardFiles { tracked: Vec<String>, untracked: Vec<String> },
    /// Every staged, unstaged and untracked change; `backup` is the message of the stash that keeps them.
    DiscardAll { backup: Option<String> },
    /// Adds the rule to `.gitignore`; `path` is the file expected to be ignored by it.
    Ignore { pattern: String, path: String },
    /// Git stops tracking this file or folder, which stays on disk. `ignore`: a rule to add to `.gitignore` as well.
    Untrack { path: String, ignore: Option<String> },
    /// Put the version of `path` found in commit `from` (`before`: in its first parent) into the working directory.
    RestoreFile { path: String, from: Oid, before: bool },
    /// `all`: stage all changes first (GitKraken's "Stage Changes to Commit").
    Commit { message: String, amend: bool, all: bool },
    /// Changes only the message of the last commit; staged changes don't go into the commit.
    RewordHead(String),
    /// `Commit`, `RewordHead`, `MergeContinue` or `SequenceContinue` again after a hook refused it, this time without
    /// the hooks. `head`: where HEAD was then.
    WithoutHooks { op: Box<Op>, head: HeadState },
    /// Add the staged changes to this commit of the current branch; later commits are applied on top again.
    AddToCommit(Oid),
    /// Undoes merge commit `id` with a new commit; its parent `keep` is the side that stays.
    RevertMerge { id: Oid, keep: Oid },
    /// Give these commits of HEAD's history another author; dates, messages and files stay the same.
    ChangeAuthor { ids: Vec<Oid>, name: String, email: String },
    /// Creates the branch `name` at `head`, checks it out and sets `branch` back to `base`; the files stay as they are.
    /// `branch` and `head`: what was checked out when the user was asked; refused if that has changed.
    MoveToNewBranch { name: String, branch: String, head: Oid, base: Oid },
    /// Takes these commits out of HEAD's history; the later ones are applied again without them. `branch` and `head`:
    /// as in `MoveToNewBranch`, `None` if detached.
    DropCommits { ids: Vec<Oid>, branch: Option<String>, head: Oid },
    StashPush(Option<String>),
    /// Stashes the changes (staged and unstaged) of this file only.
    StashFile { path: String, message: Option<String> },
    /// Stashes only what is staged.
    StashStaged { message: Option<String> },
    /// The stash keeps its place in the list. `index` and `id`: as in `StashApply`.
    RenameStash { index: usize, id: Oid, name: String },
    /// (index, commit): refused if the position in the list has shifted (a stash was added/dropped from outside).
    StashApply(usize, Oid),
    StashPop(usize, Oid),
    StashDrop(usize, Oid),
    /// Moves the stash to a new branch at the commit it was made on, checked out. `index` and `id`: as in `StashApply`.
    StashBranch { index: usize, id: Oid, name: String },
    /// Check `branch` out in a new folder. `new_from`: create the branch first, at this full ref.
    AddWorktree { path: PathBuf, branch: String, new_from: Option<String> },
    /// Deletes the folder; without `force` git refuses if it has uncommitted or untracked files.
    RemoveWorktree { path: PathBuf, force: bool },
    /// Deletes the branch on the remote. `expected`: the tip of the remote-tracking ref that was shown to the user;
    /// git refuses if the remote has changed since then.
    DeleteRemoteBranch { remote: String, branch: String, expected: Oid },
    /// Undo/Redo: brings the local branches and HEAD to the state `to`. `soft`: `reset --soft`, so that the changes
    /// stay staged when a commit is undone.
    Restore { label: String, to: RefState, soft: bool, undo: bool },
    /// Undo/Redo of a rename. `Restore` would delete the old name and create it again, losing the branch's config
    /// (upstream etc.); this uses `git branch -m` again instead.
    RestoreRename { label: String, rename: Rename, undo: bool },
}

/// Snapshot of HEAD and the local branch tips for Undo/Redo.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RefState {
    /// The checked-out branch; `None` if detached.
    pub head: Option<String>,
    pub head_oid: Oid,
    pub branches: BTreeMap<String, Oid>,
}

/// Reads the ref state if the repository is in its normal state (not in the middle of a merge/rebase).
pub fn ref_state(path: &Path) -> Option<RefState> {
    let repo = Repository::discover(path).ok()?;
    if repo.state() != RepositoryState::Clean || crate::sequence::sequence(&repo).is_some() {
        return None;
    }
    let head = repo.head().ok()?;
    let mut branches = BTreeMap::new();
    for item in repo.branches(Some(BranchType::Local)).ok()? {
        let (b, _) = item.ok()?;
        if let (Ok(Some(name)), Some(id)) = (b.name(), b.get().target()) {
            branches.insert(name.to_owned(), id);
        }
    }
    Some(RefState {
        head: if head.is_branch() { head.shorthand().ok().map(str::to_owned) } else { None },
        head_oid: head.target()?,
        branches,
    })
}

impl Op {
    /// Operations that can go into the Undo list (those that only change refs).
    pub fn undoable(&self) -> bool {
        if let Op::ApplyPatchFile(patch) = self {
            return !patch.commits.is_empty();
        }
        matches!(
            self.asked(),
            Op::Commit { .. }
                | Op::Checkout(_)
                | Op::CheckoutRemote(_)
                | Op::CheckoutPullRequest { .. }
                | Op::CheckoutDetached(_)
                | Op::CreateBranch { .. }
                | Op::DeleteBranches(_)
                | Op::RenameBranch(_)
                | Op::Merge(_)
                | Op::FastForward(_)
                | Op::SquashMerge { .. }
                | Op::Rebase(_)
                | Op::CheckoutAndMerge { .. }
                | Op::RebaseBranch { .. }
                | Op::InteractiveRebase { .. }
                | Op::Pull { .. }
                | Op::UpdateBranch(_)
                | Op::UpdateBranches
                | Op::CherryPick(_)
                | Op::Revert(_)
                | Op::RevertMerge { .. }
                | Op::Reset { .. }
                | Op::ResetToUpstream { .. }
                | Op::RewordHead(_)
                | Op::AddToCommit(_)
                | Op::ChangeAuthor { .. }
                | Op::MoveToNewBranch { .. }
                | Op::DropCommits { .. }
        )
    }

    /// Undo/redo only moves the branch, so that the committed changes end up staged again.
    /// After `ChangeAuthor` the files are the same, so uncommitted changes don't have to stand in the way.
    pub fn soft_undo(&self) -> bool {
        matches!(self.asked(), Op::Commit { .. } | Op::AddToCommit(_) | Op::ChangeAuthor { .. })
    }

    /// What the user asked for, with or without hooks.
    pub fn asked(&self) -> &Op {
        if let Op::WithoutHooks { op, .. } = self { op } else { self }
    }
}

fn restore(repo: &Path, env: &GitEnv, to: &RefState, soft: bool) -> Result<String, OpError> {
    let err = |m: &str| OpError { message: m.into(), rejected: false };
    let from = ref_state(repo).ok_or_else(|| err("Can't undo while a merge or rebase is in progress"))?;
    let git = |args: &[&str]| git(repo, env, false, args, &[], None);
    let set = |name: &str| match to.branches.get(name) {
        Some(id) => git(&["branch", "-f", name, &id.to_string()]),
        None => git(&["branch", "-D", name]),
    };
    let cur = from.head.as_deref();
    let changed = |name: &str| from.branches.get(name) != to.branches.get(name);
    // Branches that aren't checked out are moved/deleted/brought back without touching the working directory.
    let names: BTreeSet<&String> = from.branches.keys().chain(to.branches.keys()).collect();
    for name in names {
        if Some(name.as_str()) != cur && changed(name) {
            set(name)?;
        }
    }
    if to.head != from.head {
        match &to.head {
            Some(b) => git(&["switch", b])?,
            None => git(&["switch", "--detach", &to.head_oid.to_string()])?,
        };
        if let Some(c) = cur
            && changed(c)
        {
            set(c)?;
        }
    } else if from.head_oid != to.head_oid {
        if !soft && !git(&["status", "--porcelain", "--untracked-files=no"])?.is_empty() {
            return Err(err("There are uncommitted changes in the working directory; commit or stash them first."));
        }
        git(&["reset", if soft { "--soft" } else { "--hard" }, &to.head_oid.to_string()])?;
    }
    Ok(String::new())
}

impl Op {
    pub fn network(&self) -> bool {
        matches!(self, Op::CheckoutPullRequest { .. } | Op::Fetch | Op::FetchRemote(_) | Op::Pull { .. } | Op::Push { .. } | Op::UpdateBranch(_) | Op::UpdateBranches | Op::PushBranch(_) | Op::PushUpTo { .. } | Op::PushTag { .. } | Op::DeleteTag { remote: Some(_), .. } | Op::DeleteRemoteBranch { .. })
    }
}

#[derive(Debug, Clone)]
pub struct OpError {
    pub message: String,
    /// The push was rejected as non-fast-forward (a force push is offered after a rebase), or a hook refused the
    /// commit (skipping it is offered).
    pub rejected: bool,
}

pub fn run_op(repo: &Path, env: &GitEnv, op: &Op) -> Result<String, OpError> {
    let net = op.network();
    let git = |args: &[&str]| git(repo, env, net, args, &[], None);
    // Commands that take file paths: `[id].tsx` must not be read as a pattern and affect `i.tsx` too.
    let files = |args: &[&str]| git(&[&["--literal-pathspecs"], args].concat());
    // Is the selected stash still at this position? If not, stop, so that the wrong stash isn't touched.
    let stash = |i: &usize, id: &Oid| -> Result<String, OpError> {
        let name = format!("stash@{{{i}}}");
        if git(&["rev-parse", &name]).ok().as_deref().map(str::trim) != Some(id.to_string().as_str()) {
            return Err(OpError { message: "The stash list changed; refresh it and try again.".into(), rejected: false });
        }
        Ok(name)
    };
    match op {
        Op::Fetch => git(&["fetch", "--all", "--prune"]),
        Op::FetchRemote(name) => git(&["fetch", "--prune", name]),
        Op::AddRemote { name, url } => git(&["remote", "add", "--", name, url]),
        Op::EditRemote { name, new_name, url } => {
            let mut out = String::new();
            // Rename first: if the new name is refused, nothing has changed yet.
            if let Some(new) = new_name {
                out = git(&["remote", "rename", name, new])?;
            }
            if let Some(url) = url {
                out = git(&["remote", "set-url", "--", new_name.as_ref().unwrap_or(name), url])?;
            }
            Ok(out)
        }
        Op::RemoveRemote(name) => git(&["remote", "remove", name]),
        // Like GitKraken: local changes are stashed and applied again after the pull.
        Op::Pull { rebase } => reapplied(
            git(&["pull", "--autostash", if *rebase { "--rebase" } else { "--ff-only" }])?,
            "Pull finished, but reapplying your local changes caused conflicts.\nResolve the conflicted files; your changes are also kept in the stash list (autostash), you can delete it afterwards.",
        ),
        Op::Push { force, set_upstream } => {
            let mut args = vec!["push"];
            if *force {
                args.push("--force-with-lease");
            }
            if let Some((remote, branch)) = set_upstream {
                crate::checkout_pr::check_push(repo)?;
                args.extend(["-u", remote, branch]);
            }
            git(&args)
        }
        Op::UpdateBranch(b) => crate::sync::update_branch(repo, env, b),
        Op::UpdateBranches => crate::update_branches::update_branches(repo, env),
        Op::PushBranch(b) => crate::sync::push_branch(repo, env, b),
        Op::PushUpTo { branch, id } => crate::sync::push_up_to(repo, env, branch, *id),
        Op::Checkout(b) => switch(repo, env, &[b]),
        Op::CheckoutRemote(b) => switch(repo, env, &["--track", b]),
        Op::CheckoutPullRequest { branch, source, head } => crate::checkout_pr::checkout(repo, env, branch, source, head),
        Op::CheckoutDetached(id) => switch(repo, env, &["--detach", &id.to_string()]),
        Op::CreateBranch { name, at, checkout: true } => switch(repo, env, &["-c", name, at]),
        Op::CreateBranch { name, at, checkout: false } => git(&["branch", name, at]),
        Op::DeleteBranches(names) => git(&with_paths(&["branch", "-D", "--"], names)),
        Op::CreateTag { name, at, message: None } => git(&["tag", "--no-sign", "--", name, &at.to_string()]),
        // `--cleanup=whitespace`: lines that start with `#` must not be dropped from the message.
        Op::CreateTag { name, at, message: Some(m) } => {
            let at = at.to_string();
            self::git(repo, env, false, &["tag", "-a", "--cleanup=whitespace", "-F", "-", "--", name, &at], &[], Some(m.as_bytes()))
        }
        Op::PushTag { remote, name } => git(&["push", remote, &format!("refs/tags/{name}")]),
        Op::DeleteTag { name, remote } => {
            if let Some(remote) = remote {
                delete_remote_tag(repo, env, remote, name)?;
            }
            git(&["tag", "-d", "--", name])
        }
        Op::RenameBranch(r) | Op::RestoreRename { rename: r, undo: false, .. } => {
            let out = rename_branch(repo, env, &r.from, &r.to)?;
            if r.untrack.is_some() {
                // The tracking may have been removed in the meantime; the rename is complete anyway.
                let _ = git(&["branch", "--unset-upstream", &r.to]);
            }
            Ok(out)
        }
        Op::RestoreRename { rename: r, undo: true, .. } => {
            let out = rename_branch(repo, env, &r.to, &r.from)?;
            // An upstream chosen after the rename stays.
            if let Some(up) = &r.untrack
                && matches!(crate::upstream::configured_upstream(repo, &r.from), Ok(None))
            {
                // The remote branch may have been deleted (pruned) in the meantime; then there is nothing to link to.
                let _ = git(&["branch", &format!("--set-upstream-to={up}"), &r.from]);
            }
            Ok(out)
        }
        Op::SetUpstream { branch, upstream } => crate::upstream::set_upstream(repo, env, branch, upstream.as_deref()),
        Op::Merge(b) => git(&["merge", "--no-ff", "--no-edit", b]),
        Op::FastForward(b) => git(&["merge", "--ff-only", b]),
        Op::SquashMerge { source, name: _, into, onto, message } => crate::squash_merge::squash_merge(repo, env, *source, into, *onto, message),
        Op::Rebase(b) => rebased(git(&["rebase", "--autostash", b])?),
        Op::CheckoutAndMerge { target, source } => {
            switch(repo, env, &[target])?;
            reapplied(
                git(&["merge", "--autostash", "--no-ff", "--no-edit", source])?,
                "Merge finished, but reapplying your local changes caused conflicts.\nResolve the conflicted files; your changes are also kept in the stash list (autostash), you can delete it afterwards.",
            )
        }
        Op::RebaseBranch { branch, onto } => rebased(git(&["rebase", "--autostash", onto, branch])?),
        Op::InteractiveRebase { onto, items } => interactive_rebase(repo, env, onto, items, &[]),
        // The last step puts the changes back that the rebase had stashed.
        Op::RebaseContinue => rebased(git(&["rebase", "--continue"])?),
        Op::RebaseSkip => rebased(git(&["rebase", "--skip"])?),
        Op::RebaseAbort => rebased(git(&["rebase", "--abort"])?),
        Op::MergeContinue | Op::RewordHead(_) => commit(repo, env, op),
        Op::WithoutHooks { op, head } if matches!(**op, Op::SequenceContinue { .. }) => crate::sequence::proceed(repo, env, op, Some(head)),
        Op::WithoutHooks { op, head } => commit_without_hooks(repo, env, op, head),
        Op::MergeAbort => git(&["merge", "--abort"]),
        Op::CherryPick(ids) => crate::sequence::start(repo, env, false, ids),
        Op::Revert(ids) => crate::sequence::start(repo, env, true, ids),
        Op::RevertMerge { id, keep } => crate::revert_merge::revert_merge(repo, env, *id, *keep),
        Op::SequenceContinue { .. } => crate::sequence::proceed(repo, env, op, None),
        Op::SequenceSkip => crate::sequence::skip(repo, env),
        Op::SequenceAbort { revert } => crate::sequence::abort(repo, env, *revert),
        Op::Reset { to, mode } => {
            let flag = match mode {
                ResetMode::Soft => "--soft",
                ResetMode::Mixed => "--mixed",
                ResetMode::Hard => "--hard",
            };
            git(&["reset", flag, &to.to_string()])
        }
        Op::Stage(paths) => git_on_files(repo, env, &["add", "-A"], paths),
        Op::StageAll => stage_all(repo, env),
        // `restore --staged` needs a commit to restore from; `reset` also works before the first one.
        Op::Unstage(paths) => git_on_files(repo, env, &["reset", "-q"], paths),
        Op::UnstageAll => git(&["reset", "-q"]),
        Op::TakeSide { path, ours } => {
            files(&["checkout", if *ours { "--ours" } else { "--theirs" }, "--", path])?;
            files(&["add", "--", path])
        }
        Op::ReopenConflicts(files) => crate::reopen_conflict::reopen_conflicts(repo, env, files),
        Op::ApplyPatch { patch, cached, reverse } => {
            let mut args = vec!["apply", "--recount", "--whitespace=nowarn"];
            if *cached {
                args.push("--cached");
            }
            if *reverse {
                args.push("--reverse");
            }
            self::git(repo, env, false, &args, &[], Some(patch.as_bytes()))
        }
        Op::SavePatch { ids, to } => crate::patch_file::save_patch(repo, env, ids, to),
        Op::ApplyPatchFile(patch) => crate::patch_file::apply_patch(repo, env, patch),
        Op::Discard { path, untracked } => {
            let file = std::slice::from_ref(path);
            let (tracked, untracked): (&[String], &[String]) = if *untracked { (&[], file) } else { (file, &[]) };
            crate::discard::discard_files(repo, env, tracked, untracked)
        }
        Op::DiscardFiles { tracked, untracked } => crate::discard::discard_files(repo, env, tracked, untracked),
        Op::Ignore { pattern, path } => {
            let fail = |message: String| OpError { message, rejected: false };
            crate::ignore::append_ignore(repo, pattern).map_err(fail)?;
            // A rule with higher precedence (such as `!name` in a subfolder) can override the added one.
            git(&["check-ignore", "-q", "--", path]).map_err(|_| {
                fail("The rule was added to .gitignore, but the file is still not ignored: another ignore rule overrides it.".into())
            })
        }
        Op::Untrack { path, ignore } => crate::untrack::untrack(repo, env, path, ignore.as_deref()),
        Op::RestoreFile { path, from, before } => restore_file(repo, env, path, *from, *before),
        Op::Commit { all, .. } => {
            if *all {
                stage_all(repo, env)?;
            }
            commit(repo, env, op)
        }
        Op::AddToCommit(id) => crate::fixup::add_to_commit(repo, env, *id),
        Op::ChangeAuthor { ids, name, email } => crate::change_author::change_author(repo, env, ids, name, email),
        Op::ResetToUpstream { branch, from, upstream, to } => crate::reset_upstream::reset_to_upstream(repo, env, branch, *from, upstream, *to),
        Op::MoveToNewBranch { name, branch, head, base } => crate::move_commits::move_commits(repo, env, name, branch, *head, *base),
        Op::DropCommits { ids, branch, head } => crate::drop_commits::drop_commits(repo, env, ids, branch.as_deref(), *head),
        Op::StashPush(msg) => match msg {
            Some(m) => git(&["stash", "push", "-u", "-m", m]),
            None => git(&["stash", "push", "-u"]),
        },
        Op::AddWorktree { path, branch, new_from } => {
            let path = path.to_string_lossy();
            match new_from {
                None => git(&["worktree", "add", "--", &path, branch]),
                Some(from) => {
                    let track = if from.starts_with("refs/remotes/") { "--track" } else { "--no-track" };
                    git(&["worktree", "add", track, "-b", branch, "--", &path, from])
                }
            }
        }
        Op::RemoveWorktree { path, force } => {
            let path = path.to_string_lossy();
            let mut args = vec!["worktree", "remove"];
            if *force {
                args.push("--force");
            }
            args.extend(["--", &path]);
            git(&args)
        }
        Op::DiscardAll { backup } => crate::discard::discard_all(repo, env, backup.as_deref()),
        Op::StashFile { path, message } => crate::stash::push_file(repo, env, path, message.as_deref()),
        Op::StashStaged { message } => crate::stash_staged::push_staged(repo, env, message.as_deref()),
        Op::RenameStash { index, id, name } => crate::rename_stash::rename_stash(repo, *index, *id, name),
        Op::StashApply(i, id) => git(&["stash", "apply", &stash(i, id)?]),
        Op::StashPop(i, id) => git(&["stash", "pop", &stash(i, id)?]),
        Op::StashDrop(i, id) => git(&["stash", "drop", &stash(i, id)?]),
        Op::StashBranch { index, id, name } => {
            stash(index, id)?;
            crate::stash_branch::stash_to_branch(repo, env, *id, name)?;
            stash(index, id).and_then(|s| git(&["stash", "drop", &s])).map_err(|e| OpError {
                message: format!("The changes are on the new branch, but the stash couldn't be removed from the list.\n{}", e.message),
                ..e
            })
        }
        Op::DeleteRemoteBranch { remote, branch, expected } => {
            let full = format!("refs/heads/{branch}");
            let lease = format!("--force-with-lease={full}:{expected}");
            let refspec = format!(":{full}");
            git(&["push", &lease, "--", remote, &refspec]).map_err(|e| {
                if e.message.contains("stale info") {
                    OpError {
                        message: "The branch on the remote has changed or is already gone, so nothing was deleted. Fetch and try again.".into(),
                        rejected: false,
                    }
                } else {
                    e
                }
            })
        }
        Op::Restore { to, soft, .. } => restore(repo, env, to, *soft),
    }
}

/// Leaves conflicted files alone: staging them would mark them resolved with the conflict markers still inside.
fn stage_all(repo: &Path, env: &GitEnv) -> Result<String, OpError> {
    let lib = |e: git2::Error| OpError { message: e.message().into(), rejected: false };
    let index = Repository::open(repo).and_then(|r| r.index()).map_err(lib)?;
    if !index.has_conflicts() {
        return git(repo, env, false, &["add", "-A"], &[], None);
    }
    // The other files are named one by one: an `exclude` pathspec did not keep the conflicted ones out everywhere.
    let mut conflicted = BTreeSet::new();
    for c in index.conflicts().map_err(lib)? {
        let c = c.map_err(lib)?;
        conflicted.extend([c.ancestor, c.our, c.their].into_iter().flatten().map(|e| String::from_utf8_lossy(&e.path).into_owned()));
    }
    let changed = stdout(repo, env, &["ls-files", "-z", "--modified", "--deleted", "--others", "--exclude-standard"])?;
    let paths: BTreeSet<String> = changed.split('\0').filter(|p| !p.is_empty() && !conflicted.contains(*p)).map(str::to_owned).collect();
    git_on_files(repo, env, &["add", "-A"], &Vec::from_iter(paths))
}

/// Git's own `--autostash` reports conflicts from putting the changes back only in its output, not as a failure.
fn reapplied(out: String, conflict: &str) -> Result<String, OpError> {
    if out.contains("resulted in conflicts") {
        return Err(OpError { message: conflict.into(), rejected: false });
    }
    Ok(out)
}

pub(crate) fn rebased(out: String) -> Result<String, OpError> {
    reapplied(
        out,
        "Rebase finished, but reapplying your local changes caused conflicts.\nResolve the conflicted files; your changes are also kept in the stash list (autostash), you can delete it afterwards.",
    )
}

/// `git switch` has no `--autostash`: when uncommitted changes block it, stash them, switch and put them back.
pub(crate) fn switch(repo: &Path, env: &GitEnv, args: &[&str]) -> Result<String, OpError> {
    let git = |args: &[&str]| git(repo, env, false, args, &[], None);
    let switch = || git(&[&["switch"], args].concat());
    let blocked = match switch() {
        Err(e) if e.message.contains("Your local changes to the following files would be overwritten") => e,
        other => return other,
    };
    let top = || git(&["rev-parse", "-q", "--verify", "refs/stash"]).ok();
    let before = top();
    git(&["stash", "push", "-m", "autostash"])?;
    // Nothing was stashed: popping now would take an older stash of the user.
    if top() == before {
        return Err(blocked);
    }
    let switched = switch();
    // `--index` keeps staged files staged; git refuses it before touching anything if the staged part conflicts.
    let popped = git(&["stash", "pop", "--index"]).or_else(|_| git(&["stash", "pop"]));
    match (switched, popped) {
        (switched, Ok(_)) => switched,
        (Ok(_), Err(_)) => Err(OpError {
            message: "Checkout finished, but reapplying your local changes caused conflicts.\nResolve the conflicted files; your changes are also kept in the stash list (autostash), you can delete it afterwards.".into(),
            rejected: false,
        }),
        (Err(e), Err(_)) => Err(OpError {
            message: format!("Checkout failed and your local changes couldn't be put back; they are in the stash list (autostash).\n{}", e.message),
            rejected: false,
        }),
    }
}

/// Does nothing if the tag isn't on the remote; refuses to delete it if it points to another object (someone moved
/// it).
fn delete_remote_tag(repo: &Path, env: &GitEnv, remote: &str, name: &str) -> Result<(), OpError> {
    let git = |net: bool, args: &[&str]| git(repo, env, net, args, &[], None);
    let full = format!("refs/tags/{name}");
    let listed = git(true, &["ls-remote", "--refs", remote, &full])?;
    let Some(theirs) = listed.lines().find_map(|l| l.split_once('\t').filter(|(_, r)| *r == full).map(|(id, _)| id)) else {
        return Ok(());
    };
    if git(false, &["rev-parse", "--verify", &full])?.lines().next() != Some(theirs) {
        return Err(OpError {
            message: "The tag on the remote is different from your local tag, so nothing was deleted.".into(),
            rejected: false,
        });
    }
    // Lease: git refuses if the tag is moved between the check and the deletion.
    git(true, &["push", &format!("--force-with-lease={full}:{theirs}"), remote, &format!(":{full}")])?;
    Ok(())
}

/// Whether git would accept this tag name.
pub fn valid_tag_name(name: &str) -> bool {
    !name.starts_with('-') && git2::Reference::is_valid_name(&format!("refs/tags/{name}"))
}

/// Doesn't overwrite an existing branch. If only the letter case changes (`Fix` → `fix`), `-m` says "already exists"
/// on Windows and macOS; `-M` is safe when there is no separate branch with that name.
fn rename_branch(repo: &Path, env: &GitEnv, from: &str, to: &str) -> Result<String, OpError> {
    let git = |args: &[&str]| git(repo, env, false, args, &[], None);
    let case_only = from.to_lowercase() == to.to_lowercase()
        && !git(&["for-each-ref", "--format=%(refname:lstrip=2)", "refs/heads"])?.lines().any(|b| b == to);
    git(&["branch", if case_only { "-M" } else { "-m" }, "--", from, to])
}

/// Git's rules for branch names (a space, `..`, a leading `-` etc. are refused).
pub fn valid_branch_name(name: &str) -> bool {
    git2::Branch::name_is_valid(name).unwrap_or(false)
}

fn with_paths<'a>(head: &[&'a str], paths: &'a [String]) -> Vec<&'a str> {
    head.iter().copied().chain(paths.iter().map(String::as_str)).collect()
}

/// Runs `args` on exactly these files, in several steps if the list doesn't fit on one command line.
pub(crate) fn git_on_files(repo: &Path, env: &GitEnv, args: &[&str], paths: &[String]) -> Result<String, OpError> {
    let head = [&["--literal-pathspecs"], args, &["--"]].concat();
    let mut out = String::new();
    for part in chunks(paths) {
        out = git(repo, env, false, &with_paths(&head, part), &[], None)?;
    }
    Ok(out)
}

/// Splits the paths so that each part fits on a command line (32k characters on Windows).
pub(crate) fn chunks(paths: &[String]) -> Vec<&[String]> {
    const MAX: usize = 16_000;
    let (mut out, mut start, mut len) = (Vec::new(), 0, 0);
    for (i, path) in paths.iter().enumerate() {
        // Quotes and the space between two arguments.
        let l = path.len() + 3;
        if i > start && len + l > MAX {
            out.push(&paths[start..i]);
            (start, len) = (i, 0);
        }
        len += l;
    }
    if start < paths.len() {
        out.push(&paths[start..]);
    }
    out
}

pub(crate) fn git(
    repo: &Path,
    env: &GitEnv,
    network: bool,
    args: &[&str],
    extra_env: &[(&str, String)],
    input: Option<&[u8]>,
) -> Result<String, OpError> {
    let mut cmd = env.command(repo, network);
    cmd.args(args);
    for (k, v) in extra_env {
        cmd.env(k, v);
    }
    let out = run(cmd, input).map_err(|e| OpError { message: format!("Couldn't run git: {e}"), rejected: false })?;
    let text = format!("{}{}", out.stdout, out.stderr).trim().to_owned();
    if out.ok {
        return Ok(text);
    }
    let rejected = ["[rejected]", "non-fast-forward", "fetch first", "stale info"]
        .iter()
        .any(|m| out.stderr.contains(m));
    let text = without_hints(&text);
    Err(OpError { message: if text.is_empty() { NO_REASON.into() } else { text }, rejected })
}

/// Drops git's `hint:` lines, which say what to type in a terminal; the app has buttons for that. If there is nothing
/// else, they stay.
fn without_hints(text: &str) -> String {
    let kept: Vec<&str> = text.lines().filter(|l| !l.starts_with("hint:")).collect();
    let kept = kept.join("\n").trim().to_owned();
    if kept.is_empty() { text.to_owned() } else { kept }
}

/// We write the todo list ourselves and feed it to `git rebase -i` through GIT_SEQUENCE_EDITOR (GitKraken's
/// approach). To avoid opening an editor, reword is applied as `pick` + `exec git commit --amend`.
/// `options`: more options for `git rebase`.
pub(crate) fn interactive_rebase(repo: &Path, env: &GitEnv, onto: &str, items: &[TodoItem], options: &[&str]) -> Result<String, OpError> {
    let io = |e: std::io::Error| OpError { message: e.to_string(), rejected: false };
    let git_dir = Repository::open(repo)
        .map_err(|e| OpError { message: e.message().to_owned(), rejected: false })?
        .path()
        .to_path_buf();

    // Clean up the reword message files left from a previous rebase (the execs read them while a rebase is running).
    for e in std::fs::read_dir(&git_dir).into_iter().flatten().flatten() {
        if e.file_name().to_string_lossy().starts_with("gc-reword-") {
            let _ = std::fs::remove_file(e.path());
        }
    }
    let mut todo = String::new();
    for (i, it) in items.iter().enumerate() {
        match it.action {
            TodoAction::Reword => {
                let msg_file = git_dir.join(format!("gc-reword-{i}.txt"));
                std::fs::write(&msg_file, &it.message).map_err(io)?;
                let _ = writeln!(todo, "pick {}", it.id);
                let _ = writeln!(todo, "exec git commit --amend --only --allow-empty -F \"{}\"", slash(&msg_file));
            }
            action => {
                let _ = writeln!(todo, "{} {} {}", action.label(), it.id, it.summary);
            }
        }
    }
    let todo_file = git_dir.join("gc-rebase-todo");
    std::fs::write(&todo_file, todo).map_err(io)?;

    let editor = format!("\"{}\" {SEQ_EDITOR_ARG}", slash(&env.helper_exe));
    git(
        repo,
        env,
        false,
        &[&["rebase", "-i"], options, &[onto]].concat(),
        &[("GIT_SEQUENCE_EDITOR", editor), (TODO_ENV, todo_file.to_string_lossy().into_owned())],
        None,
    )
}

pub fn init_repo(dir: &Path, env: &GitEnv) -> Result<String, OpError> {
    git(dir, env, false, &["init"], &[], None)
}

/// Folder name from a clone URL: `.../web.git` → `web`.
pub fn repo_dir_name(url: &str) -> String {
    let last = url.trim_end_matches('/').rsplit(['/', ':', '\\']).next().unwrap_or("");
    last.strip_suffix(".git").unwrap_or(last).to_owned()
}

pub fn short(id: Oid) -> String {
    id.to_string()[..7].to_owned()
}

#[cfg(test)]
mod tests {
    use super::{chunks, repo_dir_name, without_hints};

    #[test]
    fn advice_for_the_terminal_is_left_out() {
        let conflict = "CONFLICT (modify/delete): a.txt deleted in x and modified in HEAD.\nerror: could not revert be4ed56... Merge\nhint: After resolving the conflicts, mark them with\nhint: \"git add/rm <pathspec>\", then run\nhint:\nhint: run \"git revert --abort\".";
        assert_eq!(without_hints(conflict), "CONFLICT (modify/delete): a.txt deleted in x and modified in HEAD.\nerror: could not revert be4ed56... Merge");
        assert_eq!(without_hints("hint: only this"), "hint: only this");
        assert_eq!(without_hints("fatal: no"), "fatal: no");
    }

    #[test]
    fn chunks_keep_every_path_and_stay_short() {
        let paths: Vec<String> = (0..500).map(|i| format!("{}{i}", "p".repeat(100))).chain(["q".repeat(20_000), "r".into()]).collect();
        let parts = chunks(&paths);
        assert_eq!(parts.concat(), paths);
        assert!(parts.iter().all(|p| p.len() == 1 || p.iter().map(|s| s.len() + 3).sum::<usize>() <= 16_000));
        assert!(chunks(&[]).is_empty());
    }

    #[test]
    fn dir_name_from_clone_urls() {
        assert_eq!(repo_dir_name("https://github.com/acme/web.git"), "web");
        assert_eq!(repo_dir_name("git@github.com:acme/web.git"), "web");
        assert_eq!(repo_dir_name("https://dev.azure.com/org/proj/_git/api/"), "api");
    }
}

#[cfg(test)]
mod apply_tests {
    use super::*;
    use crate::{file_diff, partial_patch, DiffSource};

    #[test]
    fn deletes_remote_branch_only_if_unchanged() {
        let root = std::env::temp_dir().join(format!("gc-remote-delete-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let (server, dir) = (root.join("server.git"), root.join("work"));
        Repository::init_bare(&server).unwrap();
        Repository::init(&dir).unwrap();
        let env = GitEnv { identity: Some(("t".into(), "t@example.com".into())), ..GitEnv::default() };
        let out = |repo: &Path, args: &[&str]| git(repo, &env, false, args, &[], None).unwrap();
        let commit = |message: &str| {
            run_op(&dir, &env, &Op::Commit { message: message.into(), amend: false, all: false }).unwrap();
        };
        out(&dir, &["remote", "add", "team/origin", server.to_str().unwrap()]);
        std::fs::write(dir.join("f.txt"), "1").unwrap();
        out(&dir, &["add", "-A"]);
        commit("bir");
        out(&dir, &["switch", "-c", "feature/x"]);
        std::fs::write(dir.join("f.txt"), "2").unwrap();
        out(&dir, &["add", "-A"]);
        commit("iki");
        // A tag with the same name must not make the deletion ambiguous.
        out(&dir, &["tag", "feature/x"]);
        out(&dir, &["push", "team/origin", "refs/heads/feature/x:refs/heads/feature/x"]);
        let id = |rev: &str| Oid::from_str(out(&dir, &["rev-parse", rev]).trim()).unwrap();
        let delete = |expected| {
            let op = Op::DeleteRemoteBranch { remote: "team/origin".into(), branch: "feature/x".into(), expected };
            run_op(&dir, &env, &op)
        };
        let heads = || out(&server, &["for-each-ref", "--format=%(refname)", "refs/heads"]);

        // Nothing is lost while a local branch and a tag also hold the commit; 1 once only the remote has it.
        let only_here = || crate::remote_only_count(&dir, "team/origin/feature/x").unwrap();
        assert_eq!(only_here(), 0);
        out(&dir, &["switch", "--detach", "HEAD~1"]);
        out(&dir, &["tag", "-d", "feature/x"]);
        out(&dir, &["branch", "-m", "feature/x", "yedek"]);
        out(&dir, &["symbolic-ref", "refs/remotes/team/origin/HEAD", "refs/remotes/team/origin/feature/x"]);
        assert_eq!(only_here(), 0);
        let tip = id("yedek");
        out(&dir, &["branch", "-D", "yedek"]);
        assert_eq!(only_here(), 1);
        out(&dir, &["symbolic-ref", "--delete", "refs/remotes/team/origin/HEAD"]);
        out(&dir, &["branch", "feature/x", &tip.to_string()]);
        out(&dir, &["tag", "feature/x", &tip.to_string()]);
        out(&dir, &["switch", "feature/x"]);

        // If the tip on the remote differs from the one shown, it isn't touched.
        assert!(delete(id("HEAD~1")).unwrap_err().message.contains("Fetch and try again"));
        assert_eq!(heads(), "refs/heads/feature/x");

        delete(id("HEAD")).unwrap();
        assert_eq!(heads(), "");
        // The remote-tracking ref goes too; the local branch and the tag stay.
        assert_eq!(out(&dir, &["for-each-ref", "--format=%(refname)"]).lines().filter(|r| r.contains("feature/x")).count(), 2);

        // A branch that is already deleted.
        assert!(delete(tip).is_err());
        let _ = std::fs::remove_dir_all(&root);
    }

    /// In a real repository: undo / redo a commit, creating+checking out a branch and deleting a branch.
    #[test]
    fn undo_redo_restores_refs() {
        let dir = std::env::temp_dir().join(format!("gc-undo-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        Repository::init(&dir).unwrap();
        let env = GitEnv { identity: Some(("t".into(), "t@example.com".into())), ..GitEnv::default() };
        let run = |op: Op| run_op(&dir, &env, &op).unwrap();
        let undoable = |op: Op| {
            let before = ref_state(&dir).unwrap();
            run(op);
            (before, ref_state(&dir).unwrap())
        };
        let restore = |to: &RefState, soft: bool| run(Op::Restore { label: String::new(), to: to.clone(), soft, undo: true });

        std::fs::write(dir.join("f.txt"), "1\n").unwrap();
        run(Op::StageAll);
        run(Op::Commit { message: "ilk".into(), amend: false, all: false });
        std::fs::write(dir.join("f.txt"), "2\n").unwrap();
        run(Op::StageAll);
        let (before, after) = undoable(Op::Commit { message: "ikinci".into(), amend: false, all: false });
        restore(&before, true);
        assert_eq!(ref_state(&dir).unwrap(), before);
        // Soft undo: the change stays staged.
        assert!(run(Op::Restore { label: String::new(), to: before.clone(), soft: true, undo: true }).is_empty());
        assert!(!git(&dir, &env, false, &["diff", "--cached", "--name-only"], &[], None).unwrap().is_empty());
        restore(&after, true);
        assert_eq!(ref_state(&dir).unwrap(), after);

        let main = after.head.clone().unwrap();
        let (before, after) = undoable(Op::CreateBranch { name: "yeni".into(), at: "HEAD~1".into(), checkout: true });
        assert_eq!(after.head.as_deref(), Some("yeni"));
        restore(&before, false);
        assert_eq!(ref_state(&dir).unwrap(), before);
        restore(&after, false);
        assert_eq!(ref_state(&dir).unwrap(), after);

        run(Op::Checkout(main));
        let (before, _) = undoable(Op::DeleteBranches(vec!["yeni".into()]));
        restore(&before, false);
        assert_eq!(ref_state(&dir).unwrap(), before);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Uncommitted changes that block a checkout are carried over; an older stash is never touched.
    #[test]
    fn checkout_stashes_blocking_changes_and_puts_them_back() {
        let dir = std::env::temp_dir().join(format!("gc-autostash-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        Repository::init(&dir).unwrap();
        let env = GitEnv { identity: Some(("t".into(), "t@example.com".into())), ..GitEnv::default() };
        let run = |op: Op| run_op(&dir, &env, &op);
        let out = |args: &[&str]| git(&dir, &env, false, args, &[], None).unwrap();
        let write = |text: &str| std::fs::write(dir.join("f.txt"), text).unwrap();
        let read = || std::fs::read_to_string(dir.join("f.txt")).unwrap().replace('\r', "");
        let commit = |message: &str| run(Op::Commit { message: message.into(), amend: false, all: true }).unwrap();
        out(&["config", "core.autocrlf", "false"]);

        write("1\n2\n3\n4\n5\n6\n7\n");
        std::fs::write(dir.join("gone.txt"), "x").unwrap();
        commit("base");
        let main = ref_state(&dir).unwrap().head.unwrap();
        run(Op::CreateBranch { name: "other".into(), at: "HEAD".into(), checkout: true }).unwrap();
        write("one\n2\n3\n4\n5\n6\n7\n");
        commit("other");
        run(Op::Checkout(main.clone())).unwrap();
        write("older stash\n");
        run(Op::StashPush(Some("mine".into()))).unwrap();

        // Different lines: carried over, still staged.
        write("1\n2\n3\n4\n5\n6\nseven\n");
        run(Op::StageAll).unwrap();
        run(Op::Checkout("other".into())).unwrap();
        assert_eq!(read(), "one\n2\n3\n4\n5\n6\nseven\n");
        assert_eq!(out(&["diff", "--cached", "--name-only"]), "f.txt");
        assert_eq!(out(&["stash", "list"]).lines().count(), 1);

        // Dropping a branch onto another carries them over both the checkout and the merge.
        run(Op::CheckoutAndMerge { target: main.clone(), source: "other".into() }).unwrap();
        assert_eq!(read(), "one\n2\n3\n4\n5\n6\nseven\n");
        assert_eq!(out(&["stash", "list"]).lines().count(), 1);

        // Same line: the checkout is done, the file is conflicted and the changes stay in the stash.
        out(&["reset", "--hard", "HEAD~1"]);
        write("ONE\n2\n3\n4\n5\n6\n7\n");
        let e = run(Op::Checkout("other".into())).unwrap_err();
        assert!(e.message.starts_with("Checkout finished"), "{}", e.message);
        assert_eq!(ref_state(&dir).unwrap().head.as_deref(), Some("other"));
        std::fs::write(dir.join("a.txt"), "new").unwrap();
        std::fs::remove_file(dir.join("gone.txt")).unwrap();
        let snap = crate::load(&dir, 10).unwrap();
        assert_eq!((snap.conflicts(), snap.unstaged[0].path.as_str()), (1, "f.txt"), "conflicted files come first");
        // Staging everything else doesn't mark the conflict as resolved, and it can't be committed by accident.
        run(Op::StageAll).unwrap();
        let snap = crate::load(&dir, 10).unwrap();
        assert_eq!((snap.conflicts(), snap.unstaged.len()), (1, 1));
        assert_eq!(snap.staged.iter().map(|f| f.path.as_str()).collect::<Vec<_>>(), ["a.txt", "gone.txt"]);
        assert!(run(Op::Commit { message: "x".into(), amend: false, all: true }).is_err());
        assert_eq!(out(&["stash", "list"]).lines().count(), 2);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Merge creates a commit even when a fast-forward is possible; FastForward doesn't, and refuses if it isn't
    /// possible.
    #[test]
    fn merge_creates_commit_and_fast_forward_does_not() {
        let dir = std::env::temp_dir().join(format!("gc-merge-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        Repository::init(&dir).unwrap();
        let env = GitEnv { identity: Some(("t".into(), "t@example.com".into())), ..GitEnv::default() };
        let run = |op: Op| run_op(&dir, &env, &op).unwrap();
        let commit = |n: &str| {
            std::fs::write(dir.join(n), n).unwrap();
            run(Op::StageAll);
            run(Op::Commit { message: n.into(), amend: false, all: false });
        };
        let head = || {
            let repo = Repository::open(&dir).unwrap();
            let c = repo.head().unwrap().peel_to_commit().unwrap();
            (c.summary().unwrap().unwrap().to_owned(), c.parent_count())
        };

        commit("ilk");
        run(Op::CreateBranch { name: "development".into(), at: "HEAD".into(), checkout: true });
        run(Op::CreateBranch { name: "release/1".into(), at: "HEAD".into(), checkout: true });
        commit("ikinci");
        run(Op::Checkout("development".into()));
        run(Op::Merge("release/1".into()));
        assert_eq!(head(), ("Merge branch 'release/1' into development".into(), 2));

        run(Op::CheckoutAndMerge { target: "release/1".into(), source: "development".into() });
        assert_eq!(head(), ("Merge branch 'development' into release/1".into(), 2));

        run(Op::Checkout("development".into()));
        run(Op::FastForward("release/1".into()));
        assert_eq!(head(), ("Merge branch 'development' into release/1".into(), 2));

        commit("yerel");
        run(Op::Checkout("release/1".into()));
        commit("ayrı");
        assert!(run_op(&dir, &env, &Op::FastForward("development".into())).is_err());
        assert_eq!(head(), ("ayrı".into(), 1));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// In a real repository: the kinds of reset leave the changes in the right place; cherry-pick and revert add a
    /// commit.
    #[test]
    fn reset_cherry_pick_and_revert() {
        let dir = std::env::temp_dir().join(format!("gc-reset-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        Repository::init(&dir).unwrap();
        let env = GitEnv { identity: Some(("t".into(), "t@example.com".into())), ..GitEnv::default() };
        let run = |op: Op| run_op(&dir, &env, &op).unwrap();
        // Line ending warnings on stderr (LF→CRLF on Windows) must not get into the output: first line only.
        let out = |args: &[&str]| git(&dir, &env, false, args, &[], None).unwrap().lines().next().unwrap_or("").to_owned();
        let head = || Oid::from_str(out(&["rev-parse", "HEAD"]).trim()).unwrap();
        let commit = |text: &str| {
            std::fs::write(dir.join("f.txt"), text).unwrap();
            run(Op::Commit { message: text.trim().into(), amend: false, all: true });
            head()
        };
        let first = commit("1\n");
        commit("2\n");
        // Only the message changes; the staged change doesn't go into the commit and stays staged.
        std::fs::write(dir.join("f.txt"), "staged\n").unwrap();
        run(Op::StageAll);
        run(Op::RewordHead("iki\n\nayrıntı".into()));
        assert_eq!(out(&["log", "-1", "--format=%s"]), "iki");
        assert_eq!(out(&["diff", "--cached", "--name-only"]), "f.txt");
        run(Op::Reset { to: head(), mode: ResetMode::Hard });
        run(Op::Reset { to: first, mode: ResetMode::Soft });
        assert_eq!((head(), out(&["diff", "--cached", "--name-only"])), (first, "f.txt".into()));
        run(Op::Reset { to: first, mode: ResetMode::Mixed });
        assert_eq!(out(&["diff", "--cached", "--name-only"]), "");
        assert_eq!(out(&["diff", "--name-only"]), "f.txt");
        run(Op::Reset { to: first, mode: ResetMode::Hard });
        assert_eq!(out(&["status", "--porcelain"]), "");

        // Take the commit from the side branch to the main branch, then revert it.
        let main = out(&["branch", "--show-current"]);
        run(Op::CreateBranch { name: "yan".into(), at: "HEAD".into(), checkout: true });
        std::fs::write(dir.join("g.txt"), "g\n").unwrap();
        run(Op::Commit { message: "g".into(), amend: false, all: true });
        let side = head();
        run(Op::Checkout(main));
        run(Op::CherryPick(vec![side]));
        assert!(dir.join("g.txt").exists());
        run(Op::Revert(vec![head()]));
        assert!(!dir.join("g.txt").exists());
        assert_eq!(out(&["rev-list", "--count", "HEAD"]), "3");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// If the stash list has shifted (a new stash was added after the selected one), the wrong stash isn't deleted.
    #[test]
    fn stash_drop_refuses_shifted_index() {
        let dir = std::env::temp_dir().join(format!("gc-stash-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        Repository::init(&dir).unwrap();
        let env = GitEnv { identity: Some(("t".into(), "t@example.com".into())), ..GitEnv::default() };
        let run = |op: Op| run_op(&dir, &env, &op);
        let top = || Oid::from_str(git(&dir, &env, false, &["rev-parse", "stash@{0}"], &[], None).unwrap().trim()).unwrap();
        std::fs::write(dir.join("f.txt"), "1\n").unwrap();
        // all: a new file that isn't staged goes into the commit too.
        run(Op::Commit { message: "ilk".into(), amend: false, all: true }).unwrap();
        assert!(git(&dir, &env, false, &["status", "--porcelain"], &[], None).unwrap().is_empty());
        std::fs::write(dir.join("f.txt"), "2\n").unwrap();
        run(Op::StashPush(None)).unwrap();
        let first = top();
        std::fs::write(dir.join("f.txt"), "3\n").unwrap();
        run(Op::StashPush(None)).unwrap(); // "first" is stash@{1} now
        assert!(run(Op::StashDrop(0, first)).is_err());
        assert_ne!(top(), first, "yeni stash silinmemeli");
        run(Op::StashDrop(1, first)).unwrap();
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The stash details show both changed and untracked files.
    #[test]
    fn stash_details_include_untracked_files() {
        let dir = std::env::temp_dir().join(format!("gc-stash-details-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        Repository::init(&dir).unwrap();
        let env = GitEnv { identity: Some(("t".into(), "t@example.com".into())), ..GitEnv::default() };
        let run = |op: Op| run_op(&dir, &env, &op).unwrap();
        std::fs::write(dir.join("f.txt"), "1\n").unwrap();
        run(Op::Commit { message: "ilk".into(), amend: false, all: true });
        std::fs::write(dir.join("f.txt"), "2\n").unwrap();
        std::fs::write(dir.join("new.txt"), "new\n").unwrap();
        run(Op::StashPush(None));
        let id = Oid::from_str(git(&dir, &env, false, &["rev-parse", "stash@{0}"], &[], None).unwrap().trim()).unwrap();
        let d = crate::commit_details(&dir, id).unwrap();
        let files: Vec<_> = d.files.iter().map(|f| (f.path.as_str(), f.change)).collect();
        assert_eq!(files, [("f.txt", crate::Change::Modified), ("new.txt", crate::Change::Added)]);
        assert_eq!((d.additions, d.deletions), (2, 1));
        for (file, text) in [("f.txt", "2"), ("new.txt", "new")] {
            let fd = file_diff(&dir, DiffSource::Commit(id), file, false).unwrap();
            assert_eq!(fd.hunks.len(), 1);
            assert_eq!(fd.hunks[0].lines.last().unwrap().text, text);
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn adds_fetches_edits_and_removes_remotes() {
        let root = std::env::temp_dir().join(format!("gc-remote-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let (server, dir) = (root.join("server"), root.join("local"));
        Repository::init(&server).unwrap();
        Repository::init(&dir).unwrap();
        let env = GitEnv { identity: Some(("t".into(), "t@example.com".into())), ..GitEnv::default() };
        let run = |repo: &Path, op: Op| run_op(repo, &env, &op);
        std::fs::write(server.join("f.txt"), "1\n").unwrap();
        run(&server, Op::Commit { message: "server".into(), amend: false, all: true }).unwrap();
        std::fs::write(dir.join("g.txt"), "1\n").unwrap();
        run(&dir, Op::Commit { message: "local".into(), amend: false, all: true }).unwrap();
        let load = || crate::load(&dir, 50).unwrap();

        run(&dir, Op::AddRemote { name: "origin".into(), url: slash(&server) }).unwrap();
        assert!(run(&dir, Op::AddRemote { name: "origin".into(), url: slash(&server) }).is_err());
        run(&dir, Op::FetchRemote("origin".into())).unwrap();
        let server_branch = crate::load(&server, 50).unwrap().head_branch.unwrap();
        let tracking = format!("origin/{server_branch}");
        git(&dir, &env, false, &["branch", "--track", "mine", &tracking], &[], None).unwrap();
        let info = crate::remote_usage(&dir, "origin").unwrap();
        assert_eq!((info.branches, info.upstream_of, info.only_here), (1, vec!["mine".to_owned()], 0));

        run(&dir, Op::EditRemote { name: "origin".into(), new_name: Some("up".into()), url: None }).unwrap();
        let s = load();
        assert_eq!(s.remotes, [("up".to_owned(), slash(&server))]);
        let mine = s.branches.iter().find(|b| b.name == "mine").unwrap();
        assert_eq!(mine.upstream, Some(format!("up/{server_branch}")));

        let other = slash(&root.join("elsewhere"));
        run(&dir, Op::EditRemote { name: "up".into(), new_name: None, url: Some(other.clone()) }).unwrap();
        assert_eq!(load().remotes, [("up".to_owned(), other)]);

        // Without the local branch the server commit is only reachable through the remote.
        run(&dir, Op::DeleteBranches(vec!["mine".into()])).unwrap();
        let info = crate::remote_usage(&dir, "up").unwrap();
        assert_eq!((info.branches, info.upstream_of.len(), info.only_here), (1, 0, 1));
        run(&dir, Op::RemoveRemote("up".into())).unwrap();
        let s = load();
        assert!(s.remotes.is_empty() && s.branches.iter().all(|b| b.remote.is_none()));
        let _ = std::fs::remove_dir_all(&root);
    }

    /// In a real repository: stage only one of two changes, then discard the other one.
    #[test]
    fn stages_and_discards_selected_lines() {
        let dir = std::env::temp_dir().join(format!("gc-apply-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let repo = Repository::init(&dir).unwrap();
        let file = dir.join("f.txt");
        std::fs::write(&file, "a\nb\nc\nd\n").unwrap();
        let mut index = repo.index().unwrap();
        index.add_path(Path::new("f.txt")).unwrap();
        let tree = repo.find_tree(index.write_tree().unwrap()).unwrap();
        index.write().unwrap();
        let sig = git2::Signature::now("t", "t@example.com").unwrap();
        repo.commit(Some("HEAD"), &sig, &sig, "ilk", &tree, &[]).unwrap();
        std::fs::write(&file, "A\nb\nc\nD\n").unwrap();

        let env = GitEnv::default();
        let staged_text = |repo: &Repository| {
            let mut idx = repo.index().unwrap();
            idx.read(true).unwrap();
            let blob = repo.find_blob(idx.get_path(Path::new("f.txt"), 0).unwrap().id).unwrap();
            String::from_utf8_lossy(blob.content()).into_owned()
        };

        // Lines: 0:-a 1:+A 2:b 3:c 4:-d 5:+D → stage only the first change.
        let fd = file_diff(&dir, DiffSource::WorkTree, "f.txt", false).unwrap();
        let patch = partial_patch(fd.patch.as_deref().unwrap(), false, |_, i| i <= 1).unwrap();
        run_op(&dir, &env, &Op::ApplyPatch { patch, cached: true, reverse: false }).unwrap();
        assert_eq!(staged_text(&repo).replace('\r', ""), "A\nb\nc\nd\n");

        // Take the remaining change (D) back from the working directory.
        let fd = file_diff(&dir, DiffSource::WorkTree, "f.txt", false).unwrap();
        let patch = partial_patch(fd.patch.as_deref().unwrap(), true, |_, _| true).unwrap();
        run_op(&dir, &env, &Op::ApplyPatch { patch, cached: false, reverse: true }).unwrap();
        let work = std::fs::read_to_string(&file).unwrap().replace('\r', "");
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(work, "A\nb\nc\nd\n");
    }

    /// `[id].txt` isn't passed to git as a pattern: `i.txt` and `d.txt` aren't affected.
    fn glob_repo(name: &str) -> (std::path::PathBuf, GitEnv) {
        let dir = std::env::temp_dir().join(format!("gc-glob-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        Repository::init(&dir).unwrap().config().unwrap().set_bool("core.autocrlf", false).unwrap();
        let env = GitEnv { identity: Some(("t".into(), "t@example.com".into())), ..GitEnv::default() };
        for f in ["[id].txt", "i.txt"] {
            std::fs::write(dir.join(f), "base\n").unwrap();
        }
        run_op(&dir, &env, &Op::Commit { message: "base".into(), amend: false, all: true }).unwrap();
        (dir, env)
    }

    #[test]
    fn discard_leaves_files_matching_the_name_as_a_glob() {
        let (dir, env) = glob_repo("discard");
        let run = |op: Op| run_op(&dir, &env, &op).unwrap();
        let read = |f: &str| std::fs::read_to_string(dir.join(f)).unwrap();
        for f in ["[id].txt", "i.txt", "[n].txt", "n.txt"] {
            std::fs::write(dir.join(f), "mine\n").unwrap();
        }
        run(Op::Discard { path: "[id].txt".into(), untracked: false });
        assert_eq!((read("[id].txt"), read("i.txt")), ("base\n".into(), "mine\n".into()));
        run(Op::Discard { path: "[n].txt".into(), untracked: true });
        assert!(!dir.join("[n].txt").exists());
        assert_eq!(read("n.txt"), "mine\n");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn stage_and_unstage_leave_files_matching_the_name_as_a_glob() {
        let (dir, env) = glob_repo("stage");
        let run = |op: Op| run_op(&dir, &env, &op).unwrap();
        let staged = || crate::load(&dir, 10).unwrap().staged.into_iter().map(|f| f.path).collect::<Vec<_>>();
        for f in ["[id].txt", "i.txt"] {
            std::fs::write(dir.join(f), "mine\n").unwrap();
        }
        run(Op::Stage(vec!["[id].txt".into()]));
        assert_eq!(staged(), ["[id].txt"]);
        run(Op::StageAll);
        run(Op::Unstage(vec!["[id].txt".into()]));
        assert_eq!(staged(), ["i.txt"]);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn taking_a_side_leaves_files_matching_the_name_as_a_glob() {
        let (dir, env) = glob_repo("side");
        let run = |op: Op| run_op(&dir, &env, &op);
        let commit = |text: &str| {
            for f in ["[id].txt", "i.txt"] {
                std::fs::write(dir.join(f), text).unwrap();
            }
            run(Op::Commit { message: text.into(), amend: false, all: true }).unwrap();
        };
        let main = Repository::open(&dir).unwrap().head().unwrap().shorthand().unwrap().to_owned();
        run(Op::CreateBranch { name: "side".into(), at: "HEAD".into(), checkout: true }).unwrap();
        commit("theirs\n");
        run(Op::Checkout(main)).unwrap();
        commit("ours\n");
        assert!(run(Op::Merge("side".into())).is_err());
        run(Op::TakeSide { path: "[id].txt".into(), ours: false }).unwrap();
        assert_eq!(std::fs::read_to_string(dir.join("[id].txt")).unwrap(), "theirs\n");
        let left: Vec<_> = crate::load(&dir, 10).unwrap().unstaged.into_iter().filter(|f| f.change == crate::Change::Conflicted).map(|f| f.path).collect();
        assert_eq!(left, ["i.txt"]);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn history_leaves_files_matching_the_name_as_a_glob() {
        let (dir, env) = glob_repo("history");
        std::fs::write(dir.join("i.txt"), "only i\n").unwrap();
        run_op(&dir, &env, &Op::Commit { message: "only i".into(), amend: false, all: true }).unwrap();
        assert_eq!(crate::file_history(&dir, None, "[id].txt", 10).unwrap().len(), 1);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// In a real repository and a bare remote: create, push and delete a tag.
    #[test]
    fn creates_pushes_and_deletes_tags() {
        let root = std::env::temp_dir().join(format!("gc-tag-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let (dir, bare) = (root.join("work"), root.join("remote.git"));
        Repository::init(&dir).unwrap();
        let remote = Repository::init_bare(&bare).unwrap();
        let env = GitEnv { identity: Some(("t".into(), "t@example.com".into())), ..GitEnv::default() };
        let run = |op: Op| run_op(&dir, &env, &op);
        std::fs::write(dir.join("f.txt"), "1\n").unwrap();
        run(Op::Commit { message: "ilk".into(), amend: false, all: true }).unwrap();
        git(&dir, &env, false, &["remote", "add", "origin", &slash(&bare)], &[], None).unwrap();
        let repo = Repository::open(&dir).unwrap();
        let first = repo.head().unwrap().target().unwrap();

        run(Op::CreateTag { name: "v1".into(), at: first, message: None }).unwrap();
        run(Op::CreateTag { name: "release/v2".into(), at: first, message: Some("# başlık\n\nayrıntı".into()) }).unwrap();
        assert_eq!(repo.refname_to_id("refs/tags/v1").unwrap(), first);
        let tag = repo.find_tag(repo.refname_to_id("refs/tags/release/v2").unwrap()).unwrap();
        assert_eq!((tag.target_id(), tag.message().unwrap()), (first, Some("# başlık\n\nayrıntı\n")));
        // An existing tag isn't overwritten.
        assert!(run(Op::CreateTag { name: "v1".into(), at: first, message: None }).is_err());

        for name in ["v1", "release/v2"] {
            run(Op::PushTag { remote: "origin".into(), name: name.into() }).unwrap();
        }
        assert!(remote.refname_to_id("refs/tags/v1").is_ok());

        // Deleting only locally doesn't touch the remote.
        run(Op::DeleteTag { name: "v1".into(), remote: None }).unwrap();
        assert!(repo.refname_to_id("refs/tags/v1").is_err());
        assert!(remote.refname_to_id("refs/tags/v1").is_ok());

        // An annotated tag is deleted from both places.
        run(Op::DeleteTag { name: "release/v2".into(), remote: Some("origin".into()) }).unwrap();
        assert!(repo.refname_to_id("refs/tags/release/v2").is_err());
        assert!(remote.refname_to_id("refs/tags/release/v2").is_err());

        // If the tag on the remote is a different one, both stay.
        std::fs::write(dir.join("f.txt"), "2\n").unwrap();
        run(Op::Commit { message: "iki".into(), amend: false, all: true }).unwrap();
        let second = repo.head().unwrap().target().unwrap();
        run(Op::CreateTag { name: "v1".into(), at: second, message: None }).unwrap();
        assert!(run(Op::DeleteTag { name: "v1".into(), remote: Some("origin".into()) }).is_err());
        assert_eq!(repo.refname_to_id("refs/tags/v1").unwrap(), second);
        assert_eq!(remote.refname_to_id("refs/tags/v1").unwrap(), first);

        // A tag that isn't on the remote: deleted only locally.
        run(Op::CreateTag { name: "yerel".into(), at: second, message: None }).unwrap();
        run(Op::DeleteTag { name: "yerel".into(), remote: Some("origin".into()) }).unwrap();
        assert!(repo.refname_to_id("refs/tags/yerel").is_err());
        let _ = std::fs::remove_dir_all(&root);
    }

    /// Only commits reachable solely from the tag being deleted are counted.
    #[test]
    fn counts_commits_only_a_tag_keeps() {
        let dir = std::env::temp_dir().join(format!("gc-tag-orphan-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        Repository::init(&dir).unwrap();
        let env = GitEnv { identity: Some(("t".into(), "t@example.com".into())), ..GitEnv::default() };
        let run = |op: Op| run_op(&dir, &env, &op).unwrap();
        let commit = |n: &str| {
            std::fs::write(dir.join(n), n).unwrap();
            run(Op::Commit { message: n.into(), amend: false, all: true });
            Repository::open(&dir).unwrap().head().unwrap().target().unwrap()
        };
        let first = commit("a");
        let second = commit("b");
        run(Op::CreateTag { name: "uc".into(), at: second, message: Some("m".into()) });
        assert_eq!(crate::tag_only_count(&dir, "uc").unwrap(), 0);
        run(Op::Reset { to: first, mode: ResetMode::Hard });
        assert_eq!(crate::tag_only_count(&dir, "uc").unwrap(), 1);
        run(Op::CreateTag { name: "ikinci".into(), at: second, message: None });
        assert_eq!(crate::tag_only_count(&dir, "uc").unwrap(), 0);
        assert!(valid_tag_name("v1.0.0") && valid_tag_name("release/v2"));
        for bad in ["", "-x", "a b", "a..b", "x.lock", "a/"] {
            assert!(!valid_tag_name(bad), "{bad:?}");
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn renames_branch_and_restores_upstream_on_undo() {
        let dir = std::env::temp_dir().join(format!("gc-rename-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let work = dir.join("work");
        std::fs::create_dir_all(&work).unwrap();
        let env = GitEnv { identity: Some(("t".into(), "t@example.com".into())), ..GitEnv::default() };
        crate::init_repo(&work, &env).unwrap();
        let run = |op: Op| run_op(&work, &env, &op);
        let ok = |op: Op| run(op).unwrap();
        let raw = |args: &[&str]| git(&work, &env, false, args, &[], None).unwrap();
        std::fs::write(work.join("f.txt"), "a").unwrap();
        ok(Op::Commit { message: "a".into(), amend: false, all: true });
        ok(Op::CreateBranch { name: "old".into(), at: "HEAD".into(), checkout: true });
        ok(Op::CreateBranch { name: "taken".into(), at: "HEAD".into(), checkout: false });
        raw(&["init", "--bare", "-q", "../remote.git"]);
        raw(&["remote", "add", "origin", "../remote.git"]);
        ok(Op::Push { force: false, set_upstream: Some(("origin".into(), "old".into())) });
        let upstream = |b: &str| crate::load(&work, 10).unwrap().branches.iter().find(|x| x.name == b).and_then(|x| x.upstream.clone());

        // An existing branch isn't overwritten.
        let clash = Rename { from: "old".into(), to: "taken".into(), untrack: None };
        assert!(run(Op::RenameBranch(clash)).is_err());

        let before = ref_state(&work).unwrap();
        let r = Rename { from: "old".into(), to: "feature/new".into(), untrack: Some("origin/old".into()) };
        ok(Op::RenameBranch(r.clone()));
        let after = ref_state(&work).unwrap();
        assert_eq!(after.head.as_deref(), Some("feature/new"));
        assert!(!after.branches.contains_key("old"));
        assert_eq!(upstream("feature/new"), None);

        ok(Op::RestoreRename { label: String::new(), rename: r.clone(), undo: true });
        assert_eq!(ref_state(&work).unwrap(), before);
        assert_eq!(upstream("old").as_deref(), Some("origin/old"));

        ok(Op::RestoreRename { label: String::new(), rename: r, undo: false });
        assert_eq!(ref_state(&work).unwrap(), after);
        assert_eq!(upstream("feature/new"), None);

        // If tracking is kept, the upstream moves together with the branch.
        ok(Op::Checkout("taken".into()));
        raw(&["branch", "--set-upstream-to=origin/old", "taken"]);
        ok(Op::RenameBranch(Rename { from: "taken".into(), to: "kept".into(), untrack: None }));
        assert_eq!(upstream("kept").as_deref(), Some("origin/old"));

        // Only the letter case may change; if it is a separate branch (case-sensitive disk) it isn't overwritten.
        let case = Rename { from: "kept".into(), to: "Kept".into(), untrack: None };
        ok(Op::RenameBranch(case.clone()));
        assert_eq!(ref_state(&work).unwrap().head.as_deref(), Some("Kept"));
        assert_eq!(upstream("Kept").as_deref(), Some("origin/old"));
        ok(Op::RestoreRename { label: String::new(), rename: case.clone(), undo: true });
        assert_eq!(ref_state(&work).unwrap().head.as_deref(), Some("kept"));
        if run(Op::CreateBranch { name: "Kept".into(), at: "HEAD".into(), checkout: false }).is_ok() {
            assert!(run(Op::RenameBranch(case)).is_err());
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn checks_branch_names() {
        assert!(valid_branch_name("feature/x-1"));
        for bad in ["", "a b", "-x", "a..b", "x/", "x.lock", "HEAD"] {
            assert!(!valid_branch_name(bad), "{bad}");
        }
    }
}
