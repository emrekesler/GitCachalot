//! Looks before a rebase or a merge of the main branch: is the branch shared with others, and would a
//! rebase serve it better than a merge.

use std::collections::{HashMap, HashSet};
use std::path::Path;

use git2::{BranchType, Commit, Delta, ErrorCode, Oid, Repository, RepositoryState, Sort};

use crate::ops::{Op, TodoAction};

/// Branches the others start from, preferred in this order when nothing else tells them apart.
/// The remote's default branch comes between the two lists.
const INTEGRATION: [&str; 3] = ["develop", "dev", "development"];
const MAIN: [&str; 3] = ["main", "master", "trunk"];

/// Branches with a life of their own; moving them on top of another one is never suggested.
const LONG_LIVED: [&str; 11] = ["staging", "stage", "production", "prod", "preprod", "test", "testing", "qa", "uat", "release", "gh-pages"];
const LONG_LIVED_FOLDERS: [&str; 3] = ["release/", "releases/", "support/"];

/// A main branch has the whole team in its history; only the recent part is read.
const MAIN_HISTORY: usize = 1000;

/// The addresses the user commits with; the ones in the git config are added to these.
#[derive(Debug, Clone, Default)]
pub struct Me {
    pub emails: Vec<String>,
    /// GitHub user name, for `123+name@users.noreply.github.com`.
    pub github: String,
}

impl Me {
    fn is(&self, email: &str) -> bool {
        let email = email.trim().to_lowercase();
        if email.is_empty() {
            return false;
        }
        let noreply = email.strip_suffix("@users.noreply.github.com").map(|l| l.rsplit('+').next().unwrap_or(l));
        self.emails.iter().any(|e| e.trim().to_lowercase() == email) || noreply.is_some_and(|l| !l.is_empty() && l == self.github.trim().to_lowercase())
    }

    fn with_config(&self, repo: &Repository) -> Self {
        let mut me = self.clone();
        me.emails.extend(repo.config().and_then(|c| c.get_string("user.email")));
        me
    }
}

/// Someone else with commits on the branch.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Teammate {
    pub name: String,
    pub email: String,
    pub commits: usize,
    /// Their newest commit, to look the avatar up with.
    pub last: Oid,
}

/// A branch whose pushed commits would be rewritten.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Pushed {
    pub branch: String,
    pub tip: Oid,
    pub remote: String,
    /// The branch's name on `remote`.
    pub remote_branch: String,
    /// Most commits first; empty if only the user works on it.
    pub people: Vec<Teammate>,
    /// Commits on the remote branch that the local one doesn't have.
    pub missing: usize,
}

impl Pushed {
    pub fn remote_name(&self) -> String {
        format!("{}/{}", self.remote, self.remote_branch)
    }
}

/// `branch` can be rebased onto the branch it came from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RebaseAdvice {
    pub branch: String,
    pub tip: Oid,
    pub onto: String,
    /// Where the two histories split.
    pub fork: Oid,
    pub ahead: usize,
    pub behind: usize,
    /// The remote branch (`origin/x`) that has to be force pushed afterwards.
    pub pushed: Option<String>,
    /// Bringing the two together needs conflicts to be resolved.
    pub conflicts: bool,
}

/// How a branch that has fallen behind is best brought up to date.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Way {
    Rebase,
    /// Nothing of its own yet: it only has to move forward.
    FastForward,
    /// The branch it came from was merged into it before; a rebase may bring back conflicts resolved then.
    MergeAgain,
    /// Others have commits on it, whose copies a rebase would break. Their names, most commits first.
    MergeShared(Vec<String>),
    /// Its remote branch has commits that are missing here. `diverged`: and the other way round.
    PullFirst { diverged: bool },
}

/// The checked-out branch has fallen behind the one it came from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Behind {
    pub advice: RebaseAdvice,
    pub way: Way,
}

/// What the user has to know before an operation starts.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Check {
    Clear,
    Shared(Pushed),
    RebaseInstead(RebaseAdvice),
    /// Ignored files on disk that the operation would write over, sorted; git doesn't ask.
    Overwrites(Vec<String>),
    /// It couldn't be found out whether the branch is shared.
    Unknown(String),
}

/// Operations that `check_op` has something to say about.
pub fn needs_check(op: &Op) -> bool {
    matches!(
        op,
        Op::Merge(_) | Op::CherryPick(_) | Op::Revert(_) | Op::CheckoutAndMerge { .. } | Op::Rebase(_) | Op::RebaseBranch { .. } | Op::InteractiveRebase { .. } | Op::Pull { rebase: true } | Op::AddToCommit(_) | Op::ChangeAuthor { .. } | Op::DropCommits { .. }
    )
}

pub fn check_op(path: &Path, me: &Me, op: &Op) -> Check {
    // Git refuses to start while a merge or rebase is in progress, and says so.
    if Repository::open(path).is_ok_and(|r| r.state() != RepositoryState::Clean) {
        return Check::Clear;
    }
    let merge = |target: Option<&str>, source: &str| -> Result<Check, git2::Error> {
        let repo = Repository::open(path)?;
        let advice = match local_branch(&repo, target)? {
            Some((branch, tip)) => advise(&repo, &me.with_config(&repo), &branch, tip, Some(source))?,
            None => None,
        };
        Ok(advice.map_or(Check::Clear, Check::RebaseInstead))
    };
    match op {
        // Only advice is lost if this fails; the merge itself reports what is wrong with the repository.
        Op::Merge(source) => match overwritten(path, source) {
            // Losing a file weighs more than an extra merge commit.
            Ok(files) if !files.is_empty() => Check::Overwrites(files),
            _ => merge(None, source).unwrap_or(Check::Clear),
        },
        // If this fails, the operation itself reports what is wrong with the repository.
        Op::CherryPick(ids) | Op::Revert(ids) => match brought_back(path, ids, matches!(op, Op::Revert(_))) {
            Ok(files) if !files.is_empty() => Check::Overwrites(files),
            _ => Check::Clear,
        },
        Op::CheckoutAndMerge { target, source } => merge(Some(target), source).unwrap_or(Check::Clear),
        _ if needs_check(op) => match rewritten_and_pushed(path, me, op) {
            Ok(Some(p)) if !p.people.is_empty() => Check::Shared(p),
            Ok(_) => Check::Clear,
            Err(e) => Check::Unknown(e.message().to_owned()),
        },
        _ => Check::Clear,
    }
}

/// Ignored files on disk that merging `source` into the checked-out branch adds. The same ones as in `merge_preview`,
/// which also tries the merge.
fn overwritten(path: &Path, source: &str) -> Result<Vec<String>, git2::Error> {
    let repo = Repository::open(path)?;
    let (ours, theirs) = (repo.head()?.peel_to_commit()?, repo.revparse_single(source)?.peel_to_commit()?);
    let base = repo.find_commit(repo.merge_base(ours.id(), theirs.id())?)?;
    let diff = repo.diff_tree_to_tree(Some(&base.tree()?), Some(&theirs.tree()?), None)?;
    ignored_on_disk(&repo, path, files_with(&diff, Delta::Added))
}

/// The same for cherry-picking commits, or for reverting them: that brings back the files they removed, for example one
/// that git stopped tracking and that is ignored since.
fn brought_back(path: &Path, ids: &[Oid], revert: bool) -> Result<Vec<String>, git2::Error> {
    let repo = Repository::open(path)?;
    let mut files = Vec::new();
    for id in ids {
        let c = repo.find_commit(*id)?;
        let Ok(parent) = c.parent(0) else { continue };
        let diff = repo.diff_tree_to_tree(Some(&parent.tree()?), Some(&c.tree()?), None)?;
        files.extend(files_with(&diff, if revert { Delta::Deleted } else { Delta::Added }));
    }
    ignored_on_disk(&repo, path, files)
}

fn files_with(diff: &git2::Diff, change: Delta) -> Vec<String> {
    let changed = diff.deltas().filter(|d| d.status() == change);
    changed.filter_map(|d| d.new_file().path_bytes().map(|p| String::from_utf8_lossy(p).into_owned())).collect()
}

/// Those of the files that HEAD doesn't have, that are ignored and that exist on disk; sorted.
fn ignored_on_disk(repo: &Repository, path: &Path, files: Vec<String>) -> Result<Vec<String>, git2::Error> {
    let head = repo.head()?.peel_to_tree()?;
    let mut found = Vec::new();
    for file in files {
        let tracked = head.get_path(Path::new(&file)).is_ok();
        if !tracked && path.join(&file).symlink_metadata().is_ok() && repo.is_path_ignored(&file)? {
            found.push(file);
        }
    }
    found.sort_unstable();
    found.dedup();
    Ok(found)
}

/// Fewer commits than this aren't worth interrupting anyone for.
const MIN_BEHIND: usize = 5;

/// Whether the checked-out branch has fallen behind the branch it came from, and what to do about it.
pub fn fallen_behind(path: &Path, me: &Me) -> Result<Option<Behind>, git2::Error> {
    let repo = Repository::open(path)?;
    if repo.state() != RepositoryState::Clean {
        return Ok(None);
    }
    let Some((branch, tip)) = local_branch(&repo, None)? else { return Ok(None) };
    // Its remote branch was deleted: most likely it was merged.
    let gone = repo.find_branch(&branch, BranchType::Local)?.upstream().is_err() && repo.config()?.get_string(&format!("branch.{branch}.merge")).is_ok();
    if gone {
        return Ok(None);
    }
    let Some((mut advice, way)) = assess(&repo, &me.with_config(&repo), &branch, tip, None)?.filter(|(a, _)| a.behind >= MIN_BEHIND) else { return Ok(None) };
    if matches!(way, Way::FastForward | Way::PullFirst { .. }) {
        return Ok(Some(Behind { advice, way }));
    }
    let base = repo.revparse_single(&advice.onto)?.peel_to_commit()?;
    // Merged in memory; nothing is written to the repository.
    let merged = repo.merge_commits(&base, &repo.find_commit(tip)?, None)?;
    advice.conflicts = merged.has_conflicts();
    // The base already has every change, for example through a squash merge.
    if !advice.conflicts && repo.diff_tree_to_index(Some(&base.tree()?), Some(&merged), None)?.deltas().len() == 0 {
        return Ok(None);
    }
    Ok(Some(Behind { advice, way }))
}

/// `name`, or the checked-out branch, and its tip. `None` on a detached or unborn HEAD.
fn local_branch(repo: &Repository, name: Option<&str>) -> Result<Option<(String, Oid)>, git2::Error> {
    let found = match name {
        Some(n) => repo.find_branch(n, BranchType::Local).map(|b| Some((n.to_owned(), b.get().target()))),
        None => repo.head().map(|h| if h.is_branch() { h.shorthand().ok().map(|n| (n.to_owned(), h.target())) } else { None }),
    };
    match found {
        Ok(found) => Ok(found.and_then(|(n, id)| Some((n, id?)))),
        Err(e) if matches!(e.code(), ErrorCode::NotFound | ErrorCode::UnbornBranch) => Ok(None),
        Err(e) => Err(e),
    }
}

fn walk<'r>(repo: &'r Repository, from: Oid, hide: &[Oid]) -> Result<git2::Revwalk<'r>, git2::Error> {
    let mut walk = repo.revwalk()?;
    walk.set_sorting(Sort::TOPOLOGICAL | Sort::TIME)?;
    walk.push(from)?;
    for id in hide {
        walk.hide(*id)?;
    }
    Ok(walk)
}

fn merge_base(repo: &Repository, a: Oid, b: Oid) -> Result<Option<Oid>, git2::Error> {
    match repo.merge_base(a, b) {
        Ok(id) => Ok(Some(id)),
        Err(e) if e.code() == ErrorCode::NotFound => Ok(None),
        Err(e) => Err(e),
    }
}

/// A branch with its remote taken off the name.
struct Ref {
    remote: Option<String>,
    name: String,
    /// `origin/dev`
    short: String,
    id: Oid,
    /// Short name of a local branch's upstream.
    upstream: Option<String>,
}

fn refs(repo: &Repository) -> Result<Vec<Ref>, git2::Error> {
    let remotes = remote_names(repo)?;
    let mut out = Vec::new();
    for item in repo.branches(None)? {
        let (b, kind) = item?;
        // Symbolic refs such as `origin/HEAD` have no target of their own.
        let (Ok(Some(short)), Some(id)) = (b.name(), b.get().target()) else { continue };
        let short = short.to_owned();
        let (remote, name) = if kind == BranchType::Local { (None, short.clone()) } else { split_remote(&remotes, &short) };
        let upstream = if remote.is_none() { b.upstream().ok().and_then(|u| u.name().ok().flatten().map(str::to_owned)) } else { None };
        out.push(Ref { remote, name, short, id, upstream });
    }
    Ok(out)
}

fn remote_names(repo: &Repository) -> Result<Vec<String>, git2::Error> {
    Ok(repo.remotes()?.iter().flatten().flatten().map(str::to_owned).collect())
}

/// `origin/feature/x` → (`origin`, `feature/x`). Remote names may contain `/`, so the longest match counts.
fn split_remote(remotes: &[String], short: &str) -> (Option<String>, String) {
    let known = remotes.iter().filter_map(|r| Some((r.as_str(), short.strip_prefix(r.as_str())?.strip_prefix('/')?))).max_by_key(|(r, _)| r.len());
    match known.or_else(|| short.split_once('/')) {
        Some((remote, name)) => (Some(remote.to_owned()), name.to_owned()),
        None => (None, short.to_owned()),
    }
}

/// Lower-case names of the main branches, most preferred first.
fn main_names(repo: &Repository) -> Result<Vec<String>, git2::Error> {
    let mut out: Vec<String> = INTEGRATION.map(str::to_owned).into();
    for remote in remote_names(repo)? {
        let head = repo.find_reference(&format!("refs/remotes/{remote}/HEAD")).ok().and_then(|r| r.symbolic_target().ok().flatten().map(str::to_owned));
        out.extend(head.and_then(|h| Some(h.strip_prefix(&format!("refs/remotes/{remote}/"))?.to_lowercase())));
    }
    out.extend(MAIN.map(str::to_owned));
    Ok(out)
}

/// The remote branches a push of `branch` goes to: the same name on any remote, and an upstream with
/// another name if git is set to push there.
fn counterparts<'a>(repo: &Repository, refs: &'a [Ref], branch: &str) -> Result<Vec<&'a Ref>, git2::Error> {
    let to_upstream = repo.config()?.get_string("push.default").is_ok_and(|v| v == "upstream" || v == "tracking");
    let upstream = refs.iter().find(|r| r.remote.is_none() && r.name == branch).and_then(|r| r.upstream.as_deref()).filter(|_| to_upstream);
    Ok(refs.iter().filter(|r| r.remote.is_some() && (r.name == branch || Some(r.short.as_str()) == upstream)).collect())
}

fn rewritten_and_pushed(path: &Path, me: &Me, op: &Op) -> Result<Option<Pushed>, git2::Error> {
    let repo = Repository::open(path)?;
    let name = if let Op::RebaseBranch { branch, .. } = op { Some(branch.as_str()) } else { None };
    // Nothing is pushed from a detached HEAD.
    let Some((branch, tip)) = local_branch(&repo, name)? else { return Ok(None) };
    let onto = match op {
        Op::Rebase(onto) | Op::RebaseBranch { onto, .. } | Op::InteractiveRebase { onto, .. } => match repo.revparse_single(onto).and_then(|o| o.peel_to_commit()) {
            Ok(c) => Some((onto.as_str(), c.id())),
            // Git refuses the rebase and says why.
            Err(_) => return Ok(None),
        },
        _ => None,
    };
    let rewritten = rewritten(&repo, &branch, tip, op, onto.map(|(_, id)| id))?;
    pushed(&repo, &me.with_config(&repo), &branch, tip, &rewritten, onto)
}

/// The commits of `branch` that `op` replaces with new ones.
fn rewritten(repo: &Repository, branch: &str, tip: Oid, op: &Op, onto: Option<Oid>) -> Result<Vec<Oid>, git2::Error> {
    if let Op::ChangeAuthor { ids, .. } | Op::DropCommits { ids, .. } = op {
        // The operation itself says why it can't change them.
        return Ok(crate::change_author::rewritten(repo, tip, ids).unwrap_or_default());
    }
    let hide = match (op, onto) {
        (_, Some(onto)) => vec![onto],
        (Op::AddToCommit(id), _) => repo.find_commit(*id)?.parent_ids().collect(),
        // Without an upstream git refuses to pull.
        (Op::Pull { .. }, _) => match repo.find_branch(branch, BranchType::Local)?.upstream() {
            Ok(up) => up.get().target().into_iter().collect(),
            Err(_) => return Ok(Vec::new()),
        },
        _ => return Ok(Vec::new()),
    };
    let mut commits = walk(repo, tip, &hide)?.collect::<Result<Vec<Oid>, _>>()?;
    let Some(onto) = onto else { return Ok(commits) };
    let mut linear = true;
    for id in &commits {
        linear &= repo.find_commit(*id)?.parent_count() <= 1;
    }
    // The branch is already on top of `onto`: git leaves alone what stays the same.
    if linear && merge_base(repo, onto, tip)? == Some(onto) {
        commits.reverse();
        let kept = match op {
            Op::InteractiveRebase { items, .. } => {
                let same = items.iter().zip(&commits).take_while(|(it, id)| it.action == TodoAction::Pick && it.id == **id).count();
                // Squashing also changes the commit before it.
                let joins = items.get(same).is_some_and(|it| matches!(it.action, TodoAction::Squash | TodoAction::Fixup));
                same.saturating_sub(usize::from(joins))
            }
            _ => commits.len(),
        };
        commits.drain(..kept);
    }
    Ok(commits)
}

/// Whether some of the `rewritten` commits of `branch` are on its remote branch, and who else has commits there.
/// `onto`: what the branch is moved to; its commits aren't the branch's own.
fn pushed(repo: &Repository, me: &Me, branch: &str, tip: Oid, rewritten: &[Oid], onto: Option<(&str, Oid)>) -> Result<Option<Pushed>, git2::Error> {
    if rewritten.is_empty() {
        return Ok(None);
    }
    let refs = refs(repo)?;
    let mains = main_names(repo)?;
    let is_main = mains.contains(&branch.to_lowercase());
    let mut hide: Vec<Oid> = Vec::new();
    if !is_main {
        hide.extend(refs.iter().filter(|r| mains.contains(&r.name.to_lowercase())).map(|r| r.id));
        // A commit picked in the branch's own history says nothing about where the branch came from.
        hide.extend(onto.filter(|(name, _)| hide.is_empty() || refs.iter().any(|r| r.short == *name && r.name != branch)).map(|(_, id)| id));
    }
    let mut out: Option<Pushed> = None;
    let mut people: HashMap<String, Teammate> = HashMap::new();
    let mut seen = HashSet::new();
    for cp in counterparts(repo, &refs, branch)? {
        let only_local = walk(repo, tip, &[cp.id])?.collect::<Result<HashSet<Oid>, _>>()?;
        if rewritten.iter().all(|id| only_local.contains(id)) {
            continue;
        }
        let missing = walk(repo, cp.id, &[tip])?.count();
        for id in walk(repo, cp.id, &hide)?.take(if is_main { MAIN_HISTORY } else { usize::MAX }) {
            let id = id?;
            let c = repo.find_commit(id)?;
            let author = c.author();
            let (name, email) = (String::from_utf8_lossy(author.name_bytes()), String::from_utf8_lossy(author.email_bytes()));
            if me.is(&email) || !seen.insert(id) {
                continue;
            }
            let key = if email.trim().is_empty() { &name } else { &email }.trim().to_lowercase();
            people.entry(key).or_insert_with(|| Teammate { name: name.into_owned(), email: email.into_owned(), commits: 0, last: id }).commits += 1;
        }
        let p = out.get_or_insert_with(|| Pushed {
            branch: branch.to_owned(),
            tip,
            remote: cp.remote.clone().unwrap_or_default(),
            remote_branch: cp.name.clone(),
            people: Vec::new(),
            missing: 0,
        });
        p.missing = p.missing.max(missing);
    }
    Ok(out.map(|mut p| {
        p.people = people.into_values().collect();
        p.people.sort_by(|a, b| b.commits.cmp(&a.commits).then_with(|| a.name.cmp(&b.name)).then_with(|| a.email.cmp(&b.email)));
        p
    }))
}

/// A rebase of `branch` onto the branch it came from, if that is possible without trouble: it is behind, it
/// has no merges of its own, nobody else works on it and its remote branch has nothing it doesn't have.
/// `source`: only if this is the branch it came from.
fn advise(repo: &Repository, me: &Me, branch: &str, tip: Oid, source: Option<&str>) -> Result<Option<RebaseAdvice>, git2::Error> {
    Ok(assess(repo, me, branch, tip, source)?.filter(|(_, way)| matches!(way, Way::Rebase | Way::FastForward)).map(|(advice, _)| advice))
}

/// How far `branch` is behind the branch it came from, and how to bring it up to date. `source`: as for `advise`.
fn assess(repo: &Repository, me: &Me, branch: &str, tip: Oid, source: Option<&str>) -> Result<Option<(RebaseAdvice, Way)>, git2::Error> {
    let lower = branch.to_lowercase();
    let mains = main_names(repo)?;
    if mains.contains(&lower) || LONG_LIVED.contains(&lower.as_str()) || LONG_LIVED_FOLDERS.iter().any(|f| lower.starts_with(f)) {
        return Ok(None);
    }
    // A pull request checked out to look at it: the commits are someone else's.
    if crate::checkout_pr::follows_elsewhere(repo, branch)? {
        return Ok(None);
    }
    let refs = refs(repo)?;
    let Some(base) = find_base(repo, &refs, &mains, branch, tip, source)? else { return Ok(None) };
    if base.behind == 0 {
        return Ok(None);
    }
    let own = walk(repo, tip, &[base.id])?.collect::<Result<Vec<Oid>, _>>()?;
    let mut merges = false;
    for id in &own {
        merges |= repo.find_commit(*id)?.parent_count() > 1;
    }
    let mut pull = None;
    for cp in counterparts(repo, &refs, branch)? {
        if walk(repo, cp.id, &[tip, base.id])?.next().is_some() {
            let followed = repo.find_branch(branch, BranchType::Local)?.upstream().is_ok_and(|up| up.get().target() == Some(cp.id));
            // Pull doesn't bring these; which of the two is right only the user knows.
            if !followed {
                return Ok(None);
            }
            pull = Some(walk(repo, tip, &[cp.id])?.next().is_some());
        }
    }
    let pushed = pushed(repo, me, branch, tip, &own, Some((&base.onto, base.id)))?;
    let others = pushed.iter().flat_map(|p| &p.people).map(|p| p.name.clone()).collect::<Vec<_>>();
    let way = match pull {
        Some(diverged) => Way::PullFirst { diverged },
        None if base.ahead == 0 => Way::FastForward,
        None if !others.is_empty() => Way::MergeShared(others),
        None if merges => Way::MergeAgain,
        None => Way::Rebase,
    };
    let advice = RebaseAdvice {
        branch: branch.to_owned(),
        tip,
        onto: base.onto,
        fork: base.fork,
        ahead: base.ahead,
        behind: base.behind,
        pushed: pushed.map(|p| p.remote_name()),
        conflicts: false,
    };
    Ok(Some((advice, way)))
}

struct Base {
    /// Lower-case name without the remote.
    name: String,
    /// What to rebase onto.
    onto: String,
    id: Oid,
    fork: Oid,
    ahead: usize,
    behind: usize,
}

/// The main branch that `branch` came from: the one it has the fewest commits on top of.
fn find_base(repo: &Repository, refs: &[Ref], mains: &[String], branch: &str, tip: Oid, source: Option<&str>) -> Result<Option<Base>, git2::Error> {
    let source = match source {
        Some(s) => match refs.iter().find(|r| r.short == s) {
            Some(r) => Some((r.name.to_lowercase(), s, repo.revparse_single(s)?.peel_to_commit()?.id())),
            None => return Ok(None),
        },
        None => None,
    };
    let mut found: Vec<Base> = Vec::new();
    for name in mains {
        if found.iter().any(|b| b.name == *name) {
            continue;
        }
        let picked = match &source {
            Some((n, short, id)) if n == name => Some(((*short).to_owned(), *id)),
            _ => freshest(refs, name).map(|r| (unambiguous(repo, r), r.id)),
        };
        let Some((onto, id)) = picked else { continue };
        let Some(fork) = merge_base(repo, id, tip)? else { continue };
        let (ahead, behind) = repo.graph_ahead_behind(tip, id)?;
        let base = Base { name: name.clone(), onto, id, fork, ahead, behind };
        // Its commits came back with a merge, so it is finished; a new branch lies on the way of the main branch itself.
        if ahead == 0 && source.is_none() && !on_first_parents(repo, &base)? {
            return Ok(None);
        }
        found.push(base);
    }
    let Some(fewest) = found.iter().map(|b| b.ahead).min() else { return Ok(None) };
    found.retain(|b| b.ahead == fewest);
    if let Some((name, ..)) = source {
        return Ok(found.into_iter().find(|b| b.name == name));
    }
    // `dev` and `main` often both contain the commit the branch started from.
    if found.len() > 1 {
        let started = started_from(repo, refs, branch);
        if let Some(i) = found.iter().position(|b| started.contains(&b.name)) {
            return Ok(Some(found.swap_remove(i)));
        }
        for i in 0..found.len() {
            // Commits made on the branch itself, not ones that a merge brought in.
            if on_first_parents(repo, &found[i])? {
                return Ok(Some(found.swap_remove(i)));
            }
        }
    }
    Ok(found.into_iter().next())
}

/// The team's version of a main branch: what the local one tracks, else `origin`, else any remote, else the local one.
fn freshest<'a>(refs: &'a [Ref], name: &str) -> Option<&'a Ref> {
    let all: Vec<&Ref> = refs.iter().filter(|r| r.name.to_lowercase() == name).collect();
    let local = all.iter().find(|r| r.remote.is_none());
    let tracked = local.and_then(|l| l.upstream.as_ref()).and_then(|up| all.iter().find(|r| r.remote.is_some() && r.short == *up));
    tracked.or_else(|| all.iter().find(|r| r.remote.as_deref() == Some("origin"))).or_else(|| all.iter().find(|r| r.remote.is_some())).or(local).copied()
}

/// `origin/dev`, or the full name if something else (a tag, a local branch) goes by that name too.
fn unambiguous(repo: &Repository, r: &Ref) -> String {
    let same = repo.revparse_single(&r.short).and_then(|o| o.peel_to_commit()).is_ok_and(|c| c.id() == r.id);
    if same { r.short.clone() } else { format!("refs/{}/{}", if r.remote.is_some() { "remotes" } else { "heads" }, r.short) }
}

/// Lower-case names of the branches git remembers `branch` was created from (upstream and reflog).
fn started_from(repo: &Repository, refs: &[Ref], branch: &str) -> Vec<String> {
    let remotes = remote_names(repo).unwrap_or_default();
    let plain = |name: &str| {
        let name = name.trim_start_matches("refs/heads/").trim_start_matches("refs/remotes/");
        // `dev` or `origin/dev`
        match remotes.iter().any(|r| name.strip_prefix(r.as_str()).is_some_and(|n| n.starts_with('/'))) {
            true => split_remote(&remotes, name).1.to_lowercase(),
            false => name.to_lowercase(),
        }
    };
    let mut out = Vec::new();
    out.extend(refs.iter().find(|r| r.remote.is_none() && r.name == branch).and_then(|r| r.upstream.as_deref()).map(plain));
    // The oldest entry is the creation.
    let Ok(log) = repo.reflog(&format!("refs/heads/{branch}")) else { return out };
    let Some(created) = log.len().checked_sub(1).and_then(|i| log.get(i)) else { return out };
    if let Some(from) = created.message().ok().flatten().and_then(|m| m.strip_prefix("branch: Created from ")) {
        out.push(plain(from));
    }
    if let Ok(head) = repo.reflog("HEAD") {
        let from = head.iter().filter(|e| e.id_new() == created.id_new()).find_map(|e| {
            let (from, to) = e.message().ok().flatten()?.strip_prefix("checkout: moving from ")?.split_once(" to ")?;
            (to == branch).then(|| plain(from))
        });
        out.extend(from);
    }
    out
}

fn on_first_parents(repo: &Repository, base: &Base) -> Result<bool, git2::Error> {
    let mut c: Commit = repo.find_commit(base.id)?;
    // `behind` commits lie between the fork and the tip at most.
    for _ in 0..=base.behind {
        if c.id() == base.fork {
            return Ok(true);
        }
        if c.parent_count() == 0 {
            break;
        }
        c = c.parent(0)?;
    }
    Ok(false)
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use super::*;
    use crate::{rebase_commits, run_op, GitEnv, TodoItem};

    const OLD: &str = "2020-01-01T00:00:00Z";

    struct Repo {
        root: PathBuf,
        dir: PathBuf,
        env: GitEnv,
    }

    impl Repo {
        /// `main` with one commit, pushed to `origin`.
        fn new(name: &str) -> Self {
            let root = std::env::temp_dir().join(format!("gc-rebase-check-{name}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&root);
            let dir = root.join("work");
            Repository::init_bare(root.join("server.git")).unwrap();
            Repository::init(&dir).unwrap();
            let r = Self { root, dir, env: GitEnv { identity: Some(("Me".into(), "me@example.com".into())), ..GitEnv::default() } };
            r.git(&["symbolic-ref", "HEAD", "refs/heads/main"]);
            r.git(&["config", "user.email", "me@example.com"]);
            r.git(&["remote", "add", "origin", "../server.git"]);
            r.commit("first", "Me");
            r.git(&["push", "-q", "-u", "origin", "main"]);
            r
        }

        fn git(&self, args: &[&str]) -> String {
            let mut cmd = self.env.command(&self.dir, false);
            // Old commits, so that a few of them are enough to count as fallen behind.
            cmd.args(args).env("GIT_COMMITTER_DATE", OLD).env("GIT_AUTHOR_DATE", OLD);
            let out = crate::run(cmd, None).unwrap();
            assert!(out.ok, "{args:?}: {}", out.stderr);
            out.stdout.trim().to_owned()
        }

        fn write(&self, file: &str, text: &str) {
            std::fs::write(self.dir.join(file), text).unwrap();
        }

        /// Commits a file of its own, so nothing conflicts.
        fn commit(&self, name: &str, author: &str) {
            self.write(name, name);
            self.git(&["add", "-A"]);
            self.git(&["commit", "-q", "-m", name, &format!("--author={author} <{}@example.com>", author.to_lowercase())]);
        }

        fn commits(&self, prefix: &str, n: usize, author: &str) {
            for i in 0..n {
                self.commit(&format!("{prefix}{i}"), author);
            }
        }

        fn me(&self) -> Me {
            Me { emails: vec!["ME@example.com".into()], github: "octo".into() }
        }

        fn suggest(&self) -> Option<RebaseAdvice> {
            fallen_behind(&self.dir, &self.me()).unwrap().filter(|b| b.way == Way::Rebase).map(|b| b.advice)
        }

        fn way(&self) -> Option<Way> {
            fallen_behind(&self.dir, &self.me()).unwrap().map(|b| b.way)
        }

        fn check(&self, op: Op) -> Check {
            check_op(&self.dir, &self.me(), &op)
        }

        fn run(&self, op: Op) {
            run_op(&self.dir, &self.env, &op).unwrap();
        }

        /// `feature/x` with two commits, and five newer ones on `dev`, which is pushed.
        fn fallen_behind(name: &str) -> Self {
            let r = Self::new(name);
            r.git(&["switch", "-q", "-c", "dev"]);
            r.commit("dev", "Ayşe");
            r.git(&["switch", "-q", "-c", "feature/x"]);
            r.commits("x", 2, "Me");
            r.git(&["switch", "-q", "dev"]);
            r.commits("new", MIN_BEHIND, "Ayşe");
            r.git(&["push", "-q", "-u", "origin", "dev"]);
            r.git(&["switch", "-q", "feature/x"]);
            r
        }
    }

    impl Drop for Repo {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.root);
        }
    }

    fn people(check: Check) -> Vec<(String, usize)> {
        match check {
            Check::Shared(p) => p.people.into_iter().map(|t| (t.name, t.commits)).collect(),
            Check::Clear => Vec::new(),
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn a_merge_that_writes_over_ignored_files_is_asked_about() {
        let r = Repo::new("overwrites");
        r.write(".gitignore", "*.env\n");
        r.git(&["add", "-A"]);
        r.git(&["commit", "-q", "-m", "Ignore"]);
        r.git(&["switch", "-q", "-c", "side"]);
        r.write("local.env", "theirs");
        r.write("new.env", "theirs");
        r.git(&["add", "-f", "local.env", "new.env"]);
        r.git(&["commit", "-q", "-m", "Track them"]);
        r.git(&["switch", "-q", "main"]);
        assert_eq!(r.check(Op::Merge("side".into())), Check::Clear, "nothing is on disk");
        r.write("local.env", "mine");
        r.write("other.env", "mine");
        for _ in 0..2 {
            assert_eq!(r.check(Op::Merge("side".into())), Check::Overwrites(vec!["local.env".into()]), "every time");
        }
        r.run(Op::Merge("side".into()));
        assert_eq!(r.check(Op::Merge("side".into())), Check::Clear);
    }

    #[test]
    fn cherry_picks_and_reverts_over_ignored_files_are_asked_about() {
        let r = Repo::new("brought-back");
        r.write("local.env", "old");
        r.git(&["add", "-A"]);
        r.git(&["commit", "-q", "-m", "Settings"]);
        let added = repo_id(&r, "HEAD");
        r.git(&["rm", "-q", "--cached", "local.env"]);
        r.write(".gitignore", "*.env\n");
        r.git(&["add", "-A"]);
        r.git(&["commit", "-q", "-m", "Stop tracking"]);
        let removed = repo_id(&r, "HEAD");
        let asked = Check::Overwrites(vec!["local.env".into()]);
        assert_eq!(r.check(Op::Revert(vec![removed])), asked);
        assert_eq!(r.check(Op::CherryPick(vec![added, removed])), asked);
        // The other way round they only remove it, which git leaves alone.
        assert_eq!(r.check(Op::Revert(vec![added])), Check::Clear);
        assert_eq!(r.check(Op::CherryPick(vec![removed])), Check::Clear);
        std::fs::remove_file(r.dir.join("local.env")).unwrap();
        assert_eq!(r.check(Op::Revert(vec![removed])), Check::Clear, "nothing is on disk");
    }

    #[test]
    fn suggests_and_rebases_a_branch_that_fell_behind() {
        let r = Repo::fallen_behind("suggest");
        let a = r.suggest().unwrap();
        assert_eq!((a.branch.as_str(), a.onto.as_str(), a.ahead, a.behind, a.pushed.as_deref(), a.conflicts), ("feature/x", "origin/dev", 2, 5, None, false));
        r.git(&["push", "-q", "origin", "feature/x"]);
        assert_eq!(r.suggest().unwrap().pushed.as_deref(), Some("origin/feature/x"));

        // Both kinds of uncommitted changes survive the rebase.
        r.write("x0", "changed");
        r.write("untracked", "kept");
        let op = Op::RebaseBranch { branch: a.branch, onto: a.onto };
        assert_eq!(r.check(op.clone()), Check::Clear);
        r.run(op);
        assert_eq!(r.git(&["rev-list", "--count", "origin/dev..feature/x"]), "2");
        assert_eq!(r.git(&["rev-list", "--count", "feature/x..origin/dev"]), "0");
        assert_eq!(std::fs::read_to_string(r.dir.join("x0")).unwrap(), "changed");
        assert!(r.dir.join("untracked").exists());
        assert_eq!(r.suggest(), None);
    }

    #[test]
    fn suggests_nothing_when_a_rebase_would_not_help() {
        let r = Repo::fallen_behind("unsuitable");
        for name in ["release/1.0", "staging"] {
            r.git(&["switch", "-q", "-c", name]);
            assert_eq!(r.suggest(), None, "{name}");
        }
        for name in ["dev", "main"] {
            r.git(&["switch", "-q", name]);
            assert_eq!(r.suggest(), None, "{name}");
        }
        r.git(&["switch", "-q", "--detach", "feature/x"]);
        assert_eq!(r.suggest(), None);

        // The remote branch has something the local one doesn't.
        r.git(&["switch", "-q", "feature/x"]);
        r.git(&["push", "-q", "-u", "origin", "feature/x"]);
        r.git(&["reset", "-q", "--hard", "HEAD~1"]);
        assert_eq!(r.suggest(), None);
        r.git(&["merge", "-q", "--ff-only", "origin/feature/x"]);
        assert!(r.suggest().is_some());
        // Deleted on the remote: probably merged there.
        r.git(&["update-ref", "-d", "refs/remotes/origin/feature/x"]);
        assert_eq!(r.suggest(), None);
        r.git(&["branch", "--unset-upstream"]);
        assert!(r.suggest().is_some());
        // It already has a merge, which a rebase would undo.
        r.git(&["switch", "-q", "-c", "merged"]);
        r.git(&["merge", "-q", "--no-ff", "--no-edit", "dev~1"]);
        assert_eq!(r.suggest(), None);
        assert_eq!(r.check(Op::Merge("dev".into())), Check::Clear);

        // Squash merged into dev.
        r.git(&["switch", "-q", "dev"]);
        r.git(&["merge", "-q", "--squash", "feature/x"]);
        r.git(&["commit", "-q", "-m", "squashed"]);
        r.git(&["push", "-q"]);
        r.git(&["switch", "-q", "feature/x"]);
        assert_eq!(r.suggest(), None);
    }

    #[test]
    fn empty_repository_and_unrelated_history_are_no_problem() {
        let r = Repo::new("empty");
        r.git(&["checkout", "-q", "--orphan", "alone"]);
        assert_eq!(r.suggest(), None);
        assert_eq!(r.check(Op::Merge("main".into())), Check::Clear);
        assert_eq!(r.check(Op::Rebase("main".into())), Check::Clear);
        r.commit("alone", "Me");
        assert_eq!(r.suggest(), None);
        assert_eq!(r.check(Op::Merge("main".into())), Check::Clear);
        assert_eq!(r.check(Op::Rebase("missing".into())), Check::Clear);
    }

    #[test]
    fn a_few_new_commits_are_not_enough() {
        let r = Repo::fallen_behind("few");
        r.git(&["update-ref", "refs/remotes/origin/dev", "dev~1"]);
        r.git(&["branch", "-f", "dev", "dev~1"]);
        assert_eq!(r.way(), None);
    }

    /// Whatever its history looks like, a branch that is behind gets some advice.
    #[test]
    fn every_kind_of_branch_gets_its_own_advice() {
        let r = Repo::fallen_behind("ways");
        // New, and nothing done on it yet.
        r.git(&["switch", "-q", "-c", "empty", "dev~5"]);
        assert_eq!(r.way(), Some(Way::FastForward));
        r.run(Op::FastForward("origin/dev".into()));
        assert_eq!(r.way(), None);

        // Updated with a merge before.
        r.git(&["switch", "-q", "-c", "merged", "feature/x"]);
        r.git(&["merge", "-q", "--no-edit", "dev~5"]);
        assert_eq!(r.way(), Some(Way::Rebase), "that merge had nothing to do");
        r.git(&["merge", "-q", "--no-edit", "dev"]);
        r.git(&["switch", "-q", "dev"]);
        r.commits("newer", 5, "Ayşe");
        r.git(&["push", "-q"]);
        r.git(&["switch", "-q", "merged"]);
        assert_eq!(r.way(), Some(Way::MergeAgain));

        // Shared: names, and no rebase.
        r.git(&["switch", "-q", "feature/x"]);
        r.commits("a", 2, "Ayşe");
        r.commit("b", "Bob");
        assert_eq!(r.way(), Some(Way::Rebase), "not pushed, so only here");
        r.git(&["push", "-q", "-u", "origin", "feature/x"]);
        assert_eq!(r.way(), Some(Way::MergeShared(vec!["Ayşe".into(), "Bob".into()])));

        // The remote branch has more.
        r.git(&["reset", "-q", "--hard", "HEAD~1"]);
        assert_eq!(r.way(), Some(Way::PullFirst { diverged: false }));
        r.commit("mine", "Me");
        assert_eq!(r.way(), Some(Way::PullFirst { diverged: true }));
        // Pull wouldn't bring it.
        r.git(&["branch", "--unset-upstream"]);
        assert_eq!(r.way(), None);

        // Merged with a merge commit: the branch is finished.
        r.git(&["reset", "-q", "--hard", "origin/feature/x"]);
        r.git(&["switch", "-q", "dev"]);
        r.git(&["merge", "-q", "--no-ff", "--no-edit", "feature/x"]);
        r.commits("after", 5, "Ayşe");
        r.git(&["push", "-q"]);
        r.git(&["switch", "-q", "feature/x"]);
        assert_eq!(r.way(), None);
    }

    #[test]
    fn announces_conflicts_without_touching_the_repository() {
        let r = Repo::fallen_behind("conflict");
        r.write("new0", "mine");
        r.git(&["add", "-A"]);
        r.git(&["commit", "-q", "-m", "clash"]);
        let objects = r.git(&["count-objects"]);
        assert!(r.suggest().unwrap().conflicts);
        assert_eq!(r.git(&["count-objects"]), objects);
        assert_eq!(r.git(&["status", "--porcelain"]), "");
    }

    #[test]
    fn finds_the_branch_it_came_from() {
        let r = Repo::fallen_behind("base");
        // Released: `main` now contains the commit the branch started from as well.
        r.git(&["switch", "-q", "main"]);
        r.git(&["merge", "-q", "--ff-only", "dev"]);
        r.commits("hot", 3, "Ayşe");
        r.git(&["push", "-q"]);
        r.git(&["switch", "-q", "feature/x"]);
        assert_eq!(r.suggest().unwrap().onto, "origin/dev");
        // Nothing but the upstream git set by itself tells these apart.
        r.git(&["switch", "-q", "-c", "hotfix", "--track", "origin/main"]);
        r.git(&["reset", "-q", "--hard", "dev~2"]);
        r.commit("fix", "Me");
        assert_eq!(r.suggest().unwrap().onto, "origin/main");
        // The reflog does the same for a local branch.
        r.git(&["switch", "-q", "main"]);
        r.git(&["branch", "hotfix2", "main"]);
        r.git(&["switch", "-q", "hotfix2"]);
        r.git(&["reset", "-q", "--hard", "dev~2"]);
        r.commit("fix2", "Me");
        assert_eq!(r.suggest().unwrap().onto, "origin/main");
        // A tag with the same name must not be taken for the branch.
        r.git(&["tag", "origin/main", "dev~5"]);
        assert_eq!(r.suggest().unwrap().onto, "refs/remotes/origin/main");
    }

    #[test]
    fn offers_a_rebase_when_the_base_is_merged_in() {
        let r = Repo::fallen_behind("merge");
        let offered = |op| match r.check(op) {
            Check::RebaseInstead(a) => Some((a.branch, a.onto)),
            Check::Clear => None,
            other => panic!("{other:?}"),
        };
        let x = |onto: &str| Some(("feature/x".to_owned(), onto.to_owned()));
        assert_eq!(offered(Op::Merge("dev".into())), x("dev"));
        assert_eq!(offered(Op::Merge("origin/dev".into())), x("origin/dev"));
        // Not the branch it came from, nor a merge in the other direction.
        assert_eq!(offered(Op::Merge("main".into())), None);
        r.git(&["branch", "other", "dev"]);
        assert_eq!(offered(Op::Merge("other".into())), None);
        r.git(&["switch", "-q", "dev"]);
        assert_eq!(offered(Op::Merge("feature/x".into())), None);
        assert_eq!(offered(Op::CheckoutAndMerge { target: "feature/x".into(), source: "dev".into() }), x("dev"));
        // Shared: a merge is the better choice.
        r.git(&["switch", "-q", "feature/x"]);
        r.commit("theirs", "Ayşe");
        r.git(&["push", "-q", "origin", "feature/x"]);
        assert_eq!(offered(Op::Merge("dev".into())), None);
        assert_eq!(r.suggest(), None);
        // Git refuses these on its own while something is in progress.
        assert!(!people(r.check(Op::Rebase("dev".into()))).is_empty());
        r.git(&["merge", "-q", "--no-ff", "--no-commit", "dev"]);
        assert_eq!(r.check(Op::Rebase("dev".into())), Check::Clear);
    }

    #[test]
    fn lists_the_others_on_a_shared_branch() {
        let r = Repo::fallen_behind("shared");
        r.commits("a", 2, "Ayşe");
        r.commit("b", "Bob");
        let rebase = || Op::Rebase("dev".into());
        let (ayse, bob) = (("Ayşe".to_owned(), 2), ("Bob".to_owned(), 1));
        // Not pushed: nobody else has these commits.
        assert_eq!(r.check(rebase()), Check::Clear);
        r.git(&["push", "-q", "-u", "origin", "feature/x"]);
        assert_eq!(people(r.check(rebase())), [ayse.clone(), bob.clone()]);
        assert_eq!(people(r.check(Op::AddToCommit(repo_id(&r, "HEAD~1")))), [ayse.clone(), bob.clone()]);
        // From another branch, too.
        r.git(&["switch", "-q", "main"]);
        // Already on top of it: nothing is rewritten.
        assert_eq!(r.check(Op::RebaseBranch { branch: "feature/x".into(), onto: "main".into() }), Check::Clear);
        assert_eq!(people(r.check(Op::RebaseBranch { branch: "feature/x".into(), onto: "dev".into() })), [ayse.clone(), bob.clone()]);
        r.git(&["switch", "-q", "feature/x"]);

        // Someone pushed since, and the local commits on top are only here.
        r.git(&["reset", "-q", "--hard", "HEAD~1"]);
        r.commits("local", 2, "Me");
        let Check::Shared(p) = r.check(rebase()) else { panic!() };
        assert_eq!((p.remote_name().as_str(), p.missing, p.people.len()), ("origin/feature/x", 1, 2));
        assert_eq!(r.check(Op::AddToCommit(repo_id(&r, "HEAD~1"))), Check::Clear);
        assert_eq!(r.check(Op::Pull { rebase: true }), Check::Clear);

        // Interactive: only from the first change on.
        let onto = "HEAD~4".to_owned();
        let items = |change: usize, action| {
            let list = rebase_commits(&r.dir, &onto).unwrap().into_iter().enumerate();
            list.map(|(i, (id, summary, message))| TodoItem { action: if i == change { action } else { TodoAction::Pick }, id, summary, message }).collect::<Vec<_>>()
        };
        let interactive = |change, action| r.check(Op::InteractiveRebase { onto: onto.clone(), items: items(change, action) });
        assert_eq!(interactive(9, TodoAction::Drop), Check::Clear);
        assert_eq!(interactive(2, TodoAction::Reword), Check::Clear);
        assert_eq!(people(interactive(1, TodoAction::Reword)), [ayse.clone(), bob.clone()]);
        // Squashing into the last pushed commit changes that one.
        assert_eq!(people(interactive(2, TodoAction::Squash)), [ayse, bob]);
    }

    fn repo_id(r: &Repo, rev: &str) -> Oid {
        Oid::from_str(&r.git(&["rev-parse", rev])).unwrap()
    }

    #[test]
    fn other_peoples_commits_on_the_base_do_not_count() {
        let r = Repo::fallen_behind("base-commits");
        r.git(&["push", "-q", "-u", "origin", "feature/x"]);
        assert_eq!(r.check(Op::Rebase("dev".into())), Check::Clear);
        assert_eq!(r.check(Op::Rebase("main".into())), Check::Clear);
        // A base with an unusual name.
        r.git(&["switch", "-q", "-c", "sprint", "main"]);
        r.commits("s", 2, "Bob");
        r.git(&["switch", "-q", "-c", "y"]);
        r.commit("y", "Me");
        r.git(&["push", "-q", "origin", "y"]);
        r.git(&["switch", "-q", "sprint"]);
        r.commit("s-more", "Bob");
        r.git(&["switch", "-q", "y"]);
        assert_eq!(r.check(Op::Rebase("sprint".into())), Check::Clear);
        // The main branch belongs to everyone.
        r.git(&["switch", "-q", "dev"]);
        assert_eq!(people(r.check(Op::Rebase("feature/x".into()))), [("Ayşe".to_owned(), 6)]);
    }

    /// The branch pulls from `origin/dev`, but was pushed under its own name.
    #[test]
    fn pull_with_rebase_can_rewrite_a_pushed_branch() {
        let r = Repo::fallen_behind("pull");
        r.commit("theirs", "Bob");
        r.git(&["push", "-q", "origin", "feature/x"]);
        r.git(&["branch", "-q", "--set-upstream-to=origin/dev"]);
        assert_eq!(people(r.check(Op::Pull { rebase: true })), [("Bob".to_owned(), 1)]);
        assert_eq!(r.check(Op::Pull { rebase: false }), Check::Clear);
    }

    #[test]
    fn recognizes_the_user() {
        let me = Me { emails: vec!["Me@Work.example".into()], github: "Octo".into() };
        for own in ["me@work.example", "octo@users.noreply.github.com", "12+OCTO@users.noreply.github.com"] {
            assert!(me.is(own), "{own}");
        }
        for other in ["", "you@work.example", "octo@example.com", "12+octopus@users.noreply.github.com"] {
            assert!(!me.is(other), "{other}");
        }
        assert!(!Me::default().is("@users.noreply.github.com"));
    }

    #[test]
    fn a_conflict_in_the_stashed_changes_is_reported() {
        let r = Repo::fallen_behind("autostash");
        r.write("new0", "mine");
        r.git(&["add", "new0"]);
        let e = run_op(&r.dir, &r.env, &Op::Rebase("dev".into())).unwrap_err();
        assert!(e.message.starts_with("Rebase finished, but"), "{}", e.message);
        assert_eq!(r.git(&["stash", "list"]).lines().count(), 1);
    }
}
