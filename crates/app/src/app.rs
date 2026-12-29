//! Application state: profiles, repository tabs, background jobs and dialogs.
//!
//! Git operations don't block the UI thread: each job runs on its own thread, returns its result over a channel, and
//! the results are handled every frame. Only one write job at a time per tab.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::{Arc, Weak};

use eframe::egui::{self, vec2, Align, Color32, Frame, Layout, Margin, RichText, Sense, TextEdit};
use gc_git::{short, BranchUpdates, CommitDetails, DiffSource, FileDiff, GitEnv, Oid, Op, OpError, RefKind, RepoOp, RepoSnapshot, ResetMode, TodoAction, TodoItem};

use crate::change_author::ChangeAuthor;
use crate::clone_picker::{self, ClonePicker};
use crate::commit_search::{self, CommitSearch};
use crate::compare::{self, Compare};
use crate::conflict_view::{self, ConflictView};
use crate::containing::Containing;
use crate::diff_view::{self, DiffView};
use crate::dialog::{self, Foot, Kind};
use crate::draft::Draft;
use crate::file_picks::FilePicks;
use crate::github::{self, PrRequest};
use crate::{oauth, bitbucket, hosting::{self, Host}};
use crate::gk_import::{self, GkProfile};
use crate::reopen_conflicts::ReopenConflicts;
use crate::revert_merge::RevertMerge;
use crate::merge_preview::MergePreview;
use crate::profile::{self, Config, Profile, UiState, Workspace};
use crate::squash_merge::SquashMerge;
use crate::remote_status::RemoteStatus;
use crate::avatar::Avatars;
use crate::settings::{self, Section, SettingsAction, SettingsPage};
use crate::start_page::{self, StartAction, StartCtx, WsView};
use crate::switch_branch::{self, SwitchBranch};
use crate::untrack::Untrack;
use crate::update;
use crate::update_branches;
use crate::upstream::{self, UpstreamDialog};
use crate::workspace::{self, RepoInfo};
use crate::hook_rejected::HookRejected;
use crate::i18n::{self, t as tr, Lang};
use crate::lost_commits::LostCommits;
use crate::drop_commits::DropCommits;
use crate::move_commits::MoveCommits;
use crate::tf;
use crate::theme::icons;
use crate::system;
use crate::tag_details::TagDetails;
use crate::{arrow_keys, graph_view, graphics, panel, rebase_guard, rows, sidebar, theme};

const INITIAL_COMMITS: usize = 2000;
const PAGE_COMMITS: usize = 200;

/// Requests from the UI; applied at the end of the frame.
pub enum Action {
    Select(Oid),
    /// A click with Ctrl (`range: false`) adds to or removes from the selection; with Shift (`range: true`) it
    /// selects everything from the last selected commit up to this one.
    SelectMore { id: Oid, range: bool },
    /// Add this ref (`refs/heads/x`) to the ones in focus or take it out; `None` shows everything again.
    FocusBranch(Option<String>),
    /// Select it and scroll the graph to its row (from the left panel).
    Reveal(Oid),
    Op(Op),
    /// Run an operation although the check raised this question about it.
    Confirmed(Op, gc_git::Check),
    PushCurrent,
    Undo,
    Redo,
    OpenDiff { source: DiffSource, path: String },
    OpenConflict(String),
    CloseConflict,
    /// Close the conflict view without saving, once the user agreed to lose what was chosen or typed in it.
    DropConflict,
    /// Write the resolved content and stage it.
    SaveResolved { path: String, content: String },
    ReloadDiff,
    SwitchProfile(usize),
    FinishImport(Vec<(GkProfile, ImportTarget)>),
    InstallUpdate,
    /// Restart into the installed update.
    Relaunch,
    /// Close and start again, for a setting that is only read at the start.
    Restart,
    Quit,
    CloseDiff,
    /// Load the history / blame of the open diff's file.
    LoadHistory,
    OpenUrl(String),
    LoadBlame,
    /// Blame the file as it was before the commit that last changed a line; `path` and `line`
    /// are where it is in that commit.
    BlameBefore { commit: Oid, path: String, line: usize },
    /// Load the messages for the list below the commit box; `email` is the one the user commits with.
    LoadRecentMessages { email: String },
    LoadMore,
    /// Commit search: double the number of loaded commits.
    LoadOlder,
    /// Open the commit search bar, or focus it if it is already open.
    Search,
    /// Pick out the commits of whoever wrote this one; `None`: everyone again.
    PickAuthor(Option<Oid>),
    /// Commit search: look for a text in what the commits change.
    SearchChanges(commit_search::Job),
    /// Find this text in the diff that was just opened.
    FindInDiff(String),
    /// Look up what reverting this merge would undo, then ask.
    StartRevertMerge(Oid),
    /// Look up what the branch would bring into the checked-out one as a single commit, then ask for the message.
    StartSquashMerge { name: String, remote: bool },
    /// Look up who wrote these commits, then ask for the new author.
    StartChangeAuthor(Vec<Oid>),
    /// Look up what would leave the checked-out branch from this commit on, then ask for the new branch's name.
    StartMoveCommits(Oid),
    /// Look up what would leave this local branch, then ask whether to make it the same as its remote branch.
    StartUpstreamReset(String),
    /// Look up what dropping these commits would change, then ask.
    StartDropCommits(Vec<Oid>),
    StartInteractive(String),
    /// Ask where to save these commits (oldest first) as a patch file.
    SavePatch(Vec<Oid>),
    /// Ask for a patch file, then show what is in it.
    OpenPatch,
    /// Open the "Lost commits" dialog and start looking for them.
    FindLostCommits,
    /// Load what a lost line of work changes, for that dialog.
    LoadLostChanges { base: Option<Oid>, tip: Oid },
    /// Look up which branches and tags have this commit, in a dialog.
    FindContaining(Oid),
    /// Show what `tip` adds since it split from `base`.
    Compare { base: compare::Side, tip: compare::Side },
    CloseCompare,
    /// Try the merge of these two commits, for the open preview.
    LoadMergePreview { ours: Oid, theirs: Oid },
    Dialog(Dialog),
    Copy(String),
    OpenFile(String),
    /// Look up what git tracks at this path, then ask before it stops tracking it.
    StartUntrack(String),
    /// Open another worktree of this repository in its own tab.
    OpenWorktree(PathBuf),
    /// Load the tab's repository again, after it couldn't be opened.
    Reload,
    /// Close the current tab.
    CloseTab,
    /// Something that wasn't a git operation failed; the text is shown to the user.
    Failed(String),
}

/// The branch being dragged (or dropped onto).
#[derive(Debug, Clone)]
pub struct DragBranch {
    pub name: String,
    pub remote: bool,
}

/// A sidebar section being dragged by its header to another place in the list.
pub struct DragSection {
    pub key: &'static str,
    pub icon: &'static str,
    pub title: &'static str,
}

/// Branch drag and drop: `can_start` lets a drag begin here; dropping another branch opens the window with the
/// choices.
pub fn branch_dnd(ui: &egui::Ui, resp: &egui::Response, me: &DragBranch, can_start: bool, actions: &mut Vec<Action>) {
    if can_start && resp.drag_started() {
        resp.dnd_set_drag_payload(me.clone());
    }
    let other = |s: &DragBranch| s.name != me.name;
    if resp.dnd_hover_payload::<DragBranch>().is_some_and(|s| other(&s)) {
        ui.painter().rect_stroke(resp.rect, 3.0, egui::Stroke::new(2.0, theme::c().accent), egui::StrokeKind::Inside);
    }
    if let Some(src) = resp.dnd_release_payload::<DragBranch>()
        && other(&src)
    {
        actions.push(Action::Dialog(Dialog::DropBranch { source: (*src).clone(), target: me.clone() }));
    }
}

pub enum Dialog {
    CreateTag { at: Oid, at_label: String, name: String, message: String },
    /// `orphaned`: number of commits only this tag holds (`None` if it couldn't be counted); `remote`: for the "also delete it there" option.
    ConfirmDeleteTag { name: String, orphaned: Option<usize>, remote: Option<String>, on_remote: bool },
    /// A branch was dropped onto another branch.
    DropBranch { source: DragBranch, target: DragBranch },
    CreateBranch { at: String, at_label: String, name: String, checkout: bool },
    /// `upstream`: its name if a remote branch of the same name is tracked; `untrack` is asked only then.
    RenameBranch { from: String, name: String, upstream: Option<String>, untrack: bool },
    Upstream(UpstreamDialog),
    SwitchBranch(SwitchBranch),
    ForcePush { set_upstream: Option<(String, String)> },
    HookRejected(HookRejected),
    /// Add a remote (`edit: None`) or edit one (`edit`: its current name and URL).
    Remote { edit: Option<(String, String)>, name: String, url: String },
    ConfirmRemoveRemote { name: String, url: String, usage: gc_git::RemoteUsage },
    ConfirmDropStash(usize, Oid),
    /// `current`: the whole message as listed.
    RenameStash { index: usize, id: Oid, current: String, name: String },
    /// `name`: the new branch's. The rest is as in `RenameStash`.
    StashBranch { index: usize, id: Oid, current: String, name: String },
    /// `from`: the full ref the dialog was opened on; `must_create`: it can't be checked out as is.
    /// `folder: None` follows the branch name.
    AddWorktree { from: String, branch: String, must_create: bool, create: bool, name: String, folder: Option<String> },
    ConfirmRemoveWorktree { worktree: gc_git::Worktree, removal: gc_git::WorktreeRemoval },
    /// `path`: only this file, staged and unstaged; without it everything that is staged.
    Stash { path: Option<String>, message: String },
    /// A discard that can't be undone; `what` is shown to the user.
    ConfirmDiscard { what: String, op: Op },
    Untrack(Untrack),
    /// Abort the merge, rebase… in progress, or skip the commit a rebase stopped at.
    ConfirmStop(Op),
    /// Leaving the conflict view would lose what was chosen or typed; `next` is what the user asked for.
    LeaveConflict { path: String, next: Option<Box<Action>> },
    /// `backup`: move the changes to the stash list instead of deleting them.
    DiscardAll { backup: bool },
    /// `name`: `origin/x`; `only_here`: number of commits that are on no other branch or tag (`None` if it couldn't
    /// be computed); `tracking`: local branches that track this one.
    ConfirmDeleteRemoteBranch { name: String, remote: String, branch: String, expected: Oid, only_here: Option<usize>, tracking: Vec<String> },
    /// `unpushed`: number of commits that are on no remote (`None` if it couldn't be counted); deleting is a single step either way.
    ConfirmDeleteBranches { names: Vec<String>, unpushed: Option<usize> },
    /// Merged or orphaned local branches (or why they could not be read); the flag is whether the row is ticked.
    CleanupBranches(Result<Vec<(gc_git::StaleBranch, bool)>, String>),
    LostCommits(LostCommits),
    Containing(Containing),
    TagDetails(TagDetails),
    InteractiveRebase { onto: String, items: Vec<TodoItem> },
    SquashMerge(SquashMerge),
    ReopenConflicts(ReopenConflicts),
    RevertMerge(RevertMerge),
    ApplyPatch(Arc<gc_git::PatchFile>),
    ChangeAuthor(ChangeAuthor),
    MoveCommits(MoveCommits),
    UpstreamReset(gc_git::UpstreamReset),
    DropCommits(DropCommits),
    CreatePr { head: String, base: String, title: String, body: String, sending: bool },
    /// A new (`edit: None`) or an existing workspace; unless `all_profiles`, it is visible only in the active
    /// profile.
    Workspace { edit: Option<usize>, name: String, folder: String, all_profiles: bool },
    /// Confirmation for installing a new version; the update itself is kept in `GcApp::update`.
    Update { version: String, notes: String },
    Clone { url: String, parent: String, pick: ClonePicker },
    /// The checked-out branch fell behind the one it came from.
    Behind { behind: gc_git::Behind, never: bool },
    MergePreview(MergePreview),
    /// Asked before a rebase of a shared branch, or a merge that should rather be a rebase.
    CheckedOp { op: Op, check: gc_git::Check },
    ImportGitKraken(Vec<(GkProfile, ImportTarget)>),
}

#[derive(Clone, Copy, PartialEq)]
pub enum ImportTarget {
    Skip,
    Existing(usize),
    New,
}

#[derive(Default)]
pub struct TabUi {
    pub filter: String,
    /// Put the cursor in the filter box on the next frame.
    pub focus_filter: bool,
    pub summary: String,
    pub body: String,
    /// The list opened from "Add co-author".
    pub co_author: Option<panel::co_author::Picker>,
    /// The list opened from "Recent messages" and the texts it replaced.
    pub reuse: panel::message_reuse::Reuse,
    pub amend: bool,
    /// The (summary, description) written before amend was turned on; comes back when it is turned off.
    pub pre_amend: Option<(String, String)>,
    /// The commit whose message is being edited in the right panel: (commit, summary, description).
    pub edit_msg: Option<(Oid, String, String)>,
    /// Whether the file list is shown as flat paths (the default is a tree, like GitKraken).
    pub path_view: bool,
    /// Shows only the changed files whose path contains this, in the list `file_filter_list` stands for.
    pub file_filter: String,
    pub file_filter_list: u64,
    pub file_rows: arrow_keys::FileRows,
    pub picks: FilePicks,
    /// Keys of the closed sections and folders; everything is open by default (except TAGS, see `is_open`).
    pub collapsed: HashSet<String>,
    /// Content height of the left panel's sections in the previous frame (for sharing out the space).
    pub section_h: [Option<f32>; 6],
    /// Section heights the user set by dragging the separators.
    pub section_user_h: [Option<f32>; 6],
    /// Keys of the sidebar sections in the order the user dragged them into; empty is the default order.
    pub section_order: Vec<String>,
}

impl TabUi {
    pub fn is_open(&self, key: &str) -> bool {
        // The TAGS section is closed by default: being in the set means it is open.
        self.collapsed.contains(key) == (key == TAGS_SECTION)
    }

    /// Whether a filter is hiding files in the right panel.
    pub fn filters_files(&self) -> bool {
        !self.file_filter.trim().is_empty()
    }

    /// Clears what belonged to the commit just made; the layout stays as the user arranged it.
    fn after_commit(&mut self) {
        let old = std::mem::take(self);
        *self = Self { path_view: old.path_view, collapsed: old.collapsed, section_user_h: old.section_user_h, section_order: old.section_order, ..Self::default() };
    }

    pub fn toggle(&mut self, key: &str) {
        if !self.collapsed.remove(key) {
            self.collapsed.insert(key.to_owned());
        }
    }
}

/// The left panel section that starts out closed.
pub const TAGS_SECTION: &str = "sec:tag";

pub struct RepoTab {
    pub id: u64,
    pub path: PathBuf,
    pub snap: Option<Arc<RepoSnapshot>>,
    pub error: Option<String>,
    pub loading: bool,
    pub reload_pending: bool,
    pub limit: usize,
    /// Refs to show alone in the graph; the snapshot tells which ones it was loaded with.
    focused_refs: Vec<String>,
    pub busy: Option<String>,
    /// Text of the loading screen that covers the repository view while a job that changes the working directory
    /// runs.
    pub overlay: Option<(&'static str, std::time::Instant)>,
    pub selected: Option<Oid>,
    pub details: Option<Arc<CommitDetails>>,
    /// All selected commits when there is more than one (in graph order, newest first); empty for a single selection.
    pub multi: Vec<Oid>,
    /// The combined change of `multi` (from the oldest one's parent to the newest one).
    pub multi_changes: Option<(Vec<Oid>, Arc<gc_git::Changes>)>,
    /// Two branches, or a commit and the files on disk, being compared; shown in the right panel instead of the selection.
    pub compare: Option<Compare>,
    pub diff: Option<DiffView>,
    pub conflict: Option<ConflictView>,
    pub scroll_to: Option<usize>,
    /// Scroll the graph only as far as it takes to show this row.
    pub keep_in_view: Option<usize>,
    pub merge_parent: Option<(Oid, usize)>,
    /// Whose commits stand out in the graph.
    pub authors: crate::author_filter::AuthorFilter,
    /// The commit search bar, while it is open.
    pub search: Option<CommitSearch>,
    /// Asks for a refresh when the repository changes; dropped when the tab closes, which stops the watching.
    watcher: Option<gc_git::RepoWatcher>,
    /// The repository changed while in the background; it is refreshed when the tab is opened.
    stale: bool,
    pub ui: TabUi,
    /// The state before an operation that changes refs started; goes into the undo list if it succeeds.
    before: Option<gc_git::RefState>,
    pub undo: Vec<UndoEntry>,
    pub redo: Vec<UndoEntry>,
    pr_generation: u64,
    last_fetch: Option<std::time::Instant>,
    /// Which remotes the last fetch couldn't update; shown in the REMOTE section until a fetch succeeds.
    remote_status: RemoteStatus,
    /// Held by network operations, so a fetch in the background and the user's pull or push don't collide.
    network: Arc<std::sync::Mutex<()>>,
    /// The question a check raised, until this tab is on screen and no other dialog is open.
    question: Option<Dialog>,
    /// The state (`rebase_guard::state_key`) that `behind` is, or is being, worked out for.
    rebase_key: Option<u64>,
    /// Waits for a moment when a popup doesn't get in the way.
    /// Stays until the next answer, so that the mark beside the branch name doesn't flicker.
    behind: Option<gc_git::Behind>,
    /// `behind` is the answer for `rebase_key`.
    behind_known: bool,
    /// Open PRs of a supported remote, or the reason they couldn't be fetched.
    pub prs: Arc<Vec<github::PullRequest>>,
    pub prs_error: Option<String>,
}

/// An operation that can be undone: the ref state before and after it.
pub struct UndoEntry {
    label: String,
    before: gc_git::RefState,
    after: gc_git::RefState,
    soft: bool,
    /// For a rename, Undo/Redo renames the branch again instead of writing the ref state back.
    rename: Option<gc_git::Rename>,
}

impl RepoTab {
    fn workdir(&self) -> PathBuf {
        self.snap.as_ref().map_or_else(|| self.path.clone(), |s| s.workdir.clone())
    }

    /// Closes the comparison together with a diff opened from it.
    fn close_compare(&mut self) {
        self.compare = None;
        if self.diff.as_ref().is_some_and(|d| compare::is_source(d.origin().0)) {
            self.diff = None;
        }
    }

    /// Adds what `op` did to the Undo list; `before`: the branches as they were when it started.
    fn remember(&mut self, op: &Op, before: Option<gc_git::RefState>) {
        if let Some(before) = before
            && let Some(after) = gc_git::ref_state(&self.workdir())
            && before != after
        {
            let rename = match op {
                Op::RenameBranch(r) => Some(r.clone()),
                _ => None,
            };
            self.undo.push(UndoEntry { label: op_label(op), before, after, soft: op.soft_undo(), rename });
            self.redo.clear();
        }
    }

    fn remote_names(&self) -> Vec<String> {
        self.snap.iter().flat_map(|s| s.remotes.iter().map(|(name, _)| name.clone())).collect()
    }

    fn name(&self) -> String {
        match &self.snap {
            Some(s) => s.name.clone(),
            None => self.path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default(),
        }
    }
}

enum Msg {
    OAuth { id: String, session: Weak<()>, result: Result<(oauth::Account, String), String> },
    Loaded { tab: u64, result: Result<Arc<RepoSnapshot>, String> },
    Details { tab: u64, id: Oid, result: Result<CommitDetails, String> },
    MultiChanges { tab: u64, ids: Vec<Oid>, result: Result<gc_git::Changes, String> },
    SquashInfo { tab: u64, name: String, result: Result<gc_git::SquashInfo, String> },
    MergeSides { tab: u64, id: Oid, result: Result<Vec<gc_git::MergeSide>, String> },
    PatchRead { tab: u64, result: Result<gc_git::PatchFile, String> },
    AuthorInfo { tab: u64, result: Result<gc_git::AuthorChange, String> },
    Compared { tab: u64, run: u64, ids: (Oid, Oid), result: Result<gc_git::Comparison, String> },
    Diff { tab: u64, key: (DiffSource, String, bool, bool), result: Result<(FileDiff, crate::highlight::Highlight), String> },
    OpDone { tab: u64, op: Op, result: Result<String, OpError> },
    MergePreview { tab: u64, ids: (Oid, Oid), result: Result<gc_git::MergePreview, String> },
    /// `confirmed`: the question the user already said yes to.
    Checked { tab: u64, op: Op, confirmed: Option<gc_git::Check>, check: gc_git::Check },
    Behind { tab: u64, key: u64, result: Result<Option<gc_git::Behind>, String> },
    MoveInfo { tab: u64, result: Result<gc_git::CommitMove, OpError> },
    UpstreamReset { tab: u64, result: Result<gc_git::UpstreamReset, OpError> },
    DropInfo { tab: u64, result: Result<gc_git::CommitDrop, OpError> },
    RebaseList { tab: u64, onto: String, result: Result<Vec<(Oid, String, String)>, String> },
    RecentMessages { tab: u64, result: Result<Vec<gc_git::RecentMessage>, String> },
    LostCommits { tab: u64, result: Result<Vec<gc_git::LostCommit>, String> },
    ChangesSearched { tab: u64, batch: commit_search::Batch },
    LostChanges { tab: u64, tip: Oid, result: Result<gc_git::Changes, String> },
    Containing { tab: u64, id: Oid, result: Result<gc_git::Holders, String> },
    Pr(Result<String, String>),
    BitbucketAccount { id: String, email: String, token: String, result: Result<String, String> },
    Prs { tab: u64, generation: u64, result: Result<Vec<github::PullRequest>, String> },
    History { tab: u64, file: String, result: Result<Vec<gc_git::HistoryEntry>, String> },
    Blame { tab: u64, file: String, result: Result<diff_view::BlamePage, String> },
    /// The older version and the line there; `None`: the file didn't exist before the commit.
    BlameBefore { tab: u64, commit: Oid, path: String, result: Result<Option<(diff_view::BlamePage, usize)>, String> },
    UntrackInfo { tab: u64, result: Result<gc_git::UntrackInfo, OpError> },
    /// An init finished; if it succeeded, the repository opens in a tab.
    RepoReady { path: PathBuf, result: Result<(), String> },
    Cloned(Result<gc_git::CloneEnd, String>),
    /// Workspaces or repositories for the clone window.
    CloneChoices { session: Weak<()>, result: Result<clone_picker::Found, String> },
    AutoFetched { tab: u64, remotes: Vec<String>, error: Option<String> },
    /// File watcher: something changed in the repository.
    Changed { tab: u64 },
    /// A workspace folder was scanned.
    Scanned { folder: PathBuf, repos: Vec<RepoInfo> },
    /// The GitHub token was verified (or rejected).
    GithubAccount { profile_id: String, token: Option<String>, result: Result<github::Account, String> },
    /// The update check finished; `manual`: the user asked for it (the result is always reported).
    UpdateChecked { manual: bool, result: Result<Option<update::Available>, String> },
    /// The installation finished on macOS (on Windows the process has already exited once the installer starts).
    UpdateProgress(update::Progress),
    UpdateInstalled(Result<(), String>),
}

/// A clone in progress. Its window stays on top until it ends; `url` and `parent` go back into the form if it fails.
struct Cloning {
    run: Arc<gc_git::CloneRun>,
    url: String,
    parent: String,
    dest: PathBuf,
}

pub struct GcApp {
    config: Config,
    tabs: Vec<RepoTab>,
    active: usize,
    next_id: u64,
    tx: Sender<Msg>,
    rx: Receiver<Msg>,
    dialog: Option<(u64, Dialog)>,
    cloning: Option<Cloning>,
    status: Option<(String, bool)>,
    /// A warning about something the app did by itself; shown when there is no other notification.
    notice: Option<String>,
    /// Text of the notification on screen and when it was first seen (success notifications close by themselves).
    status_seen: Option<(String, f64)>,
    tokens: HashMap<String, bool>,
    exe: PathBuf,
    was_focused: bool,
    /// Whether the "New Tab" (start page) tab is open / in front.
    start_open: bool,
    start_active: bool,
    start_search: String,
    start_focus: bool,
    avatars: Avatars,
    /// When open, the settings screen is drawn in place of the tab's content.
    settings: Option<SettingsPage>,
    /// A clone that needs an account first: its address and folder come back after the settings.
    clone_waiting: Option<CloneWaiting>,
    /// The very first start: ask for the language and theme before anything else.
    welcome: bool,
    /// The latest scan results of the workspace folders, and the ones being scanned.
    ws_repos: HashMap<PathBuf, Vec<RepoInfo>>,
    ws_scanning: HashSet<PathBuf>,
    update: UpdateState,
    /// UI preferences changed during a drag and not written to disk yet.
    ui_unsaved: bool,
}

struct CloneWaiting {
    /// The service it needs; `None` if any will do.
    host: Option<Host>,
    url: String,
    parent: String,
}

impl Drop for GcApp {
    /// Closing the app ends a clone too; otherwise git would go on without a window that shows or stops it.
    fn drop(&mut self) {
        if let Some(c) = &self.cloning {
            c.run.cancel_and_wait(std::time::Duration::from_secs(10));
        }
    }
}

/// State of the automatic update (shown at the bottom right).
enum UpdateState {
    None,
    Checking,
    Available(update::Available),
    Installing(update::Progress),
    /// macOS: the new bundle is in place, waiting for a restart.
    Restart,
}

impl GcApp {
    pub fn new(cc: &eframe::CreationContext<'_>) -> Self {
        theme::apply(&cc.egui_ctx);
        egui_extras::install_image_loaders(&cc.egui_ctx);
        let (tx, rx) = channel();
        // Warnings that come up while reading the settings file should be in the system language; after that, switch to
        // the language the user chose. The first start is in English until the user picks one.
        let welcome = Config::is_first_start();
        i18n::set(if welcome { Lang::En } else { Lang::system() });
        let (mut config, warning) = Config::load();
        if welcome {
            crate::welcome::defaults(&mut config);
        }
        i18n::set(config.language.unwrap_or_else(Lang::system));
        let mut app = Self {
            config,
            tabs: Vec::new(),
            active: 0,
            next_id: 0,
            tx,
            rx,
            dialog: None,
            cloning: None,
            status: None,
            notice: None,
            status_seen: None,
            tokens: HashMap::new(),
            exe: system::helper_exe(),
            was_focused: true,
            start_open: false,
            start_active: false,
            start_search: String::new(),
            start_focus: true,
            avatars: Avatars::new(),
            settings: None,
            clone_waiting: None,
            welcome,
            ws_repos: HashMap::new(),
            ws_scanning: HashSet::new(),
            update: UpdateState::None,
            ui_unsaved: false,
        };
        app.open_profile_tabs();
        if update::enabled() {
            app.check_updates(&cc.egui_ctx, false);
        }
        if let Some(w) = warning {
            app.status = Some((w, true));
        }
        let drawing = graphics::running();
        if drawing.fallback.is_some() {
            app.config.graphics.hardware = false;
            app.save_config();
        } else if app.config.graphics.card.is_some() && drawing.choice.hardware && app.config.graphics != drawing.choice {
            // The chosen card is known by something else now, such as another slot.
            app.config.graphics = drawing.choice;
            app.save_config();
        }
        app.notice = drawing.fallback.map(|why| why.message());
        if let Some(name) = app.config.theme.clone() {
            match theme::load(&name) {
                Ok(p) => theme::set(&cc.egui_ctx, p),
                Err(e) => app.status = Some((tf!("Couldn't load the '{name}' theme: {e}", name, e), true)),
            }
        }
        app
    }

    /// This repository changed while another tab was in front.
    #[cfg(test)]
    pub fn changed_behind(&self, name: &str) -> bool {
        self.tabs.iter().any(|t| t.name() == name && t.stale)
    }

    #[cfg(test)]
    pub fn set_classic(&mut self, classic: bool) {
        self.config.ui.classic_graph = classic;
    }

    /// Summaries of the commits that stay bright while an author is picked out.
    #[cfg(test)]
    pub fn bright(&self) -> Vec<&str> {
        let t = &self.tabs[self.active];
        t.snap.iter().flat_map(|s| &s.commits).filter(|c| !t.authors.fades(c)).map(|c| c.summary.as_str()).collect()
    }

    /// Nothing is running in the background that would still change the screen.
    #[cfg(test)]
    pub fn idle(&self) -> bool {
        let sending = matches!(&self.dialog, Some((_, Dialog::CreatePr { sending: true, .. })))
            || matches!(&self.dialog, Some((_, Dialog::Clone { pick, .. })) if pick.loading())
            || self.cloning.is_some();
        let settings = self.settings.as_ref().is_some_and(SettingsPage::waiting);
        let tab = self.tabs.get(self.active).filter(|_| !self.start_active);
        !sending && !settings && self.ws_scanning.is_empty() && tab.is_none_or(|t| {
            let details = t.multi.is_empty() && t.compare.is_none() && t.details.is_none() && t.selected.is_some_and(|id| !id.is_zero());
            let comparing = t.compare.as_ref().is_some_and(|c| c.running.is_some());
            let searching = t.search.as_ref().is_some_and(CommitSearch::running);
            t.busy.is_none() && !comparing && !searching && !t.loading && (t.snap.is_some() || t.error.is_some()) && !details && t.diff.as_ref().is_none_or(|d| !d.loading)
        })
    }

    /// The notification on screen, and whether it is an error.
    #[cfg(test)]
    pub fn status(&self) -> Option<&(String, bool)> {
        self.status.as_ref()
    }

    #[cfg(test)]
    pub fn config(&self) -> &Config {
        &self.config
    }

    // ---- tabs and profiles ------------------------------------------------------

    fn open_profile_tabs(&mut self) {
        self.tabs.clear();
        let p = self.config.profile().clone();
        for path in p.open_repos {
            self.add_tab(path);
        }
        self.active = p.active_tab.min(self.tabs.len().saturating_sub(1));
    }

    fn add_tab(&mut self, path: PathBuf) -> usize {
        self.next_id += 1;
        self.tabs.push(RepoTab {
            id: self.next_id,
            path,
            snap: None,
            error: None,
            loading: false,
            reload_pending: false,
            limit: INITIAL_COMMITS,
            focused_refs: Vec::new(),
            busy: None,
            overlay: None,
            selected: None,
            details: None,
            multi: Vec::new(),
            multi_changes: None,
            compare: None,
            diff: None,
            conflict: None,
            scroll_to: None,
            keep_in_view: None,
            merge_parent: None,
            authors: Default::default(),
            search: None,
            watcher: None,
            stale: false,
            before: None,
            undo: Vec::new(),
            redo: Vec::new(),
            prs: Arc::default(),
            prs_error: None,
            pr_generation: 0,
            last_fetch: None,
            remote_status: RemoteStatus::default(),
            network: Arc::default(),
            question: None,
            rebase_key: None,
            behind: None,
            behind_known: false,
            ui: TabUi::default(),
        });
        let i = self.tabs.len() - 1;
        self.restore_tab_ui(i);
        i
    }

    /// Applies the saved section/folder state and the Tree/Path choice to the tab.
    fn restore_tab_ui(&mut self, i: usize) {
        let ui = &self.config.ui;
        let key = self.tabs[i].path.to_string_lossy().into_owned();
        let folders = ui.collapsed_folders.get(&key).into_iter().flatten();
        let t = &mut self.tabs[i].ui;
        t.collapsed = ui.collapsed_sections.iter().chain(folders).cloned().collect();
        t.path_view = ui.path_view;
        t.section_user_h = saved_heights(ui);
        t.section_order = ui.section_order.clone();
    }

    /// Writes the active tab's open/closed state and view choices to the persistent preferences; sections and
    /// Tree/Path are shared by all repositories, so they are applied to the other tabs too. Saves if anything
    /// changed.
    /// `dragging`: while the mouse button is down (dragging a separator) the change stays in memory and is saved once
    /// on release.
    fn sync_ui_state(&mut self, dragging: bool) {
        if !dragging && std::mem::take(&mut self.ui_unsaved) {
            self.save_config();
        }
        let mut next = self.config.ui.clone();
        if let Some(t) = self.tabs.get_mut(self.active) {
            let mut sections: Vec<String> = t.ui.collapsed.iter().filter(|k| UiState::is_section(k)).cloned().collect();
            let mut folders: Vec<String> = t.ui.collapsed.iter().filter(|k| UiState::is_folder(k)).cloned().collect();
            sections.sort();
            folders.sort();
            next.collapsed_sections = sections;
            let key = t.path.to_string_lossy().into_owned();
            if folders.is_empty() {
                next.collapsed_folders.remove(&key);
            } else {
                next.collapsed_folders.insert(key, folders);
            }
            next.path_view = t.ui.path_view;
            next.section_heights = std::array::from_fn(|i| t.ui.section_user_h[i].unwrap_or(0.0));
            next.more_section_heights = std::array::from_fn(|i| t.ui.section_user_h[i + 4].unwrap_or(0.0));
            next.section_order = t.ui.section_order.clone();
            // Only when the user chooses: an old diff left open in another tab must not overwrite the preference.
            if let Some(dv) = &mut t.diff
                && std::mem::take(&mut dv.view_changed)
            {
                (next.diff_full_file, next.diff_split, next.diff_ignore_ws) = (dv.full_file, dv.split_view, dv.ignore_ws);
            }
        }
        if next == self.config.ui {
            return;
        }
        let sections_changed = next.collapsed_sections != self.config.ui.collapsed_sections;
        self.config.ui = next;
        for (n, t) in self.tabs.iter_mut().enumerate() {
            if n != self.active {
                t.ui.path_view = self.config.ui.path_view;
                t.ui.section_user_h = saved_heights(&self.config.ui);
                t.ui.section_order = self.config.ui.section_order.clone();
                if sections_changed {
                    t.ui.collapsed.retain(|k| !UiState::is_section(k));
                    t.ui.collapsed.extend(self.config.ui.collapsed_sections.iter().cloned());
                }
            }
        }
        if dragging {
            self.ui_unsaved = true;
        } else {
            self.save_config();
        }
    }

    fn save_tabs(&mut self) {
        let repos = self.tabs.iter().map(RepoTab::workdir).collect();
        let p = self.config.profile_mut();
        p.open_repos = repos;
        p.active_tab = self.active;
        if let Err(e) = self.config.save() {
            self.status = Some((tf!("Couldn't save the settings: {e}", e), true));
        }
    }

    fn open_repo_dialog(&mut self, ctx: &egui::Context) {
        if let Some(dir) = system::pick_folder(tr("Choose a repo folder")) {
            self.open_repo(ctx, dir);
        }
    }

    /// Switches to the repository's tab if it is already open, otherwise opens a new one; adds it to "Recent".
    fn open_repo(&mut self, ctx: &egui::Context, dir: PathBuf) {
        match self.tabs.iter().position(|t| t.workdir() == dir) {
            Some(i) => self.active = i,
            None => {
                self.active = self.add_tab(dir.clone());
                self.reload(ctx, self.active);
            }
        }
        self.config.profile_mut().remember(dir);
        (self.start_open, self.start_active) = (false, false);
        self.save_tabs();
    }

    fn start_gitkraken_import(&mut self) {
        let Some(dir) = gk_import::data_dir() else {
            self.status = Some((tr("GitKraken data not found").into(), true));
            return;
        };
        match gk_import::load(&dir) {
            Ok(list) => {
                let items = list
                    .into_iter()
                    .map(|gk| {
                        let target = gk_import::guess_target(&gk.name, &self.config.profiles).map_or(ImportTarget::Skip, ImportTarget::Existing);
                        (gk, target)
                    })
                    .collect();
                self.dialog = Some((0, Dialog::ImportGitKraken(items)));
            }
            Err(e) => self.status = Some((e, true)),
        }
    }

    fn finish_gitkraken_import(&mut self, ctx: &egui::Context, items: Vec<(GkProfile, ImportTarget)>) {
        if items.iter().all(|(_, target)| *target == ImportTarget::Skip) {
            return;
        }
        if let Some(i) = self.unsaved_conflict() {
            return self.ask_about_conflict(ctx, i, Action::FinishImport(items));
        }
        self.keep_drafts();
        let mut names = Vec::new();
        for (gk, target) in items {
            let i = match target {
                ImportTarget::Skip => continue,
                ImportTarget::Existing(i) => i,
                ImportTarget::New => {
                    let id = self.config.new_profile_id();
                    self.config.profiles.push(Profile { id, name: gk.name.clone(), ..Default::default() });
                    self.config.profiles.len() - 1
                }
            };
            gk_import::apply(&gk, &mut self.config.profiles[i]);
            names.push(self.config.profiles[i].name.clone());
        }
        (self.start_open, self.start_active) = (false, false);
        self.open_profile_tabs();
        match self.config.save() {
            Ok(()) => self.status = Some((tf!("Imported from GitKraken: {names}", names = names.join(", ")), false)),
            Err(e) => self.status = Some((tf!("Couldn't save the settings: {e}", e), true)),
        }
    }

    fn start_action(&mut self, ctx: &egui::Context, action: StartAction) {
        match action {
            StartAction::Open(dir) => self.open_repo(ctx, dir),
            StartAction::Browse => self.open_repo_dialog(ctx),
            StartAction::Clone => {
                // Default destination: the folder that holds the most recently opened repository.
                let parent = self.config.profile().recent_repos.first().and_then(|p| p.parent().map(Path::to_path_buf));
                let parent = parent.or_else(system::home_dir).unwrap_or_default();
                let parent = parent.to_string_lossy().into_owned();
                self.dialog = Some((0, Dialog::Clone { url: String::new(), parent, pick: ClonePicker::default() }));
            }
            StartAction::Create => {
                let Some(dir) = system::pick_folder(tr("New repo folder")) else { return };
                let env = self.git_env();
                self.spawn(ctx, move || {
                    let result = gc_git::init_repo(&dir, &env).map(|_| ()).map_err(|e| e.message);
                    Msg::RepoReady { path: dir, result }
                });
            }
            StartAction::ImportGitKraken => self.start_gitkraken_import(),
            StartAction::Forget(dir) => {
                self.config.profile_mut().recent_repos.retain(|p| *p != dir);
                self.save_tabs();
            }
            StartAction::NewWorkspace => {
                let Some(dir) = system::pick_folder(tr("Choose a workspace folder")) else { return };
                let name = dir.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
                let folder = dir.to_string_lossy().into_owned();
                self.dialog = Some((0, Dialog::Workspace { edit: None, name, folder, all_profiles: false }));
            }
            StartAction::EditWorkspace(i) => {
                let Some(w) = self.config.workspaces.get(i) else { return };
                let (name, folder, all_profiles) = (w.name.clone(), w.folder.to_string_lossy().into_owned(), w.profile.is_none());
                self.dialog = Some((0, Dialog::Workspace { edit: Some(i), name, folder, all_profiles }));
            }
            StartAction::RemoveWorkspace(i) => {
                if i < self.config.workspaces.len() {
                    let w = self.config.workspaces.remove(i);
                    self.status = Some((tf!("Removed the '{name}' workspace (the folder wasn't touched)", name = w.name), false));
                    self.save_config();
                }
            }
            StartAction::ToggleWorkspace(i) => {
                if let Some(w) = self.config.workspaces.get_mut(i) {
                    w.collapsed = !w.collapsed;
                    self.save_config();
                }
            }
            StartAction::RescanWorkspace(i) => {
                if let Some(folder) = self.config.workspaces.get(i).map(|w| w.folder.clone()) {
                    self.scan_folder(ctx, folder);
                }
            }
            StartAction::RevealFolder(dir) => self.open_external(&dir.to_string_lossy()),
        }
    }

    fn save_config(&mut self) {
        if let Err(e) = self.config.save() {
            self.status = Some((tf!("Couldn't save the settings: {e}", e), true));
        }
    }

    /// Opens a URL, file or folder in its default application.
    fn open_external(&mut self, target: &str) {
        if let Err(e) = system::open(target) {
            self.status = Some((tf!("Couldn't open {path}: {e}", path = target, e), true));
        }
    }

    fn visible_workspaces(&self) -> impl Iterator<Item = (usize, &Workspace)> {
        let id = self.config.profile().id.clone();
        self.config.workspaces.iter().enumerate().filter(move |(_, w)| w.visible_in(&id))
    }

    fn scan_folder(&mut self, ctx: &egui::Context, folder: PathBuf) {
        if self.ws_scanning.insert(folder.clone()) {
            self.spawn(ctx, move || Msg::Scanned { repos: workspace::scan(&folder), folder });
        }
    }

    /// Scans the visible workspaces: all of them if `all` (to update their branches), otherwise only those never
    /// scanned.
    fn scan_workspaces(&mut self, ctx: &egui::Context, all: bool) {
        let folders: Vec<PathBuf> = self
            .visible_workspaces()
            .map(|(_, w)| w.folder.clone())
            .filter(|f| all || !self.ws_repos.contains_key(f))
            .collect();
        for f in folders {
            self.scan_folder(ctx, f);
        }
    }

    // ---- settings --------------------------------------------------------------------

    fn open_settings(&mut self, section: Section) {
        self.settings = Some(SettingsPage::new(self.config.active, section));
    }

    /// Sends the user to Integrations, because this clone needs an account.
    fn sign_in_to_clone(&mut self, waiting: CloneWaiting) {
        self.open_settings(Section::Integrations);
        if let Some(page) = &mut self.settings {
            page.reason = Some(match waiting.host {
                Some(host) => tf!("To clone this repo, connect your {host} account first. You then return to the clone window.", host = host.label()),
                None => tr("To choose a repo from a list, connect a GitHub or Bitbucket account. You then return to the clone window.").into(),
            });
        }
        self.clone_waiting = Some(waiting);
    }

    /// Back to the clone the settings were opened for.
    fn resume_clone(&mut self) {
        if let Some(CloneWaiting { url, parent, .. }) = self.clone_waiting.take() {
            self.settings = None;
            self.dialog = Some((0, Dialog::Clone { url, parent, pick: ClonePicker::default() }));
        }
    }

    fn connected(&mut self, host: Host) {
        if self.clone_waiting.as_ref().is_some_and(|w| w.host.is_none_or(|h| h == host)) {
            self.resume_clone();
        }
    }

    /// Ends the running clone the way git would when it lacks credentials; the real one needs the network.
    #[cfg(test)]
    pub fn refuse_clone(&mut self) {
        let Some((_, Dialog::Clone { url, parent, .. })) = self.dialog.take() else { panic!("the clone window isn't open") };
        self.cloning = Some(Cloning { run: Arc::default(), url, parent, dest: PathBuf::new() });
        let error = "fatal: could not read Username for 'https://github.com': terminal prompts disabled";
        let _ = self.tx.send(Msg::Cloned(Err(error.into())));
    }

    fn settings_action(&mut self, ctx: &egui::Context, action: SettingsAction) {
        match action {
            SettingsAction::Exit => {
                self.settings = None;
                self.resume_clone();
            }
            SettingsAction::Changed => self.save_config(),
            SettingsAction::OpenUrl(url) => self.open_external(&url),
            SettingsAction::Browser { host, id, session } => {
                self.spawn(ctx, move || Msg::OAuth { result: oauth::login(host, &session), id, session });
            }
            SettingsAction::ConnectBitbucket { id, email, token } => {
                self.spawn(ctx, move || Msg::BitbucketAccount { result: bitbucket::account(&email, &token), id, email, token });
            }
            SettingsAction::DisconnectBitbucket(id) => {
                if let Some(page) = &mut self.settings { page.clear_credentials(); }
                self.set_bitbucket(ctx, &id, String::new(), String::new(), "");
            }
            SettingsAction::Connect { profile_id, token } => {
                self.spawn(ctx, move || {
                    let result = match token.as_deref() {
                        Some(value) => github::account(value),
                        None => oauth::access(Host::GitHub, &profile_id).and_then(|value| {
                            github::account(value.as_deref().ok_or(tr("This profile has no saved token"))?)
                        }),
                    };
                    Msg::GithubAccount { result, profile_id, token }
                });
            }
            SettingsAction::Disconnect(id) => {
                if let Some(page) = &mut self.settings { page.clear_credentials(); }
                if let Err(e) = oauth::save(Host::GitHub, &id, "") {
                    self.status = Some((tf!("Couldn't delete the token: {e}", e), true));
                    return;
                }
                self.tokens.remove(&id);
                if let Some(p) = self.config.profiles.iter_mut().find(|p| p.id == id) {
                    (p.github_user, p.github_name, p.github_avatar) = Default::default();
                    p.github_emails.clear();
                    p.github_oauth = false;
                }
                self.save_config();
            }
            SettingsAction::AddProfile => {
                let id = self.config.new_profile_id();
                self.config.profiles.push(Profile { id, name: tr("New profile").into(), ..Default::default() });
                if let Some(page) = &mut self.settings {
                    page.clear_credentials();
                    (page.profile, page.section) = (self.config.profiles.len() - 1, Section::Profile);
                }
                self.save_config();
            }
            SettingsAction::DeleteProfile(i) => {
                if i == self.config.active || self.config.profiles.len() < 2 {
                    return;
                }
                if self.config.profiles[i].has_bitbucket()
                    && let Err(e) = oauth::save(Host::Bitbucket, &self.config.profiles[i].id, "")
                {
                    self.status = Some((tf!("Couldn't delete the token: {e}", e), true));
                    return;
                }
                if let Err(e) = oauth::save(Host::GitHub, &self.config.profiles[i].id, "") {
                    self.status = Some((tf!("Couldn't delete the token: {e}", e), true));
                    return;
                }
                let p = self.config.profiles.remove(i);
                self.tokens.remove(&p.id);
                self.config.workspaces.retain(|w| w.profile.as_deref() != Some(p.id.as_str()));
                if self.config.active > i {
                    self.config.active -= 1;
                }
                if let Some(page) = &mut self.settings {
                    page.clear_credentials();
                    page.profile = self.config.active;
                }
                self.status = Some((tf!("Deleted the '{name}' profile", name = p.name), false));
                self.save_config();
            }
            SettingsAction::Activate(i) => self.switch_profile(ctx, i),
            SettingsAction::CheckUpdates => self.check_updates(ctx, true),
            SettingsAction::Restart => self.restart(ctx),
            SettingsAction::Failed(msg) => self.status = Some((msg, true)),
            SettingsAction::OpenThemesFolder => {
                if let Some(dir) = theme::themes_dir() {
                    match std::fs::create_dir_all(&dir) {
                        Ok(()) => self.open_external(&dir.to_string_lossy()),
                        Err(e) => self.status = Some((tf!("Couldn't create the themes folder: {e}", e = e.to_string()), true)),
                    }
                }
            }
        }
    }

    fn set_bitbucket(&mut self, ctx: &egui::Context, id: &str, email: String, name: String, token: &str) {
        let Some(p) = self.config.profiles.iter_mut().find(|p| p.id == id) else { return };
        if let Err(e) = oauth::save(Host::Bitbucket, id, token) {
            self.status = Some((format!("Bitbucket · {e}"), true));
            return;
        }
        p.bitbucket_email = email;
        p.bitbucket_name = name;
        self.save_config();
        if !token.is_empty() {
            self.connected(Host::Bitbucket);
        }
        if self.config.profile().id == id {
            for i in 0..self.tabs.len() {
                if matches!(self.tabs[i].snap.as_deref().and_then(hosting::repository), Some((Host::Bitbucket, ..))) {
                    self.tabs[i].prs = Arc::default();
                    self.load_prs(ctx, i);
                }
            }
        }
    }

    fn github_connected(&mut self, ctx: &egui::Context, profile_id: String, token: Option<String>, result: Result<github::Account, String>) {
        if let Some(page) = &mut self.settings {
            page.connecting = false;
        }
        let acc = match result {
            Ok(a) => a,
            Err(e) => {
                self.status = Some((format!("{}\n{}", tr("Couldn't connect to GitHub"), tr(&e)), true));
                return;
            }
        };
        if let Some(token) = token.as_deref()
            && let Err(e) = oauth::save(Host::GitHub, &profile_id, token) {
            self.status = Some((tf!("Couldn't save the token: {e}", e), true));
            return;
        }
        self.tokens.insert(profile_id.clone(), true);
        let Some(p) = self.config.profiles.iter_mut().find(|p| p.id == profile_id) else { return };
        if let Some(value) = token { p.github_oauth = value.starts_with(oauth::PREFIX); }
        // If the identity is empty, fill it from the account; leave a filled one alone (the user may have chosen a
        // different email on purpose).
        if p.git_name.trim().is_empty() {
            p.git_name = acc.name.clone();
        }
        if p.git_email.trim().is_empty()
            && let Some(e) = acc.emails.first()
        {
            p.git_email = e.clone();
        }
        (p.github_user, p.github_name, p.github_avatar, p.github_emails) = (acc.login.clone(), acc.name, acc.avatar_url, acc.emails);
        let profile_name = p.name.clone();
        if let Some(page) = &mut self.settings {
            page.token.clear();
        }
        self.status = Some((tf!("GitHub connected: @{login} → {profile}", login = acc.login, profile = profile_name), false));
        self.save_config();
        self.connected(Host::GitHub);
        // For the active profile, reload the PR lists with the new token.
        if self.config.profile().id == profile_id {
            for i in 0..self.tabs.len() {
                self.load_prs(ctx, i);
            }
        }
    }

    fn close_tab(&mut self, ctx: &egui::Context, i: usize) {
        if self.tabs[i].conflict.as_ref().is_some_and(ConflictView::unsaved) {
            return self.ask_about_conflict(ctx, i, Action::CloseTab);
        }
        self.keep_drafts();
        let t = self.tabs.remove(i);
        if t.snap.as_ref().is_some_and(|s| Draft::of(&t.ui, s.head_id).is_some()) {
            self.status = Some((tr("Your commit message is kept; it comes back when you open this repo again.").into(), false));
        }
        if self.active >= i && self.active > 0 {
            self.active -= 1;
        }
        self.refresh_stale(ctx);
        self.save_tabs();
    }

    /// The tab in front was just brought there: refreshes it if its repository changed in the meantime.
    fn refresh_stale(&mut self, ctx: &egui::Context) {
        if !self.start_active && self.tabs.get(self.active).is_some_and(|t| t.stale) {
            self.reload(ctx, self.active);
        }
    }

    /// A removed worktree: close its tab and drop it from "Recent".
    fn forget_folder(&mut self, path: &Path) {
        self.config.profile_mut().recent_repos.retain(|p| p != path);
        let active = self.tabs.get(self.active).map(|t| t.id);
        self.tabs.retain(|t| t.workdir() != path);
        // As paths: the same folder can be written with other slashes on Windows.
        self.config.drafts.retain(|dir, _| Path::new(dir) != path);
        self.active = active.and_then(|id| self.tab_index(id)).unwrap_or(0);
        self.save_tabs();
    }

    fn switch_profile(&mut self, ctx: &egui::Context, i: usize) {
        if i == self.config.active {
            return;
        }
        if let Some(tab) = self.unsaved_conflict() {
            return self.ask_about_conflict(ctx, tab, Action::SwitchProfile(i));
        }
        self.keep_drafts();
        self.save_tabs();
        self.config.active = i;
        self.dialog = None;
        self.open_profile_tabs();
        self.save_tabs();
    }

    /// A tab with a conflict resolution that would be lost with it.
    fn unsaved_conflict(&self) -> Option<usize> {
        self.tabs.iter().position(|t| t.conflict.as_ref().is_some_and(ConflictView::unsaved))
    }

    /// Shows the tab's unsaved conflict and asks before `next`, which would lose it.
    fn ask_about_conflict(&mut self, ctx: &egui::Context, i: usize, next: Action) {
        let Some(path) = self.tabs[i].conflict.as_ref().map(|c| c.path.clone()) else { return };
        (self.settings, self.start_active, self.active) = (None, false, i);
        self.refresh_stale(ctx);
        self.dialog = Some((self.tabs[i].id, Dialog::LeaveConflict { path, next: Some(Box::new(next)) }));
    }

    /// Saves the commit messages being written in the open tabs.
    fn keep_drafts(&mut self) {
        let mut drafts = self.config.drafts.clone();
        // A repository that isn't loaded yet still has its message only here.
        let loaded = || self.tabs.iter().filter_map(|t| Some((t, t.snap.as_deref()?)));
        let key = |s: &RepoSnapshot| s.workdir.to_string_lossy().into_owned();
        for (_, s) in loaded() {
            drafts.remove(&key(s));
        }
        drafts.extend(loaded().filter_map(|(t, s)| Some((key(s), Draft::of(&t.ui, s.head_id)?))));
        if drafts != self.config.drafts {
            self.config.drafts = drafts;
            self.save_config();
        }
    }

    fn has_token(&mut self, id: &str) -> bool {
        *self.tokens.entry(id.to_owned()).or_insert_with(|| profile::token_get(id).is_some())
    }

    fn git_env(&mut self) -> GitEnv {
        let connected = self.has_token(&self.config.profile().id.clone());
        let p = self.config.profile();
        let set = |s: &str| (!s.trim().is_empty()).then(|| s.trim().to_owned());
        GitEnv {
            identity: set(&p.git_name).zip(set(&p.git_email)),
            https: connected.then(|| (set(&p.github_user).unwrap_or_else(|| "x-access-token".into()), p.id.clone())),
            bitbucket_profile: p.has_bitbucket().then(|| p.id.clone()),
            ssh_key: set(&p.ssh_key).map(PathBuf::from),
            helper_exe: self.exe.clone(),
            background: false,
        }
    }

    // ---- background jobs ------------------------------------------------------------

    fn spawn(&self, ctx: &egui::Context, job: impl FnOnce() -> Msg + Send + 'static) {
        let (tx, ctx) = (self.tx.clone(), ctx.clone());
        std::thread::spawn(move || {
            let _ = tx.send(job());
            ctx.request_repaint();
        });
    }

    fn tab_index(&self, id: u64) -> Option<usize> {
        self.tabs.iter().position(|t| t.id == id)
    }

    fn reload(&mut self, ctx: &egui::Context, i: usize) {
        let t = &mut self.tabs[i];
        if t.loading {
            t.reload_pending = true;
            return;
        }
        t.loading = true;
        t.stale = false;
        let (tab, path, limit, focused_refs) = (t.id, t.workdir(), t.limit, t.focused_refs.clone());
        self.spawn(ctx, move || Msg::Loaded { tab, result: gc_git::load_focused(&path, limit, &focused_refs).map(Arc::new).map_err(|e| e.message().to_owned()) });
    }

    fn load_details(&self, ctx: &egui::Context, i: usize, id: Oid) {
        let (tab, path) = (self.tabs[i].id, self.tabs[i].workdir());
        self.spawn(ctx, move || Msg::Details {
            tab,
            id,
            result: gc_git::commit_details(&path, id).map_err(|e| e.message().to_owned()),
        });
    }

    fn load_compare(&mut self, ctx: &egui::Context, i: usize) {
        let run = self.next_id;
        let t = &mut self.tabs[i];
        let (tab, path) = (t.id, t.workdir());
        let Some(c) = &mut t.compare else { return };
        if c.running.is_some() {
            c.again = true;
            return;
        }
        (c.running, c.again) = (Some(run), false);
        let ids = c.ids;
        self.next_id += 1;
        self.spawn(ctx, move || Msg::Compared { tab, run, ids, result: compare::load(&path, ids) });
    }

    fn load_diff(&self, ctx: &egui::Context, i: usize) {
        let t = &self.tabs[i];
        let Some(dv) = &t.diff else { return };
        let key = (dv.source, dv.path.clone(), dv.full_file, dv.ignore_ws);
        let (tab, path) = (t.id, t.workdir());
        let textures = ctx.clone();
        self.spawn(ctx, move || {
            let diff = if key.3 { gc_git::file_diff_ignoring_whitespace } else { gc_git::file_diff };
            let result = diff(&path, key.0, &key.1, key.2)
                .map(|mut fd| {
                    let mut hl = crate::highlight::highlight(&fd, &key.1);
                    hl.images = crate::image_diff::load(&textures, fd.old.take(), fd.new.take());
                    (fd, hl)
                })
                .map_err(|e| e.message().to_owned());
            Msg::Diff { tab, key, result }
        });
    }

    /// Starts `op`, after looking whether the user should know something first (see `gc_git::check_op`).
    fn request_op(&mut self, ctx: &egui::Context, i: usize, op: Op, confirmed: Option<gc_git::Check>) {
        if self.tabs[i].busy.is_some() || !gc_git::needs_check(&op) {
            return self.start_op(ctx, i, op);
        }
        let me = rebase_guard::me(self.config.profile());
        let t = &mut self.tabs[i];
        t.busy = Some(op_label(&op));
        let (tab, path) = (t.id, t.workdir());
        self.spawn(ctx, move || {
            let check = gc_git::check_op(&path, &me, &op);
            Msg::Checked { tab, op, confirmed, check }
        });
    }

    /// Works out in the background whether to suggest a rebase, once per state of the branches.
    fn check_fallen_behind(&mut self, ctx: &egui::Context, i: usize) {
        let me = rebase_guard::me(self.config.profile());
        let t = &mut self.tabs[i];
        let key = t.snap.as_deref().and_then(rebase_guard::state_key);
        if key == t.rebase_key {
            return;
        }
        (t.rebase_key, t.behind_known) = (key, false);
        let Some(key) = key else {
            t.behind = None;
            return;
        };
        let (tab, path) = (t.id, t.workdir());
        self.spawn(ctx, move || Msg::Behind { tab, key, result: gc_git::fallen_behind(&path, &me).map_err(|e| e.message().to_owned()) });
    }

    /// Opens what is waiting for the current tab: a question about an operation at once, a suggestion only
    /// when the user isn't in the middle of something (typing, dragging, a menu, a diff).
    fn open_waiting_dialog(&mut self, ctx: &egui::Context, focused: bool) {
        const QUIET: f32 = 1.0;
        if self.dialog.is_some() {
            return;
        }
        let t = &mut self.tabs[self.active];
        if let Some(question) = t.question.take() {
            self.dialog = Some((t.id, question));
            return;
        }
        let (Some(behind), Some(snap), true) = (&t.behind, &t.snap, t.behind_known) else { return };
        let (repo, today) = (t.path.to_string_lossy().into_owned(), rebase_guard::today());
        if !rebase_guard::should_ask(&self.config.rebase_asked, &repo, behind, &today) {
            return;
        }
        let calm = focused && t.busy.is_none() && t.diff.is_none() && t.conflict.is_none() && !egui::Popup::is_any_open(ctx) && ctx.memory(|m| m.focused().is_none());
        if !calm || ctx.input(|i| i.pointer.any_down()) || !rebase_guard::is_current(snap, &behind.advice) {
            return;
        }
        let quiet_for = ctx.input(|i| i.pointer.time_since_last_click());
        if quiet_for < QUIET {
            ctx.request_repaint_after(std::time::Duration::from_secs_f32(QUIET - quiet_for));
            return;
        }
        // Remembered now and not when it closes, in case the app ends before that.
        rebase_guard::remember(&mut self.config.rebase_asked, &repo, behind, false, &today, snap);
        self.dialog = Some((t.id, Dialog::Behind { behind: behind.clone(), never: false }));
        self.save_config();
    }

    fn start_op(&mut self, ctx: &egui::Context, i: usize, op: Op) {
        if let Some(b) = &self.tabs[i].busy {
            self.status = Some((tf!("Wait for the running operation to finish: {op}", op = b), true));
            return;
        }
        let env = self.git_env();
        let t = &mut self.tabs[i];
        t.busy = Some(op_label(&op));
        t.overlay = overlay_text(&op).map(|s| (s, std::time::Instant::now()));
        let (tab, path) = (t.id, t.workdir());
        t.before = if op.undoable() { gc_git::ref_state(&path) } else { None };
        let network = op.network().then(|| t.network.clone());
        self.spawn(ctx, move || {
            let _lock = network.as_ref().map(|n| n.lock());
            let result = gc_git::run_op(&path, &env, &op);
            Msg::OpDone { tab, op, result }
        });
    }

    /// Fetches the open tab's repo when its interval has passed. A failure (offline, not signed in) is only
    /// noted in the REMOTE section. The file watcher refreshes the view.
    fn auto_fetch(&mut self, ctx: &egui::Context) {
        let every = std::time::Duration::from_secs(60 * u64::from(self.config.auto_fetch_minutes));
        let Some(t) = self.tabs.get_mut(self.active) else { return };
        if every.is_zero() {
            t.remote_status.clear();
        }
        if every.is_zero() || self.start_active || t.busy.is_some() || t.snap.as_deref().is_none_or(|s| s.remotes.is_empty()) {
            return;
        }
        let wait = t.last_fetch.map_or(std::time::Duration::ZERO, |at| every.saturating_sub(at.elapsed()));
        if !wait.is_zero() {
            ctx.request_repaint_after(wait);
            return;
        }
        let env = GitEnv { background: true, ..self.git_env() };
        let t = &mut self.tabs[self.active];
        t.last_fetch = Some(std::time::Instant::now());
        ctx.request_repaint_after(every);
        let (tab, path, network) = (t.id, t.workdir(), t.network.clone());
        let remotes = t.remote_names();
        let (tx, ctx) = (self.tx.clone(), ctx.clone());
        std::thread::spawn(move || {
            // Already talking to the remote: the next round will do.
            if let Ok(_lock) = network.try_lock() {
                let error = gc_git::run_op(&path, &env, &Op::Fetch).err().map(|e| e.message);
                let _ = tx.send(Msg::AutoFetched { tab, remotes, error });
                ctx.request_repaint();
            }
        });
    }

    fn handle_messages(&mut self, ctx: &egui::Context) {
        while let Ok(msg) = self.rx.try_recv() {
            match msg {
                Msg::Loaded { tab, result } => {
                    let Some(i) = self.tab_index(tab) else { continue };
                    let mut details_for = None;
                    let tx = self.tx.clone();
                    let t = &mut self.tabs[i];
                    t.loading = false;
                    let mut refresh_prs = false;
                    let mut compare_moved = false;
                    match result {
                        Ok(s) => {
                            // Stash commits aren't in the graph but can be selected.
                            if t.selected.is_some_and(|id| !s.index_of.contains_key(&id) && !s.stashes.iter().any(|x| x.id == id)) {
                                (t.selected, t.details) = (None, None);
                            }
                            if t.multi.iter().any(|id| !s.index_of.contains_key(id)) {
                                (t.multi, t.multi_changes) = (Vec::new(), None);
                            }
                            if t.selected.is_none() {
                                // Like GitKraken: WIP is selected first if there is one, otherwise HEAD; the right
                                // panel is never empty.
                                t.selected = if s.has_wip() { Some(Oid::ZERO_SHA1) } else { s.head_id };
                                details_for = t.selected.filter(|id| !id.is_zero());
                            }
                            if let Some((row, head)) = t.snap.as_deref().and_then(|old| moved_head(old, &s)) {
                                t.scroll_to = Some(row);
                                // The commit being written (WIP) and an open diff are left alone; those only get
                                // scrolled.
                                let on_wip = t.selected == Some(Oid::ZERO_SHA1) && s.has_wip();
                                if !on_wip && t.compare.is_none() && t.diff.is_none() && t.conflict.is_none() {
                                    (t.multi, t.multi_changes) = (Vec::new(), None);
                                    if t.selected != Some(head) {
                                        (t.selected, t.details) = (Some(head), None);
                                        details_for = Some(head);
                                    }
                                }
                            }
                            if t.snap.as_deref().is_some_and(|old| old.focused_refs != s.focused_refs) {
                                t.scroll_to = t.selected.and_then(|id| s.index_of.get(&id).copied());
                            }
                            // A branch in focus that was deleted is dropped (unless a newer choice is waiting to load).
                            if !t.reload_pending {
                                t.focused_refs = s.focused_refs.clone();
                            }
                            // New conflicts (merge, cherry-pick, rebase, stash pop…): show the changes with the conflicted files.
                            if s.conflicts() > 0 && t.snap.as_deref().is_none_or(|old| old.conflicts() == 0) {
                                (t.selected, t.details, t.diff) = (Some(Oid::ZERO_SHA1), None, None);
                                (t.multi, t.multi_changes) = (Vec::new(), None);
                                t.compare = None;
                                t.ui.collapsed.remove("sec:x");
                                t.scroll_to = Some(0);
                                details_for = None;
                            }
                            // Several commits were selected, whose own details aren't loaded, and only this one is left.
                            if t.multi.is_empty() && t.compare.is_none() && t.details.is_none() {
                                details_for = t.selected.filter(|id| !id.is_zero());
                            }
                            if t.watcher.is_none() {
                                let ctx = ctx.clone();
                                let notify = move || {
                                    let _ = tx.send(Msg::Changed { tab });
                                    ctx.request_repaint();
                                };
                                // shortcut: file systems that can't be watched (some network drives) are refreshed
                                // only on focus/F5.
                                t.watcher = gc_git::watch(&s.workdir, &s.git_dir, notify).ok();
                            }
                            refresh_prs = t.snap.as_deref().and_then(hosting::primary) != hosting::primary(&s);
                            if refresh_prs {
                                t.prs = Arc::default();
                                t.prs_error = None;
                            }
                            match t.compare.as_mut().map(|c| c.refresh(&s)) {
                                Some(Some(moved)) => compare_moved = moved,
                                Some(None) => {
                                    t.close_compare();
                                    // Don't cover the error of the operation that led here.
                                    if self.status.as_ref().is_none_or(|(_, error)| !error) {
                                        self.status = Some((tr("The comparison was closed: one of its branches no longer exists").into(), false));
                                    }
                                }
                                None => {}
                            }
                            // Resolved or aborted elsewhere: saving would write over the finished file.
                            if t.conflict.as_ref().is_some_and(|c| !c.unsaved() && !is_conflicted(&s, &c.path)) {
                                t.conflict = None;
                            }
                            if t.snap.is_none()
                                && let Some(draft) = self.config.drafts.get(&*s.workdir.to_string_lossy())
                            {
                                draft.clone().restore(&mut t.ui, s.head_id, &s.head_message);
                            }
                            t.snap = Some(s);
                            // It was only a passing failure: take back the warning about it.
                            if t.error.take().is_some_and(|e| self.status.as_ref().is_some_and(|(why, _)| *why == refresh_failed(&e))) {
                                self.status = None;
                            }
                        }
                        Err(e) => {
                            // The old state stays on screen, so say that it can't be trusted; once, as every
                            // return to the window reloads.
                            if t.snap.is_some() && t.error.as_ref() != Some(&e) {
                                self.status = Some((refresh_failed(&e), true));
                            }
                            t.error = Some(e);
                        }
                    }
                    let working_diff = matches!(t.diff.as_ref().map(|d| d.source), Some(DiffSource::WorkTree | DiffSource::Index | DiffSource::Since(_)));
                    let pending = std::mem::take(&mut t.reload_pending);
                    if working_diff {
                        self.load_diff(ctx, i);
                    }
                    if let Some(id) = details_for {
                        self.load_details(ctx, i, id);
                    }
                    if refresh_prs {
                        self.load_prs(ctx, i);
                    }
                    if compare_moved {
                        self.load_compare(ctx, i);
                    }
                    if pending {
                        self.reload(ctx, i);
                    }
                    self.check_fallen_behind(ctx, i);
                }
                Msg::Behind { tab, key, result } => {
                    let Some(i) = self.tab_index(tab) else { continue };
                    if self.tabs[i].rebase_key == Some(key) {
                        match result {
                            Ok(behind) => (self.tabs[i].behind, self.tabs[i].behind_known) = (behind, true),
                            Err(e) => self.status = Some((format!("{}\n{e}", tr("Couldn't check whether the branch has fallen behind")), true)),
                        }
                    }
                }
                Msg::MergePreview { tab, ids, result } => {
                    if let Some((_, Dialog::MergePreview(d))) = self.dialog.as_mut().filter(|(id, _)| *id == tab) {
                        d.loaded(ids, result);
                    }
                }
                Msg::Checked { tab, op, confirmed, check } => {
                    let Some(i) = self.tab_index(tab) else { continue };
                    self.tabs[i].busy = None;
                    match confirmed {
                        // What the user agreed to must still be the case.
                        Some(confirmed) if confirmed != check => {
                            self.status = Some((tr("The branch changed in the meantime, so nothing was done. Try again.").into(), true));
                        }
                        None if check != gc_git::Check::Clear => self.tabs[i].question = Some(Dialog::CheckedOp { op, check }),
                        _ => self.start_op(ctx, i, op),
                    }
                }
                Msg::MultiChanges { tab, ids, result } => {
                    let Some(i) = self.tab_index(tab) else { continue };
                    match result {
                        Ok(c) if self.tabs[i].multi == ids => self.tabs[i].multi_changes = Some((ids, Arc::new(c))),
                        Ok(_) => {}
                        Err(e) => self.status = Some((e, true)),
                    }
                }
                Msg::Compared { tab, run, ids, result } => {
                    let Some(i) = self.tab_index(tab) else { continue };
                    let t = &mut self.tabs[i];
                    let Some(c) = t.compare.as_mut().filter(|c| c.running == Some(run)) else { continue };
                    c.running = None;
                    let (again, moved) = (c.again, c.ids != ids);
                    match result {
                        // About commits that are no longer compared.
                        _ if moved => {}
                        Ok(data) => {
                            // A diff opened from the previous result would no longer match the file list.
                            let source = compare::source(&data);
                            c.data = Some(Arc::new(data));
                            if t.diff.as_ref().is_some_and(|d| compare::is_source(d.origin().0) && d.origin().0 != source) {
                                t.diff = None;
                            }
                        }
                        Err(e) => {
                            t.close_compare();
                            self.status = Some((e, true));
                        }
                    }
                    if again {
                        self.load_compare(ctx, i);
                    }
                }
                Msg::MergeSides { tab, id, result } => match result {
                    // Not over another tab or a dialog opened in the meantime: the answer would go to the wrong place.
                    _ if self.tab_index(tab) != Some(self.active) || self.start_active || self.dialog.is_some() => {}
                    Ok(sides) => self.dialog = Some((tab, Dialog::RevertMerge(RevertMerge::new(id, sides)))),
                    Err(e) => self.status = Some((tr(&e).into(), true)),
                },
                Msg::PatchRead { tab, result } => match result {
                    // Waits until its tab is on screen and no other dialog is open.
                    Ok(patch) => {
                        if let Some(i) = self.tab_index(tab) {
                            self.tabs[i].question = Some(Dialog::ApplyPatch(Arc::new(patch)));
                        }
                    }
                    Err(e) => self.status = Some((tr_error(&e), true)),
                },
                Msg::AuthorInfo { tab, result } => match result {
                    // Not over another tab or a dialog opened in the meantime: the answer would go to the wrong place.
                    _ if self.tab_index(tab) != Some(self.active) || self.start_active || self.dialog.is_some() => {}
                    Ok(info) => self.dialog = Some((tab, Dialog::ChangeAuthor(ChangeAuthor::new(info)))),
                    Err(e) => self.status = Some((e, true)),
                },
                Msg::MoveInfo { tab, result } => match result {
                    // Not over another tab or a dialog opened in the meantime: the answer would go to the wrong place.
                    _ if self.tab_index(tab) != Some(self.active) || self.start_active || self.dialog.is_some() => {}
                    Ok(info) => self.dialog = Some((tab, Dialog::MoveCommits(MoveCommits::new(info)))),
                    Err(e) => self.status = Some((tr_error(&e.message), true)),
                },
                Msg::UpstreamReset { tab, result } => match result {
                    // Not over another tab or a dialog opened in the meantime: the answer would go to the wrong place.
                    _ if self.tab_index(tab) != Some(self.active) || self.start_active || self.dialog.is_some() => {}
                    Ok(info) => self.dialog = Some((tab, Dialog::UpstreamReset(info))),
                    Err(e) => self.status = Some((tr_error(&e.message), true)),
                },
                Msg::DropInfo { tab, result } => match result {
                    // Not over another tab or a dialog opened in the meantime: the answer would go to the wrong place.
                    _ if self.tab_index(tab) != Some(self.active) || self.start_active || self.dialog.is_some() => {}
                    Ok(info) => self.dialog = Some((tab, Dialog::DropCommits(DropCommits(info)))),
                    Err(e) => self.status = Some((tr_error(&e.message), true)),
                },
                Msg::Details { tab, id, result } => {
                    let Some(i) = self.tab_index(tab) else { continue };
                    match result {
                        Ok(d) if self.tabs[i].selected == Some(id) => self.tabs[i].details = Some(Arc::new(d)),
                        Ok(_) => {}
                        Err(e) => self.status = Some((e, true)),
                    }
                }
                Msg::SquashInfo { tab, name, result } => match result {
                    // Not over another tab or a dialog opened in the meantime: the answer would go to the wrong place.
                    _ if self.tab_index(tab) != Some(self.active) || self.start_active || self.dialog.is_some() => {}
                    Ok(info) => {
                        let me = self.tabs[self.active].snap.as_deref().map(|s| panel::co_author::my_email(self.config.profile(), s)).unwrap_or_default();
                        self.dialog = Some((tab, Dialog::SquashMerge(SquashMerge::new(name, info, &me))));
                    }
                    Err(e) => self.status = Some((tr(&e).into(), true)),
                },
                Msg::Diff { tab, key, result } => {
                    let Some(i) = self.tab_index(tab) else { continue };
                    if let Some(dv) = self.tabs[i].diff.as_mut()
                        && (dv.source, &dv.path, dv.full_file, dv.ignore_ws) == (key.0, &key.1, key.2, key.3)
                    {
                        dv.set_data(result);
                    }
                }
                Msg::OpDone { tab, op, result } => {
                    let Some(i) = self.tab_index(tab) else { continue };
                    self.tabs[i].busy = None;
                    self.tabs[i].overlay = None;
                    let before = self.tabs[i].before.take();
                    let fetched = match &op {
                        Op::Fetch | Op::UpdateBranches => self.tabs[i].remote_names(),
                        Op::FetchRemote(name) => vec![name.clone()],
                        _ => Vec::new(),
                    };
                    let updates = result.as_ref().ok().filter(|_| matches!(op, Op::UpdateBranches)).map(|out| BranchUpdates::parse(out));
                    let partial = updates.as_ref().filter(|u| !u.fetch_error.is_empty()).map(|u| u.fetch_error.join("\n"));
                    let error = result.as_ref().err().map(|e| e.message.as_str()).or(partial.as_deref());
                    self.tabs[i].remote_status.record(&fetched, error, chrono::Utc::now().timestamp());
                    // It stays open while git works, and after a failure, so that the message isn't lost.
                    if matches!(op, Op::SquashMerge { .. }) && result.is_ok() && matches!(&self.dialog, Some((id, Dialog::SquashMerge(_))) if *id == tab) {
                        self.dialog = None;
                    }
                    match result {
                        Ok(_) => {
                            let t = &mut self.tabs[i];
                            // The connection works again, or the address was corrected: check the failed remotes now.
                            if partial.is_none() && t.snap.as_deref().is_some_and(|s| t.remote_status.failing(&s.remotes).is_some()) && (op.network() || matches!(op, Op::EditRemote { .. })) {
                                t.last_fetch = None;
                            }
                            // Their conflicts are gone; a resolution still open could only be saved over the restored file.
                            if stops_operation(&op) {
                                t.conflict = None;
                            }
                            if let Op::Restore { undo, .. } | Op::RestoreRename { undo, .. } = &op {
                                let (from, to) = if *undo { (&mut t.undo, &mut t.redo) } else { (&mut t.redo, &mut t.undo) };
                                to.extend(from.pop());
                            } else {
                                t.remember(&op, before);
                            }
                            match &updates {
                                Some(updates) => (self.status, self.notice) = update_branches::report(updates),
                                None => self.status = Some((tf!("{op} done", op = op_label(&op)), false)),
                            }
                            match &op {
                                // Refresh the left panel, then open the new worktree in its own tab.
                                Op::AddWorktree { path, .. } => {
                                    self.reload(ctx, i);
                                    self.open_repo(ctx, path.clone());
                                    continue;
                                }
                                Op::RemoveWorktree { path, .. } => {
                                    // Closing a tab shifts the indexes.
                                    self.forget_folder(path);
                                    if let Some(i) = self.tab_index(tab) {
                                        self.reload(ctx, i);
                                    }
                                    continue;
                                }
                                _ => {}
                            }
                            if matches!(op.asked(), Op::Commit { .. }) {
                                self.tabs[i].ui.after_commit();
                                self.keep_drafts();
                            }
                            // The refusal had put the new text back into its box.
                            if matches!(&op, Op::WithoutHooks { op, .. } if matches!(**op, Op::RewordHead(_))) {
                                self.tabs[i].ui.edit_msg = None;
                            }
                        }
                        Err(e) => {
                            // The skipped commit is gone, but the next one conflicts; what is open belongs to the old one.
                            if matches!(op, Op::RebaseSkip | Op::SequenceSkip) {
                                self.tabs[i].conflict = None;
                            }
                            if let (true, Op::Push { force: false, set_upstream }) = (e.rejected, &op) {
                                self.dialog = Some((tab, Dialog::ForcePush { set_upstream: set_upstream.clone() }));
                            }
                            let mut why = tr_error(&e.message);
                            let t = &mut self.tabs[i];
                            // A hook that fails after the branch was reset must not take the promised Undo away.
                            if matches!(op, Op::ResetToUpstream { .. }) {
                                t.remember(&op, before);
                            }
                            if e.rejected
                                && matches!(op, Op::Commit { .. } | Op::RewordHead(_) | Op::MergeContinue | Op::SequenceContinue { .. })
                                && let Some(head) = gc_git::head_state(&t.workdir())
                            {
                                // The new text was typed over the old one; it isn't lost, so it can be corrected.
                                if let (Op::RewordHead(message), None, Some(id)) = (&op, &t.ui.edit_msg, head.id) {
                                    let (summary, body) = panel::split_message(message);
                                    t.ui.edit_msg = Some((id, summary.to_owned(), body.to_owned()));
                                }
                                // The dialog shows the rest. A hook can take long: it waits until nothing else is open.
                                t.question = Some(Dialog::HookRejected(HookRejected::new(op.clone(), head, &e.message)));
                                why = why.lines().next().unwrap_or_default().to_owned();
                            }
                            self.status = Some((format!("{}\n{why}", tf!("{op} failed", op = op_label(&op))), true));
                        }
                    }
                    if matches!(op, Op::Fetch | Op::FetchRemote(_) | Op::Pull { .. } | Op::Push { .. } | Op::UpdateBranch(_) | Op::UpdateBranches | Op::PushBranch(_) | Op::PushUpTo { .. } | Op::DeleteRemoteBranch { .. }) {
                        self.load_prs(ctx, i);
                    }
                    self.reload(ctx, i);
                    // A new remote is empty until fetched; a failure there is reported as its own step.
                    if let Op::AddRemote { name, .. } = &op
                        && !self.status.as_ref().is_some_and(|s| s.1)
                    {
                        self.start_op(ctx, i, Op::FetchRemote(name.clone()));
                    }
                }
                Msg::RecentMessages { tab, result } => {
                    if let Some(i) = self.tab_index(tab) {
                        self.tabs[i].ui.reuse.loaded(result);
                    }
                }
                // The dialog may have been closed, or opened for another tab, in the meantime.
                Msg::LostCommits { tab, result } => {
                    if let Some((_, Dialog::LostCommits(d))) = self.dialog.as_mut().filter(|(id, _)| *id == tab) {
                        d.list = Some(result);
                    }
                }
                Msg::ChangesSearched { tab, batch } => {
                    if let Some(search) = self.tab_index(tab).and_then(|i| self.tabs[i].search.as_mut()) {
                        search.add(batch);
                    }
                }
                Msg::LostChanges { tab, tip, result } => {
                    if let Some((_, Dialog::LostCommits(d))) = self.dialog.as_mut().filter(|(id, _)| *id == tab)
                        && d.selected == Some(tip)
                    {
                        d.changes = Some(result);
                    }
                }
                Msg::Containing { tab, id, result } => {
                    if let Some((_, Dialog::Containing(d))) = self.dialog.as_mut().filter(|(t, _)| *t == tab)
                        && d.id == id
                    {
                        d.found = Some(result.map_err(|e| tr_error(&e)));
                    }
                }
                Msg::RebaseList { tab, onto, result } => match result {
                    Ok(list) if list.is_empty() => self.status = Some((tr("No commits to rebase").into(), true)),
                    Ok(list) => {
                        let items = list
                            .into_iter()
                            .map(|(id, summary, message)| TodoItem { action: TodoAction::Pick, id, summary, message })
                            .collect();
                        self.dialog = Some((tab, Dialog::InteractiveRebase { onto, items }));
                    }
                    Err(e) => self.status = Some((e, true)),
                },
                Msg::AutoFetched { tab, remotes, error } => {
                    if let Some(i) = self.tab_index(tab) {
                        self.tabs[i].remote_status.record(&remotes, error.as_deref(), chrono::Utc::now().timestamp());
                    }
                }
                Msg::Changed { tab } => {
                    let Some(i) = self.tab_index(tab) else { continue };
                    if i == self.active && !self.start_active {
                        self.reload(ctx, i);
                    } else {
                        self.tabs[i].stale = true;
                    }
                }
                Msg::UntrackInfo { tab, result } => match result {
                    // Not over another tab or a dialog opened in the meantime: the answer would go to the wrong place.
                    _ if self.tab_index(tab) != Some(self.active) || self.start_active || self.dialog.is_some() => {}
                    Ok(info) => self.dialog = Some((tab, Dialog::Untrack(Untrack::new(info)))),
                    Err(e) => self.status = Some((tr_error(&e.message), true)),
                },
                Msg::RepoReady { path, result } => match result {
                    Ok(()) => self.open_repo(ctx, path),
                    Err(e) => self.status = Some((e, true)),
                },
                Msg::Cloned(result) => {
                    let Some(c) = self.cloning.take() else { continue };
                    match result {
                        Ok(gc_git::CloneEnd::Canceled) => self.status = Some((tr("Clone canceled").into(), false)),
                        // The user no longer wanted it, but a finished repository isn't thrown away.
                        Ok(gc_git::CloneEnd::Done) if c.run.canceled() => {
                            self.status = Some((tf!("The clone had already finished. It is in {path}", path = c.dest.display()), false));
                        }
                        Ok(gc_git::CloneEnd::Done) => self.open_repo(ctx, c.dest),
                        Err(e) => {
                            // Not over a question that came up meanwhile.
                            if !c.run.canceled() && self.dialog.is_none() {
                                if let Some(host) = hosting::sign_in_for(&c.url, &e) {
                                    self.sign_in_to_clone(CloneWaiting { host: Some(host), url: c.url, parent: c.parent });
                                    continue;
                                }
                                self.dialog = Some((0, Dialog::Clone { url: c.url, parent: c.parent, pick: ClonePicker::default() }));
                            }
                            self.status = Some((tr_error(&e), true));
                        }
                    }
                }
                Msg::CloneChoices { session, result } => {
                    if let Some((_, Dialog::Clone { pick, .. })) = &mut self.dialog {
                        pick.receive(&session, result);
                    }
                }
                Msg::History { tab, file, result } => {
                    let Some(i) = self.tab_index(tab) else { continue };
                    if let Some(dv) = self.tabs[i].diff.as_mut().filter(|d| d.origin().1 == file) {
                        match result {
                            Ok(h) => dv.history = Some(h),
                            Err(e) => {
                                self.status = Some((format!("{}\n{e}", tr("Couldn't load the file history")), true));
                                dv.set_failed(diff_view::Mode::History, e);
                            }
                        }
                    }
                }
                Msg::Blame { tab, file, result } => {
                    let Some(i) = self.tab_index(tab) else { continue };
                    if let Some(dv) = self.tabs[i].diff.as_mut().filter(|d| d.origin().1 == file) {
                        match result {
                            Ok(b) => dv.set_blame(b),
                            Err(e) => {
                                self.status = Some((format!("{}\n{e}", tr("Couldn't load blame")), true));
                                dv.set_failed(diff_view::Mode::Blame, e);
                            }
                        }
                    }
                }
                Msg::BlameBefore { tab, commit, path, result } => {
                    let Some(i) = self.tab_index(tab) else { continue };
                    let Some(dv) = self.tabs[i].diff.as_mut() else { continue };
                    // Not if the user has gone elsewhere meanwhile.
                    let Some(step) = dv.end_step(commit, &path) else { continue };
                    match result {
                        Ok(Some((page, line))) => dv.step_back(step, page, line),
                        Ok(None) => self.status = Some((tf!("{path} didn't exist before {sha}", sha = short(commit), path), true)),
                        Err(e) => self.status = Some((format!("{}\n{e}", tr("Couldn't load blame")), true)),
                    }
                }
                Msg::Prs { tab, generation, result } => {
                    let Some(i) = self.tab_index(tab) else { continue };
                    let t = &mut self.tabs[i];
                    if generation != t.pr_generation { continue; }
                    match result {
                        Ok(prs) => (t.prs, t.prs_error) = (Arc::new(prs), None),
                        Err(e) => t.prs_error = Some(e),
                    }
                }
                Msg::Scanned { folder, repos } => {
                    self.ws_scanning.remove(&folder);
                    self.ws_repos.insert(folder, repos);
                }
                Msg::OAuth { id, session, result } => {
                    let Some(page) = &mut self.settings else { continue };
                    if session.strong_count() == 0 || self.config.profiles.get(page.profile).is_none_or(|p| p.id != id) {
                        continue;
                    }
                    page.clear_credentials();
                    if result.is_ok() {
                        ctx.send_viewport_cmd(egui::ViewportCommand::Minimized(false));
                        ctx.send_viewport_cmd(egui::ViewportCommand::Focus);
                    }
                    match result {
                        Ok((oauth::Account::Github(acc), token)) => self.github_connected(ctx, id, Some(token), Ok(acc)),
                        Ok((oauth::Account::Bitbucket(name), token)) => self.set_bitbucket(ctx, &id, String::new(), name, &token),
                        Err(e) => page.oauth_error = Some(e),
                    }
                }
                Msg::BitbucketAccount { id, email, token, result } => {
                    let Some(page) = &mut self.settings else { continue };
                    if !page.bb_connecting || self.config.profiles.get(page.profile).is_none_or(|p| p.id != id) {
                        continue;
                    }
                    page.bb_connecting = false;
                    match result {
                        Ok(name) => self.set_bitbucket(ctx, &id, email, name, &token),
                        Err(e) => page.bb_error = Some(e),
                    }
                }
                Msg::GithubAccount { profile_id, token, result } => {
                    if self.settings.as_ref().is_some_and(|page| page.connecting && self.config.profiles.get(page.profile).is_some_and(|p| p.id == profile_id)) {
                        self.github_connected(ctx, profile_id, token, result);
                    }
                }
                Msg::UpdateChecked { manual, result } => {
                    self.update = match result {
                        Ok(Some(a)) => UpdateState::Available(a),
                        Ok(None) => {
                            if manual {
                                self.status = Some((tf!("You're on the latest version ({version})", version = theme::VERSION), false));
                            }
                            UpdateState::None
                        }
                        Err(e) => {
                            if manual {
                                self.status = Some((format!("{}\n{e}", tr("Couldn't check for updates")), true));
                            }
                            UpdateState::None
                        }
                    };
                }
                Msg::UpdateProgress(progress) => self.update = UpdateState::Installing(progress),
                Msg::UpdateInstalled(result) => match result {
                    Ok(()) => self.update = UpdateState::Restart,
                    Err(e) => {
                        self.update = UpdateState::None;
                        self.status = Some((format!("{}\n{e}", tr("Couldn't install the update")), true));
                    }
                },
                Msg::Pr(result) => match result {
                    Ok(url) => {
                        self.dialog = None;
                        self.status = Some((tf!("Pull request opened: {url}", url), false));
                        self.open_external(&url);
                        if !self.tabs.is_empty() {
                            self.load_prs(ctx, self.active);
                        }
                    }
                    Err(e) => {
                        if let Some((_, Dialog::CreatePr { sending, .. })) = &mut self.dialog {
                            *sending = false;
                        }
                        self.status = Some((e, true));
                    }
                },
            }
        }
    }

    fn apply(&mut self, ctx: &egui::Context, action: Action) {
        let i = self.active;
        let Some(t) = self.tabs.get_mut(i) else { return };
        if let Some(cv) = t.conflict.as_ref().filter(|c| c.unsaved()) {
            // A click on the file that is already open keeps what was done in it.
            if matches!(&action, Action::OpenConflict(path) if *path == cv.path) {
                return;
            }
            if leaves_conflict(&action) {
                self.dialog = Some((t.id, Dialog::LeaveConflict { path: cv.path.clone(), next: Some(Box::new(action)) }));
                return;
            }
        }
        match action {
            Action::Select(id) | Action::Reveal(id) => {
                if let Action::Reveal(_) = action {
                    match t.snap.as_ref().and_then(|s| s.index_of.get(&id)) {
                        Some(&row) => t.scroll_to = Some(row),
                        // A stash isn't in the graph, but its details can be shown.
                        None if t.snap.as_ref().is_some_and(|s| s.stashes.iter().any(|s| s.id == id)) => {}
                        None => {
                            let why = if t.focused_refs.is_empty() { tr("This commit isn't loaded yet (scroll down to load more)") } else { tr("This commit is hidden while a branch is in focus") };
                            self.status = Some((why.into(), true));
                            return;
                        }
                    }
                }
                (t.selected, t.details, t.diff, t.conflict) = (Some(id), None, None, None);
                (t.multi, t.multi_changes) = (Vec::new(), None);
                t.compare = None;
                if !id.is_zero() {
                    self.load_details(ctx, i, id);
                }
            }
            Action::SelectMore { id, range } => {
                let Some(snap) = t.snap.clone() else { return };
                let row = |id: &Oid| snap.index_of.get(id).copied();
                // The WIP row and stashes don't join the selection.
                let mut set: Vec<Oid> = if t.multi.is_empty() { t.selected.filter(|s| !s.is_zero() && row(s).is_some()).into_iter().collect() } else { t.multi.clone() };
                match (range, t.selected.and_then(|s| row(&s)), row(&id)) {
                    (true, Some(a), Some(b)) => {
                        set = snap.commits[a.min(b)..=a.max(b)].iter().map(|c| c.id).filter(|c| !c.is_zero()).collect();
                    }
                    _ if set.contains(&id) => set.retain(|c| *c != id),
                    _ if !id.is_zero() => set.push(id),
                    _ => {}
                }
                set.sort_by_key(|c| row(c).unwrap_or(usize::MAX));
                match set.as_slice() {
                    [] => {}
                    [one] => {
                        let one = *one;
                        self.apply(ctx, Action::Select(one));
                    }
                    _ => {
                        // The next Shift range starts from the last clicked one.
                        let anchor = if range { t.selected } else { Some(id).filter(|id| set.contains(id)).or(t.selected) };
                        (t.selected, t.details, t.diff, t.conflict) = (anchor, None, None, None);
                        t.multi = set.clone();
                        t.multi_changes = None;
                        t.compare = None;
                        // Combined change: from the parent of the oldest selected commit to the newest selected one.
                        let (newest, oldest) = (set[0], set[set.len() - 1]);
                        let from = snap.index_of.get(&oldest).and_then(|&r| snap.commits[r].parents.first().copied());
                        let (tab, path) = (t.id, t.workdir());
                        self.spawn(ctx, move || Msg::MultiChanges {
                            tab,
                            ids: set,
                            result: gc_git::range_changes(&path, from, newest).map_err(|e| e.message().to_owned()),
                        });
                    }
                }
            }
            Action::FocusBranch(None) => {
                t.focused_refs.clear();
                self.reload(ctx, i);
            }
            Action::FocusBranch(Some(name)) => {
                if t.focused_refs.contains(&name) {
                    t.focused_refs.retain(|r| *r != name);
                } else {
                    let target = t.snap.as_deref().and_then(|s| s.branches.iter().find(|b| b.full_ref() == name)).map(|b| b.target);
                    t.focused_refs.push(name);
                    if let Some(id) = target {
                        self.apply(ctx, Action::Select(id));
                    }
                }
                self.reload(ctx, i);
            }
            // A branch that another worktree holds can't be checked out here; go there instead.
            Action::Op(Op::Checkout(b)) if t.snap.as_ref().is_some_and(|s| s.worktree_of(&b).is_some()) => {
                if let Some(path) = t.snap.as_ref().and_then(|s| s.worktree_of(&b)).map(|w| w.path.clone()) {
                    self.open_repo(ctx, path);
                }
            }
            Action::Op(op) => self.request_op(ctx, i, op, None),
            Action::Confirmed(op, check) => self.request_op(ctx, i, op, Some(check)),
            Action::OpenWorktree(path) => self.open_repo(ctx, path),
            Action::Undo | Action::Redo => {
                let undo = matches!(action, Action::Undo);
                let entry = if undo { t.undo.last() } else { t.redo.last() };
                let Some(e) = entry else { return };
                // If the repository was changed from outside (a terminal etc.), forcing it back to the old state
                // could lose work.
                let expected = if undo { &e.after } else { &e.before };
                if gc_git::ref_state(&t.workdir()).as_ref() != Some(expected) {
                    t.undo.clear();
                    t.redo.clear();
                    let why = if undo { tr("Can't undo: the repo changed after this operation") } else { tr("Can't redo: the repo changed after this operation") };
                    self.status = Some((why.into(), true));
                    return;
                }
                let (label, to) = if undo { (tf!("Undo: {op}", op = e.label), e.before.clone()) } else { (tf!("Redo: {op}", op = e.label), e.after.clone()) };
                let op = match &e.rename {
                    Some(r) => Op::RestoreRename { label, rename: r.clone(), undo },
                    None => Op::Restore { label, to, soft: e.soft, undo },
                };
                self.start_op(ctx, i, op);
            }
            Action::PushCurrent => match t.snap.as_deref().and_then(push_op) {
                Some(op) => self.start_op(ctx, i, op),
                // No remote yet: offer to add one instead of only refusing.
                None if t.snap.as_deref().is_some_and(|s| s.remotes.is_empty() && s.current_branch().is_some()) => {
                    self.dialog = Some((t.id, Dialog::Remote { edit: None, name: "origin".into(), url: String::new() }));
                }
                None => self.status = Some((tr("Push needs a checked-out branch and a remote").into(), true)),
            },
            Action::OpenDiff { source, path } => {
                let (full, split) = (self.config.ui.diff_full_file, self.config.ui.diff_split);
                let mut dv = DiffView::new(source, path, full, split);
                dv.ignore_ws = self.config.ui.diff_ignore_ws;
                dv.expanded = t.diff.as_ref().is_some_and(|d| d.expanded);
                (t.diff, t.conflict) = (Some(dv), None);
                self.load_diff(ctx, i);
            }
            Action::ReloadDiff => {
                if let Some(dv) = t.diff.as_mut() {
                    dv.loading = true;
                }
                self.load_diff(ctx, i);
            }
            Action::CloseDiff => t.diff = None,
            Action::OpenUrl(url) => {
                if let Err(e) = system::open(&url) {
                    self.status = Some((tf!("Couldn't open the browser: {e}", e), true));
                }
            }
            Action::LoadHistory | Action::LoadBlame => {
                let Some((source, file)) = t.diff.as_ref().map(DiffView::origin) else { return };
                let (tab, path, blame) = (t.id, t.workdir(), matches!(action, Action::LoadBlame));
                self.spawn(ctx, move || {
                    // What is compared may have files HEAD doesn't.
                    let range_end = match source {
                        DiffSource::Range { to, .. } => Some(to),
                        DiffSource::Since(id) => gc_git::history_start(&path, &file, id),
                        _ => None,
                    };
                    if blame {
                        let at = match source {
                            DiffSource::Commit(id) => Some(id),
                            _ => range_end,
                        };
                        let result = diff_view::read_blame(&path, &file, at);
                        Msg::Blame { tab, file, result }
                    } else {
                        let result = gc_git::file_history(&path, range_end, &file, 500);
                        Msg::History { tab, file, result }
                    }
                });
            }
            Action::BlameBefore { commit, path, line } => {
                let (tab, repo) = (t.id, t.workdir());
                self.spawn(ctx, move || {
                    let result = match gc_git::version_before(&repo, commit, &path, line) {
                        Ok(Some(v)) => diff_view::read_blame(&repo, &v.path, Some(v.commit)).map(|page| Some((page, v.line))),
                        Ok(None) => Ok(None),
                        Err(e) => Err(e.message().to_owned()),
                    };
                    Msg::BlameBefore { tab, commit, path, result }
                });
            }
            Action::OpenConflict(path) => match std::fs::read_to_string(t.workdir().join(&path)) {
                Ok(content) => (t.diff, t.conflict) = (None, Some(ConflictView::new(path, &content))),
                Err(e) => self.status = Some((tf!("Couldn't read {path}: {e}", path, e), true)),
            },
            Action::CloseConflict | Action::DropConflict => t.conflict = None,
            Action::Reload => self.reload(ctx, i),
            Action::CloseTab => self.close_tab(ctx, i),
            Action::SwitchProfile(profile) => self.switch_profile(ctx, profile),
            Action::FinishImport(items) => self.finish_gitkraken_import(ctx, items),
            Action::InstallUpdate => self.install_update(ctx),
            Action::Relaunch => self.relaunch(ctx),
            Action::Restart => self.restart(ctx),
            Action::Quit => ctx.send_viewport_cmd(egui::ViewportCommand::Close),
            Action::Failed(why) => self.status = Some((why, true)),
            Action::SaveResolved { path, content } => match std::fs::write(t.workdir().join(&path), content) {
                Ok(()) => {
                    t.conflict = None;
                    self.start_op(ctx, i, Op::Stage(vec![path]));
                }
                Err(e) => self.status = Some((tf!("Couldn't write {path}: {e}", path, e), true)),
            },
            Action::LoadMore => {
                if !t.loading {
                    t.limit += PAGE_COMMITS;
                    self.reload(ctx, i);
                }
            }
            Action::StartSquashMerge { name, remote } => {
                let (tab, path) = (t.id, t.workdir());
                let source = format!("refs/{}/{name}", if remote { "remotes" } else { "heads" });
                self.spawn(ctx, move || Msg::SquashInfo { tab, name, result: gc_git::squash_info(&path, &source) });
            }
            Action::LoadOlder => {
                if !t.loading {
                    t.limit = t.limit.saturating_mul(2);
                    self.reload(ctx, i);
                }
            }
            Action::LoadMergePreview { ours, theirs } => {
                let env = self.git_env();
                let t = &self.tabs[i];
                let (tab, path) = (t.id, t.workdir());
                self.spawn(ctx, move || Msg::MergePreview { tab, ids: (ours, theirs), result: gc_git::merge_preview(&path, &env, ours, theirs) });
            }
            Action::Search => {
                if t.conflict.is_none() {
                    t.diff = None;
                    t.search.get_or_insert_default().focus = true;
                }
            }
            Action::PickAuthor(id) => match (id, &t.snap) {
                (Some(id), Some(snap)) => t.authors.pick(snap, id),
                _ => t.authors.person = None,
            },
            Action::SearchChanges(job) => {
                let (tab, path, tx, ctx) = (t.id, t.workdir(), self.tx.clone(), ctx.clone());
                std::thread::spawn(move || {
                    job.work(&path, |batch| {
                        let _ = tx.send(Msg::ChangesSearched { tab, batch });
                        ctx.request_repaint();
                    });
                });
            }
            Action::FindInDiff(text) => {
                if let Some(dv) = t.diff.as_mut() {
                    dv.find(text);
                }
            }
            Action::StartRevertMerge(id) => {
                let (tab, path) = (t.id, t.workdir());
                self.spawn(ctx, move || Msg::MergeSides { tab, id, result: gc_git::merge_sides(&path, id) });
            }
            Action::SavePatch(ids) => {
                let summary = t.snap.as_deref().and_then(|s| Some(s.commits[*s.index_of.get(ids.first()?)?].summary.as_str())).unwrap_or_default();
                if let Some(to) = system::save_patch(tr("Save as patch"), &crate::patch::file_name(&ids, summary)) {
                    self.start_op(ctx, i, Op::SavePatch { ids, to });
                }
            }
            Action::OpenPatch => {
                let Some(file) = system::pick_patch(tr("Choose a patch file")) else { return };
                let env = self.git_env();
                let (tab, path) = (self.tabs[i].id, self.tabs[i].workdir());
                self.spawn(ctx, move || Msg::PatchRead { tab, result: gc_git::read_patch(&path, &env, &file) });
            }
            Action::StartChangeAuthor(ids) => {
                let env = self.git_env();
                let t = &self.tabs[i];
                let (tab, path) = (t.id, t.workdir());
                self.spawn(ctx, move || Msg::AuthorInfo { tab, result: gc_git::author_change(&path, &env, ids) });
            }
            Action::StartMoveCommits(from) => {
                let (tab, path) = (t.id, t.workdir());
                self.spawn(ctx, move || Msg::MoveInfo { tab, result: gc_git::commit_move(&path, from) });
            }
            Action::StartUpstreamReset(branch) => {
                let env = self.git_env();
                let t = &self.tabs[i];
                let (tab, path) = (t.id, t.workdir());
                self.spawn(ctx, move || Msg::UpstreamReset { tab, result: gc_git::upstream_reset(&path, &env, &branch) });
            }
            Action::StartDropCommits(ids) => {
                let env = self.git_env();
                let t = &self.tabs[i];
                let (tab, path) = (t.id, t.workdir());
                self.spawn(ctx, move || Msg::DropInfo { tab, result: gc_git::commit_drop(&path, &env, &ids) });
            }
            Action::StartInteractive(onto) => {
                let (tab, path) = (t.id, t.workdir());
                self.spawn(ctx, move || Msg::RebaseList {
                    tab,
                    result: gc_git::rebase_commits(&path, &onto).map_err(|e| e.message().to_owned()),
                    onto,
                });
            }
            Action::LoadRecentMessages { email } => {
                let (tab, path) = (t.id, t.workdir());
                self.spawn(ctx, move || Msg::RecentMessages { tab, result: gc_git::recent_messages(&path, &email).map_err(|e| e.message().to_owned()) });
            }
            Action::FindLostCommits => {
                let (tab, path) = (t.id, t.workdir());
                self.dialog = Some((tab, Dialog::LostCommits(LostCommits::default())));
                self.spawn(ctx, move || Msg::LostCommits { tab, result: gc_git::lost_commits(&path).map_err(|e| e.message().to_owned()) });
            }
            Action::LoadLostChanges { base, tip } => {
                let (tab, path) = (t.id, t.workdir());
                self.spawn(ctx, move || Msg::LostChanges { tab, tip, result: gc_git::range_changes(&path, base, tip).map_err(|e| e.message().to_owned()) });
            }
            Action::FindContaining(id) => {
                let Some(commit) = t.snap.as_deref().and_then(|s| Some(&s.commits[*s.index_of.get(&id)?])) else { return };
                let (tab, path) = (t.id, t.workdir());
                self.dialog = Some((tab, Dialog::Containing(Containing::new(commit))));
                self.spawn(ctx, move || Msg::Containing { tab, id, result: gc_git::refs_with_commit(&path, id) });
            }
            Action::Compare { base, tip } => {
                let Some(c) = t.snap.as_deref().and_then(|s| Compare::new(s, base, tip)) else { return };
                (t.compare, t.diff) = (Some(c), None);
                self.load_compare(ctx, i);
            }
            Action::CloseCompare => t.close_compare(),
            Action::Dialog(d) => self.dialog = Some((t.id, d)),
            Action::Copy(text) => ctx.copy_text(text),
            Action::StartUntrack(file) => {
                let env = self.git_env();
                let t = &self.tabs[i];
                let (tab, path) = (t.id, t.workdir());
                self.spawn(ctx, move || Msg::UntrackInfo { tab, result: gc_git::untrack_info(&path, &env, &file) });
            }
            Action::OpenFile(rel) => {
                let path = t.workdir().join(rel);
                self.open_external(&path.to_string_lossy());
            }
        }
    }

    // ---- drawing --------------------------------------------------------------------

    fn tab_bar(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        let (mut open, mut close, mut activate, mut switch, mut settings) = (false, None, None, None, false);
        let (mut new_tab, mut show_start, mut close_start, mut import_gk, mut manage) = (false, false, false, false, false);
        let in_settings = self.settings.is_some();
        let mut toggle_theme = false;
        egui::Panel::top("tabs")
            .frame(Frame::NONE.fill(theme::c().toolbar).inner_margin(Margin { left: 6, right: 8, top: 4, bottom: 0 }))
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 2.0;
                    if icon_button(ui, icons::FOLDER_OPEN, tr("Open repo")) {
                        open = true;
                    }
                    ui.add_space(6.0);
                    // Tabs that don't fit shrink equally, like in GitKraken.
                    let count = self.tabs.len() + usize::from(self.start_open || self.tabs.is_empty());
                    let max_w = ((ui.available_width() - 274.0) / count.max(1) as f32).clamp(70.0, 280.0);
                    for (i, t) in self.tabs.iter().enumerate() {
                        let current = i == self.active && !self.start_active && !in_settings;
                        let (r, x) = tab_widget(ui, &t.name(), icons::GIT_BRANCH, current, max_w, true);
                        let r = r.on_hover_text(t.workdir().to_string_lossy());
                        if r.clicked() {
                            activate = Some(i);
                        }
                        if x || r.middle_clicked() {
                            close = Some(i);
                        }
                    }
                    if self.start_open || self.tabs.is_empty() {
                        let current = (self.start_active || self.tabs.is_empty()) && !in_settings;
                        let (r, x) = tab_widget(ui, tr("New Tab"), "", current, max_w, !self.tabs.is_empty());
                        if r.clicked() {
                            show_start = true;
                        }
                        // The only tab stays.
                        if (x || r.middle_clicked()) && !self.tabs.is_empty() {
                            close_start = true;
                        }
                    }
                    ui.add_space(4.0);
                    if icon_button(ui, icons::PLUS, tr("New tab")) {
                        new_tab = true;
                    }
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if icon_button(ui, icons::GEAR, tr("Settings")) {
                            settings = true;
                        }
                        let (icon, label) = if theme::c().dark {
                            (icons::SUN, tr("Studio Light"))
                        } else {
                            (icons::MOON, tr("Studio Dark"))
                        };
                        toggle_theme = icon_button(ui, icon, &tf!("Switch to the {theme} theme", theme = label));
                        ui.add_space(6.0);
                        let label = RichText::new(format!("{}  {}", icons::USER, self.config.profile().name)).size(14.0);
                        ui.menu_button(label, |ui| {
                            for (i, p) in self.config.profiles.iter().enumerate() {
                                if ui.selectable_label(i == self.config.active, &p.name).clicked() {
                                    switch = Some(i);
                                    ui.close();
                                }
                            }
                            ui.separator();
                            if ui.button(tr("Manage profiles…")).clicked() {
                                manage = true;
                                ui.close();
                            }
                            if ui.button(tr("Import from GitKraken…")).clicked() {
                                import_gk = true;
                                ui.close();
                            }
                        });
                    });
                });
            });
        if toggle_theme {
            let (name, palette) = if theme::c().dark {
                ("Studio Light", theme::STUDIO_LIGHT)
            } else {
                ("Studio Dark", theme::STUDIO_DARK)
            };
            self.config.theme = Some(name.into());
            theme::set(ctx, palette);
            self.save_config();
        }
        if activate.is_some() || show_start || new_tab {
            self.settings = None;
        }
        if let Some(i) = activate {
            self.active = i;
            self.start_active = false;
            self.refresh_stale(ctx);
            self.save_tabs();
        }
        if show_start {
            self.start_active = true;
        }
        if close_start {
            (self.start_open, self.start_active) = (false, false);
            self.refresh_stale(ctx);
        }
        if new_tab {
            (self.start_open, self.start_active, self.start_focus) = (true, true, true);
            self.scan_workspaces(ctx, true);
        }
        if manage {
            self.open_settings(Section::Profiles);
        }
        if import_gk {
            self.start_gitkraken_import();
        }
        if let Some(i) = close {
            self.close_tab(ctx, i);
        }
        if let Some(i) = switch {
            self.switch_profile(ctx, i);
        }
        if open {
            self.open_repo_dialog(ctx);
        }
        if settings {
            if in_settings {
                self.settings = None;
            } else {
                self.open_settings(Section::General);
            }
        }
    }

    fn toolbar(&mut self, ui: &mut egui::Ui, actions: &mut Vec<Action>) {
        let t = &self.tabs[self.active];
        let snap = t.snap.as_deref();
        egui::Panel::top("toolbar").frame(Frame::NONE.fill(theme::c().toolbar_hi).inner_margin(Margin::symmetric(14, 6))).show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.set_height(30.0);
                // Until the repo is open its branch isn't known.
                let branch = snap.map_or("…", |s| s.head_branch.as_deref().unwrap_or(tr("(detached)")));
                let width = (ui.available_width() - 865.0).clamp(122.0, 300.0);
                let head = RichText::new(format!("{}  {branch}", icons::GIT_BRANCH))
                    .font(theme::semibold(14.0)).color(theme::c().text_strong);
                let gap = ui.spacing().item_spacing.x;
                // Not disabled while it can't be used: the branch's name should stay readable.
                let switch = can_switch_branch(t);
                let sense = if switch { egui::Sense::click() } else { egui::Sense::hover() };
                let mut tip = format!("{} / {branch}", t.name());
                if switch {
                    tip = format!("{tip}\n{} ({})", tr("Switch branch"), switch_branch::SHORTCUT);
                }
                // Without `frame(false)`, a button that can't be clicked gets the border of a text box.
                let button = egui::Button::new(head).truncate().frame_when_inactive(false).frame(switch).corner_radius(5).sense(sense);
                // Its place is kept free at all times, so that nothing moves when it comes and goes.
                let mark = if width < 220.0 { 44.0 } else { 84.0 };
                ui.spacing_mut().item_spacing.x = 4.0;
                let r = ui.add_sized([width - mark - 4.0, 28.0], button).on_hover_text(tip);
                if r.clicked() {
                    actions.push(Action::Dialog(Dialog::SwitchBranch(SwitchBranch::default())));
                }
                let behind = t.behind.as_ref().filter(|b| snap.is_some_and(|s| rebase_guard::is_current(s, &b.advice)));
                if rebase_guard::mark(ui, vec2(mark, 22.0), behind) && let Some(behind) = behind {
                    let never = rebase_guard::is_muted(&self.config.rebase_asked, &t.path.to_string_lossy(), &behind.advice.branch);
                    actions.push(Action::Dialog(Dialog::Behind { behind: behind.clone(), never }));
                }
                ui.spacing_mut().item_spacing.x = gap;
                ui.separator();
                let ok = t.busy.is_none() && snap.is_some();
                let undo = t.undo.last().map_or(tr("Undo").to_owned(), |e| tf!("Undo: {op}", op = e.label));
                let redo = t.redo.last().map_or(tr("Redo").to_owned(), |e| tf!("Redo: {op}", op = e.label));
                if tool_button(ui, icons::ARROW_COUNTER_CLOCKWISE, &undo, ok && !t.undo.is_empty()) {
                    actions.push(Action::Undo);
                }
                if tool_button(ui, icons::ARROW_CLOCKWISE, &redo, ok && !t.redo.is_empty()) {
                    actions.push(Action::Redo);
                }
                if tool_button(ui, icons::ARROW_LINE_DOWN, tr("Pull"), ok) {
                    actions.push(Action::Op(Op::Pull { rebase: false }));
                }
                ui.add_enabled_ui(ok, |ui| {
                    ui.menu_button(RichText::new(icons::CARET_DOWN).size(12.0), |ui| {
                        for (label, op) in [
                            (tr("Fetch (all remotes)"), Op::Fetch),
                            (tr("Pull (fast-forward)"), Op::Pull { rebase: false }),
                            (tr("Pull (rebase)"), Op::Pull { rebase: true }),
                        ] {
                            if ui.button(label).clicked() {
                                actions.push(Action::Op(op));
                                ui.close();
                            }
                        }
                        if let Some(snap) = snap {
                            sidebar::update_branches_item(ui, snap, actions);
                        }
                    });
                });
                if tool_button(ui, icons::ARROW_LINE_UP, tr("Push"), ok) {
                    actions.push(Action::PushCurrent);
                }
                ui.separator();
                if tool_button(ui, icons::GIT_BRANCH, tr("Branch"), ok && snap.is_some_and(|s| s.head_id.is_some() || !s.commits.is_empty())) {
                    let s = snap.expect("ok => snap var");
                    let at = t.selected.filter(|id| !id.is_zero() && !s.stashes.iter().any(|x| x.id == *id)).or(s.head_id);
                    if let Some(at) = at {
                        let summary = s.index_of.get(&at).map(|&r| s.commits[r].summary.as_str()).unwrap_or("");
                        actions.push(Action::Dialog(Dialog::CreateBranch {
                            at: at.to_string(),
                            at_label: format!("{} {summary}", short(at)),
                            name: String::new(),
                            checkout: true,
                        }));
                    }
                }
                if tool_button(ui, icons::TRAY_ARROW_DOWN, tr("Stash"), ok && snap.is_some_and(RepoSnapshot::has_wip)) {
                    actions.push(Action::Op(Op::StashPush(None)));
                }
                let top = snap.and_then(|s| s.stashes.first()).map(|s| (s.index, s.id));
                if tool_button(ui, icons::TRAY_ARROW_UP, tr("Pop"), ok && top.is_some())
                    && let Some((i, id)) = top
                {
                    actions.push(Action::Op(Op::StashPop(i, id)));
                }
                ui.separator();
                // In a diff the shortcut finds text in it instead.
                let search = if t.diff.is_some() { tr("Search commits").to_owned() } else { tf!("Search commits ({shortcut})", shortcut = commit_search::SHORTCUT) };
                if tool_button(ui, icons::MAGNIFYING_GLASS, &search, snap.is_some() && t.conflict.is_none()) {
                    actions.push(Action::Search);
                }
                if tool_button(ui, icons::TERMINAL_WINDOW, tr("Terminal"), true)
                    && let Err(e) = open_terminal(&t.workdir())
                {
                    actions.push(Action::Failed(format!("{}\n{e}", tr("Couldn't open a terminal"))));
                }
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if let Some(b) = &t.busy {
                        ui.add(egui::Label::new(RichText::new(b).color(theme::c().text_dim)).truncate()).on_hover_text(b);
                        ui.spinner();
                    } else if t.loading {
                        ui.spinner();
                    }
                });
            });
        });
    }

    /// Warning banner for a merge/rebase in progress.
    fn banner(&self, ui: &mut egui::Ui, actions: &mut Vec<Action>) {
        let t = &self.tabs[self.active];
        let Some(snap) = t.snap.as_deref() else { return };
        if snap.op == RepoOp::None {
            return;
        }
        let conflicts = snap.conflicts();
        let fill = theme::c().warning_bg;
        egui::Panel::top("banner").frame(Frame::NONE.fill(fill).inner_margin(Margin::symmetric(12, 6))).show(ui, |ui| {
            ui.horizontal(|ui| {
                let what = match snap.op {
                    RepoOp::Rebase { step, total } => tf!("Rebase in progress ({step}/{total})", step, total),
                    RepoOp::Merge => tr("Merge in progress").into(),
                    RepoOp::CherryPick => tr("Cherry-pick in progress").into(),
                    RepoOp::Revert => tr("Revert in progress").into(),
                    _ => tr("A git operation is in progress").into(),
                };
                ui.label(RichText::new(format!("⚠ {what}")).strong());
                if conflicts > 0 {
                    ui.label(format!("· {}", tf!("{n} conflicts — resolve the files and stage them", n = conflicts)));
                }
                if let Some(s) = snap.sequence.as_ref().filter(|s| s.left > 0 && matches!(snap.op, RepoOp::CherryPick | RepoOp::Revert)) {
                    ui.label(format!("· {}", tf!("{n} more commits after this one", n = s.left)));
                }
                let free = t.busy.is_none();
                let mut btn = |ui: &mut egui::Ui, label: &str, enabled: bool, op: Op| {
                    let mut button = egui::Button::new(label);
                    // The step that finishes the operation; opaque, so the banner's yellow doesn't show through.
                    if matches!(op, Op::RebaseContinue | Op::MergeContinue | Op::SequenceContinue { .. }) {
                        button = button.fill(theme::c().panel.blend(theme::c().green.gamma_multiply(0.55)));
                    }
                    if ui.add_enabled(free && enabled, button).clicked() {
                        actions.push(if stops_operation(&op) { Action::Dialog(Dialog::ConfirmStop(op)) } else { Action::Op(op) });
                    }
                };
                match snap.op {
                    RepoOp::Rebase { .. } => {
                        btn(ui, tr("Continue"), conflicts == 0, Op::RebaseContinue);
                        btn(ui, tr("Skip"), true, Op::RebaseSkip);
                        btn(ui, tr("Abort"), true, Op::RebaseAbort);
                    }
                    RepoOp::Merge => {
                        btn(ui, tr("Commit merge"), conflicts == 0, Op::MergeContinue);
                        btn(ui, tr("Abort"), true, Op::MergeAbort);
                    }
                    RepoOp::CherryPick | RepoOp::Revert => {
                        let revert = snap.op == RepoOp::Revert;
                        btn(ui, tr("Continue"), conflicts == 0, Op::SequenceContinue { revert });
                        if snap.sequence.as_ref().is_some_and(|s| !s.committed) {
                            btn(ui, tr("Skip"), true, Op::SequenceSkip);
                        }
                        btn(ui, tr("Abort"), true, Op::SequenceAbort { revert });
                    }
                    _ => {}
                }
                // Here and not in the file list: a file resolved to our side has no changes left to list.
                if !snap.resolved.is_empty() {
                    let label = format!("{}  {}", icons::ARROW_COUNTER_CLOCKWISE, tf!("Resolved conflicts ({n})…", n = snap.resolved.len()));
                    let tip = tr("Bring back a conflict you want to resolve differently");
                    if ui.add_enabled(free, egui::Button::new(label)).on_hover_text(tip).clicked() {
                        actions.push(Action::Dialog(Dialog::ReopenConflicts(ReopenConflicts::default())));
                    }
                }
            });
        });
    }

    fn status_bar(&mut self, ui: &mut egui::Ui) {
        let mut update_clicked = false;
        egui::Panel::bottom("status").frame(Frame::NONE.fill(theme::c().bg).inner_margin(Margin::symmetric(10, 3))).show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    ui.label(RichText::new(theme::VERSION).small().color(theme::BRAND));
                    let label = match &self.update {
                        UpdateState::Available(a) => Some(tf!("v{version} available — Update", version = a.version())),
                        UpdateState::Restart => Some(tr("Restart to finish updating").to_owned()),
                        UpdateState::Installing(_) => {
                            ui.label(RichText::new(tr("Updating…")).small().color(theme::BRAND));
                            ui.spinner();
                            None
                        }
                        UpdateState::None | UpdateState::Checking => None,
                    };
                    if let Some(label) = label {
                        let b = egui::Button::new(RichText::new(format!("{}  {label}", icons::ARROW_CIRCLE_UP)).small().color(Color32::WHITE)).fill(theme::BRAND);
                        update_clicked = ui.add(b).on_hover_cursor(egui::CursorIcon::PointingHand).clicked();
                    }
                    ui.label(RichText::new(tf!("Profile: {name}", name = self.config.profile().name)).small().color(theme::c().text_dim));
                });
            });
        });
        if update_clicked {
            match &self.update {
                UpdateState::Available(update::Available::Download { .. }) => self.open_external(update::RELEASES_URL),
                UpdateState::Available(a) => {
                    let (version, notes) = (a.version().to_owned(), a.notes().unwrap_or_default().to_owned());
                    self.dialog = Some((0, Dialog::Update { version, notes }));
                }
                UpdateState::Restart => self.relaunch(ui.ctx()),
                _ => {}
            }
        }
        self.toast(ui.ctx());
    }

    /// Looks for a new version in the background; with `manual` the result is reported even when up to date.
    fn check_updates(&mut self, ctx: &egui::Context, manual: bool) {
        if matches!(self.update, UpdateState::Checking | UpdateState::Installing(_)) {
            return;
        }
        self.update = UpdateState::Checking;
        self.spawn(ctx, move || Msg::UpdateChecked { manual, result: update::check() });
    }

    /// Downloads and installs the confirmed update.
    fn install_update(&mut self, ctx: &egui::Context) {
        if !matches!(self.update, UpdateState::Available(update::Available::Install(_))) {
            return;
        }
        // On Windows the installer closes the app.
        if cfg!(windows)
            && let Some(i) = self.unsaved_conflict()
        {
            return self.ask_about_conflict(ctx, i, Action::InstallUpdate);
        }
        self.keep_drafts();
        let initial = update::Progress::Downloading { received: 0, total: None };
        let UpdateState::Available(update::Available::Install(u)) = std::mem::replace(&mut self.update, UpdateState::Installing(initial)) else { unreachable!() };
        let tx = self.tx.clone();
        let repaint = ctx.clone();
        ctx.request_repaint();
        self.spawn(ctx, move || Msg::UpdateInstalled(update::install(&u, |step| {
            let _ = tx.send(Msg::UpdateProgress(step));
            repaint.request_repaint();
        })));
    }

    fn relaunch(&mut self, ctx: &egui::Context) {
        if let Some(i) = self.unsaved_conflict() {
            return self.ask_about_conflict(ctx, i, Action::Relaunch);
        }
        self.keep_drafts();
        update::relaunch();
    }

    /// Closes the app and starts it again. An unsaved conflict is asked about here, so that nothing stops the closing.
    fn restart(&mut self, ctx: &egui::Context) {
        if let Some(i) = self.unsaved_conflict() {
            return self.ask_about_conflict(ctx, i, Action::Restart);
        }
        system::restart_after_exit();
        ctx.send_viewport_cmd(egui::ViewportCommand::Close);
    }

    /// Notification at the bottom left, like GitKraken: success is green and closes after 4 s, a warning is yellow and
    /// stays a little longer; an error is red and stays with its full text until it is closed.
    fn toast(&mut self, ctx: &egui::Context) {
        let warn = self.status.is_none();
        let Some((msg, err)) = self.status.clone().or_else(|| Some((self.notice.clone()?, false))) else {
            self.status_seen = None;
            return;
        };
        let secs = if warn { 12.0 } else { 4.0 };
        let now = ctx.input(|i| i.time);
        if self.status_seen.as_ref().is_none_or(|(m, _)| *m != msg) {
            self.status_seen = Some((msg.clone(), now));
        }
        let age = now - self.status_seen.as_ref().map_or(now, |(_, t)| *t);
        if !err && age > secs {
            if warn { self.notice = None } else { self.status = None }
            return;
        }
        if !err {
            ctx.request_repaint_after(std::time::Duration::from_secs_f64(secs - age + 0.05));
        }
        let (accent, icon) = if err { (theme::c().red, icons::WARNING_CIRCLE) } else if warn { (theme::c().yellow, icons::WARNING) } else { (theme::c().green, icons::CHECK_CIRCLE) };
        let mut lines = msg.lines().filter(|l| !l.trim().is_empty());
        let title = lines.next().unwrap_or_default().to_owned();
        // Details aren't cut off: long git output scrolls and can be selected and copied.
        let detail = lines.collect::<Vec<_>>().join("\n");
        let mut close = false;
        egui::Area::new(egui::Id::unique("toast"))
            .anchor(egui::Align2::LEFT_BOTTOM, vec2(12.0, -34.0))
            .order(egui::Order::Foreground)
            .show(ctx, |ui| {
                let frame = Frame::NONE
                    .fill(theme::c().panel_hi)
                    .corner_radius(6)
                    .stroke(egui::Stroke::new(1.0, theme::c().border))
                    .inner_margin(Margin { left: 56, right: 10, top: 10, bottom: 10 });
                let rect = frame
                    .show(ui, |ui| {
                        let title_font = theme::semibold(15.0);
                        let title_width = ui.painter().layout_no_wrap(title.clone(), title_font.clone(), accent).size().x;
                        let detail_width = if detail.is_empty() {
                            0.0
                        } else {
                            ui.painter().layout(detail.clone(), egui::FontId::proportional(13.0), accent, 480.0).size().x
                        };
                        let header_width = title_width + 38.0; // Close button and spacing
                        let with_copy = header_width + theme::COPY_WIDTH + ui.spacing().item_spacing.x;
                        let inline = err && detail.is_empty() && with_copy <= 480.0;
                        let width = if inline { with_copy } else if err { header_width.max(theme::COPY_WIDTH) } else { header_width };
                        ui.set_width(width.max(detail_width).ceil().min(480.0));
                        ui.horizontal(|ui| {
                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                let x = ui.add(egui::Button::new(RichText::new(icons::X).size(14.0)).frame(false));
                                rows::name(&x, tr("Close"));
                                close = x.clicked();
                                if inline {
                                    theme::copy_button(ui, &msg, tr("Copy error"));
                                }
                                ui.with_layout(Layout::top_down(Align::Min), |ui| {
                                    ui.add(egui::Label::new(RichText::new(&title).font(title_font).color(theme::c().text_strong)).wrap());
                                });
                            });
                        });
                        if !detail.is_empty() {
                            egui::ScrollArea::vertical().max_height(220.0).show(ui, |ui| {
                                ui.add(egui::Label::new(RichText::new(&detail).size(13.0).color(theme::c().text_dim)).wrap().selectable(true));
                            });
                        }
                        if err && !inline {
                            ui.add_space(4.0);
                            ui.horizontal(|ui| {
                                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                    theme::copy_button(ui, &msg, tr("Copy error"));
                                });
                            });
                        }
                    })
                    .response
                    .rect;
                // Colored stripe and icon on the left, as tall as the content really is.
                let bar = egui::Rect::from_min_max(rect.min, egui::pos2(rect.min.x + 44.0, rect.max.y));
                ui.painter().rect_filled(bar, egui::CornerRadius { nw: 6, sw: 6, ne: 0, se: 0 }, accent);
                ui.painter().text(bar.center(), egui::Align2::CENTER_CENTER, icon, egui::FontId::proportional(22.0), Color32::WHITE);
            });
        if close {
            if warn { self.notice = None } else { self.status = None }
        }
    }

    fn dialogs(&mut self, ctx: &egui::Context, actions: &mut Vec<Action>) {
        if let UpdateState::Installing(progress) = self.update {
            egui::Modal::new(egui::Id::unique("update_progress")).show(ctx, |ui| {
                ui.set_width(410.0);
                dialog::head(ui, icons::ARROW_CIRCLE_UP, tr("Updating GitCachalot"), None);
                ui.horizontal(|ui| {
                    ui.spinner();
                    ui.label(match progress {
                        update::Progress::Downloading { received: 0, .. } => tr("Connecting to the download server…"),
                        update::Progress::Downloading { .. } => tr("Downloading update…"),
                        update::Progress::Verifying => tr("Verifying the update signature…"),
                        update::Progress::Installing if cfg!(windows) => tr("Opening the installer…"),
                        update::Progress::Installing => tr("Installing update…"),
                    });
                });
                if let update::Progress::Downloading { received, total } = progress {
                    let mb = received as f64 / 1_000_000.0;
                    if let Some(size) = total.filter(|&n| n > 0) {
                        let fraction = (received as f32 / size as f32).min(1.0);
                        ui.add(egui::ProgressBar::new(fraction).text(format!("{mb:.1} / {:.1} MB   ·   {:.0}%", size as f64 / 1_000_000.0, fraction * 100.0)));
                    } else if received > 0 {
                        ui.label(format!("{mb:.1} MB"));
                    }
                }
                if cfg!(windows) {
                    ui.add_space(8.0);
                    ui.label(RichText::new(tr("GitCachalot will close when the installer opens and restart after installation.")).color(theme::c().text_dim));
                }
            });
            return;
        }
        if let Some(c) = &self.cloning {
            egui::Modal::new(egui::Id::unique("clone_progress")).show(ctx, |ui| {
                ui.set_width(520.0);
                clone_progress(ui, c);
            });
            return;
        }
        let Some((tab_id, mut dialog)) = self.dialog.take() else { return };
        let mut keep = true;
        let mut submit_pr = None;
        let mut save_ws = None;
        let mut submit_clone = None;
        let mut clone_ask = None;
        let accounts = if matches!(dialog, Dialog::Clone { .. }) { self.accounts() } else { Vec::new() };
        // A click outside or Enter is for the open list, not for the window below it.
        let list_open = egui::Popup::is_any_open(ctx);
        let mut finish_import = None;
        let mut start_update = false;
        let busy = self.tabs.iter().any(|t| t.busy.is_some());
        let profile_names: Vec<String> = self.config.profiles.iter().map(|p| p.name.clone()).collect();
        let has_wip = self.tabs.iter().find(|t| t.id == tab_id).and_then(|t| t.snap.as_ref()).is_some_and(|s| s.has_wip());
        let modal = egui::Modal::new(egui::Id::unique("gc_dialog")).show(ctx, |ui| {
            ui.set_width(520.0);
            match &mut dialog {
                Dialog::CreateBranch { at, at_label, name, checkout } => {
                    dialog::head(ui, icons::GIT_BRANCH, tr("New branch"), Some(&tf!("Starting at: {at}", at = at_label)));
                    ui.add(TextEdit::singleline(name).hint_text(tr("branch name, e.g. feature/PVF-1234")).desired_width(f32::INFINITY))
                        .request_focus();
                    ui.add_space(4.0);
                    ui.checkbox(checkout, tr("Check out after creating"));
                    let new = name.trim();
                    let taken = self.tabs.iter().find(|t| t.id == tab_id).and_then(|t| t.snap.as_ref()).is_some_and(|s| has_local_branch(s, new));
                    if taken {
                        dialog::warning(ui, tr("A branch with this name already exists."));
                    } else if !new.is_empty() && !gc_git::valid_branch_name(new) {
                        dialog::warning(ui, tr("This isn't a valid branch name."));
                    }
                    let valid = !taken && gc_git::valid_branch_name(new);
                    match dialog::foot(ui, &[(tr("Create"), Kind::Primary, valid)], true) {
                        Foot::Pick(_) => {
                            actions.push(Action::Op(Op::CreateBranch { name: name.trim().into(), at: at.clone(), checkout: *checkout }));
                            keep = false;
                        }
                        Foot::Cancel => keep = false,
                        Foot::None => {}
                    }
                }
                Dialog::CreateTag { at, at_label, name, message } => {
                    dialog::head(ui, icons::TAG, tr("New tag"), Some(&tf!("Starting at: {at}", at = at_label)));
                    let name_edit = ui.add(TextEdit::singleline(name).hint_text(tr("tag name, e.g. v1.2.0")).desired_width(f32::INFINITY));
                    // Requesting focus every frame would make it impossible to move on to the message box.
                    if ui.memory(|m| m.focused().is_none()) {
                        name_edit.request_focus();
                    }
                    ui.add_space(4.0);
                    let message_edit = ui.add(TextEdit::multiline(message).hint_text(tr("Message (optional, makes an annotated tag)")).desired_rows(3).desired_width(f32::INFINITY));
                    let exists = self.tabs.iter().find(|t| t.id == tab_id).and_then(|t| t.snap.as_ref())
                        .is_some_and(|s| s.refs.values().flatten().any(|l| l.kind == RefKind::Tag && l.name == *name));
                    if exists {
                        ui.label(RichText::new(tr("A tag with this name already exists.")).small().color(theme::c().red));
                    }
                    let valid = !exists && gc_git::valid_tag_name(name);
                    match dialog::foot(ui, &[(tr("Create"), Kind::Primary, valid)], !message_edit.has_focus()) {
                        Foot::Pick(_) => {
                            let message = Some(message.trim()).filter(|m| !m.is_empty()).map(str::to_owned);
                            actions.push(Action::Op(Op::CreateTag { name: name.clone(), at: *at, message }));
                            keep = false;
                        }
                        Foot::Cancel => keep = false,
                        Foot::None => {}
                    }
                }
                Dialog::ConfirmDeleteTag { name, orphaned, remote, on_remote } => {
                    dialog::head(ui, icons::TRASH, &tf!("Delete tag '{name}'?", name), None);
                    dialog::warning(ui, tr("A deleted tag can't be brought back with Undo."));
                    match orphaned {
                        Some(0) => {}
                        Some(n) => dialog::warning(ui, &tf!("{n} commits are only reachable through this tag and will disappear from the history.", n)),
                        None => dialog::warning(ui, tr("Couldn't check whether its commits exist elsewhere.")),
                    }
                    if let Some(remote) = remote {
                        ui.add_space(4.0);
                        ui.checkbox(on_remote, tf!("Also delete it from {remote}", remote));
                        // Git fetch brings back tags that are still on the remote by itself.
                        if !*on_remote {
                            ui.label(RichText::new(tf!("If the tag is also on {remote}, the next fetch brings it back.", remote)).small().color(theme::c().text_dim));
                        }
                    }
                    match dialog::foot(ui, &[(tr("Delete"), Kind::Danger, true)], false) {
                        Foot::Pick(_) => {
                            let remote = remote.clone().filter(|_| *on_remote);
                            actions.push(Action::Op(Op::DeleteTag { name: name.clone(), remote }));
                            keep = false;
                        }
                        Foot::Cancel => keep = false,
                        Foot::None => {}
                    }
                }
                Dialog::RenameBranch { from, name, upstream, untrack } => {
                    dialog::head(ui, icons::GIT_BRANCH, tr("Rename branch"), Some(from));
                    ui.add(TextEdit::singleline(name).desired_width(f32::INFINITY)).request_focus();
                    let new = name.trim();
                    let taken = self
                        .tabs
                        .iter()
                        .find(|t| t.id == tab_id)
                        .and_then(|t| t.snap.as_ref())
                        .is_some_and(|s| s.branches.iter().any(|b| b.remote.is_none() && b.name == new && new != from));
                    if taken {
                        dialog::warning(ui, tr("A branch with this name already exists."));
                    } else if !new.is_empty() && !gc_git::valid_branch_name(new) {
                        dialog::warning(ui, tr("This isn't a valid branch name."));
                    }
                    if let Some(up) = upstream {
                        ui.add_space(4.0);
                        ui.checkbox(untrack, tf!("Stop tracking {upstream}, so the next push uses the new name", upstream = up));
                        ui.label(RichText::new(tr("The branch on the remote isn't renamed or deleted.")).color(theme::c().text_dim));
                    }
                    let valid = new != from && !taken && gc_git::valid_branch_name(new);
                    match dialog::foot(ui, &[(tr("Rename"), Kind::Primary, valid)], true) {
                        Foot::Pick(_) => {
                            let untrack = upstream.clone().filter(|_| *untrack);
                            actions.push(Action::Op(Op::RenameBranch(gc_git::Rename { from: from.clone(), to: new.into(), untrack })));
                            keep = false;
                        }
                        Foot::Cancel => keep = false,
                        Foot::None => {}
                    }
                }
                Dialog::HookRejected(d) => keep = d.show(ui, busy, actions),
                Dialog::Upstream(d) => {
                    let snap = self.tabs.iter().find(|t| t.id == tab_id).and_then(|t| t.snap.as_deref());
                    keep = d.show(ui, snap, actions);
                }
                Dialog::SwitchBranch(d) => {
                    let snap = self.tabs.iter().find(|t| t.id == tab_id).and_then(|t| t.snap.as_deref());
                    keep = d.show(ui, snap, busy, actions);
                }
                Dialog::ForcePush { set_upstream } => {
                    dialog::head(ui, icons::WARNING, tr("Push rejected"), Some(tr("The remote has commits you don't have.")));
                    ui.label(tr("If you rebased, you can force push (--force-with-lease); it's still rejected if someone else pushed in the meantime. If unsure, pull (rebase) first."));
                    match dialog::foot(ui, &[(tr("Force push"), Kind::Danger, true), (tr("Pull (rebase) first"), Kind::Primary, true)], false) {
                        Foot::Pick(0) => {
                            actions.push(Action::Op(Op::Push { force: true, set_upstream: set_upstream.clone() }));
                            keep = false;
                        }
                        Foot::Pick(_) => {
                            actions.push(Action::Op(Op::Pull { rebase: true }));
                            keep = false;
                        }
                        Foot::Cancel => keep = false,
                        Foot::None => {}
                    }
                }
                Dialog::AddWorktree { from, branch, must_create, create, name, folder } => {
                    dialog::head(ui, icons::TREE_STRUCTURE, tr("New worktree"), Some(tr("Work on a branch in its own folder, without leaving the one you're on.")));
                    let snap = self.tabs.iter().find(|t| t.id == tab_id).and_then(|t| t.snap.as_deref());
                    if !*must_create {
                        ui.checkbox(create, tf!("Create a new branch from '{branch}'", branch));
                    }
                    if *create {
                        if *must_create {
                            ui.label(RichText::new(tf!("New branch from '{branch}'", branch)).color(theme::c().text_dim));
                        }
                        let field = ui.add(TextEdit::singleline(name).hint_text(tr("branch name, e.g. feature/PVF-1234")).desired_width(f32::INFINITY));
                        if ui.memory(|m| m.focused().is_none()) {
                            field.request_focus();
                        }
                    } else {
                        ui.label(tf!("Branch: {branch}", branch));
                    }
                    let target = if *create { name.trim() } else { branch.as_str() };
                    let main = snap.map(|s| s.worktrees.iter().find(|w| w.main).map_or(s.workdir.as_path(), |w| w.path.as_path()));
                    let auto = main.map(|m| worktree_folder(m, target)).unwrap_or_default();
                    let mut path = folder.clone().unwrap_or(auto);
                    ui.add_space(6.0);
                    ui.label(tr("Folder"));
                    ui.horizontal(|ui| {
                        if ui.add(TextEdit::singleline(&mut path).desired_width(420.0)).changed() {
                            *folder = Some(path.clone());
                        }
                        if ui.button(tr("Choose…")).clicked()
                            && let Some(d) = system::pick_folder(tr("Target folder"))
                        {
                            let leaf = Path::new(&path).file_name().map(|n| n.to_owned()).unwrap_or_default();
                            *folder = Some(d.join(leaf).to_string_lossy().into_owned());
                        }
                    });
                    let taken = *create && snap.is_some_and(|s| s.branches.iter().any(|b| b.remote.is_none() && b.name == target));
                    let problem = if taken {
                        Some(tr("A branch with this name already exists.").to_owned())
                    } else if !target.is_empty() && !gc_git::valid_branch_name(target) {
                        Some(tr("This isn't a valid branch name.").to_owned())
                    } else if !Path::new(&path).is_absolute() {
                        Some(tr("Enter a full folder path.").to_owned())
                    } else if !is_free_folder(Path::new(&path)) {
                        Some(tf!("{path} already exists", path))
                    } else {
                        None
                    };
                    if let Some(problem) = &problem {
                        ui.label(RichText::new(problem).small().color(theme::c().red));
                    }
                    let ok = !target.is_empty() && problem.is_none() && !busy;
                    match dialog::foot(ui, &[(tr("Create"), Kind::Primary, ok)], true) {
                        Foot::Pick(_) => {
                            let new_from = create.then(|| from.clone());
                            actions.push(Action::Op(Op::AddWorktree { path: PathBuf::from(&path), branch: target.to_owned(), new_from }));
                            keep = false;
                        }
                        Foot::Cancel => keep = false,
                        Foot::None => {}
                    }
                }
                Dialog::ConfirmRemoveWorktree { worktree, removal } => {
                    let title = tf!("Remove worktree '{name}'?", name = worktree.folder_name());
                    dialog::head(ui, icons::TRASH, &title, Some(&worktree.path.to_string_lossy()));
                    if worktree.missing {
                        ui.label(tr("Its folder no longer exists; only git's record of it is removed."));
                    } else {
                        ui.label(tr("The folder is deleted. Branches and their commits are kept."));
                    }
                    let dirty = removal.changes != Some(0);
                    match removal.changes {
                        Some(0) => {}
                        Some(n) => dialog::warning(ui, &tf!("{n} uncommitted or untracked files or folders will be lost for good.", n)),
                        None => dialog::warning(ui, tr("Couldn't check for uncommitted changes; anything in the folder will be lost.")),
                    }
                    if !removal.ignored.is_empty() {
                        const SHOWN: usize = 8;
                        let mut names = removal.ignored.iter().take(SHOWN).cloned().collect::<Vec<_>>().join(", ");
                        if removal.ignored.len() > SHOWN {
                            names.push_str(", …");
                        }
                        dialog::warning(ui, &tf!("Ignored files are deleted too: {names}", names));
                    }
                    if removal.orphaned {
                        dialog::warning(ui, tr("It has commits on a detached HEAD that no branch or tag holds; they may be lost."));
                    }
                    let kind = if dirty || removal.orphaned || !removal.ignored.is_empty() { Kind::Danger } else { Kind::Primary };
                    // Enter must not confirm the deletion of a folder.
                    match dialog::foot(ui, &[(tr("Remove"), kind, !busy)], false) {
                        Foot::Pick(_) => {
                            actions.push(Action::Op(Op::RemoveWorktree { path: worktree.path.clone(), force: dirty }));
                            keep = false;
                        }
                        Foot::Cancel => keep = false,
                        Foot::None => {}
                    }
                }
                Dialog::Stash { path, message } => {
                    let (title, note) = match path {
                        Some(_) => (tr("Stash file"), tr("Staged and unstaged changes of this file move to a stash; other files stay as they are.")),
                        None => (tr("Stash staged changes"), tr("Only the staged changes move to a stash; unstaged changes and untracked files stay as they are.")),
                    };
                    dialog::head(ui, icons::TRAY_ARROW_DOWN, title, path.as_deref());
                    ui.add(TextEdit::singleline(message).hint_text(tr("Message (optional)")).desired_width(f32::INFINITY))
                        .request_focus();
                    ui.add_space(4.0);
                    ui.label(RichText::new(note).color(theme::c().text_dim));
                    match dialog::foot(ui, &[(tr("Stash"), Kind::Primary, true)], true) {
                        Foot::Pick(_) => {
                            let message = Some(message.trim().to_owned()).filter(|m| !m.is_empty());
                            actions.push(Action::Op(match path {
                                Some(path) => Op::StashFile { path: path.clone(), message },
                                None => Op::StashStaged { message },
                            }));
                            keep = false;
                        }
                        Foot::Cancel => keep = false,
                        Foot::None => {}
                    }
                }
                Dialog::Remote { edit, name, url } => {
                    let tab = self.tabs.iter().find(|t| t.id == tab_id);
                    let remotes = tab.and_then(|t| t.snap.as_ref()).map(|s| s.remotes.as_slice()).unwrap_or_default();
                    let title = if edit.is_some() { tr("Edit remote") } else { tr("Add remote") };
                    dialog::head(ui, icons::CLOUD, title, None);
                    egui::Grid::new("remote_dialog").num_columns(2).spacing(vec2(10.0, 8.0)).show(ui, |ui| {
                        ui.label(tr("Name"));
                        let name_field = ui.add(TextEdit::singleline(name).desired_width(400.0));
                        ui.end_row();
                        ui.label(tr("URL"));
                        let field = ui.add(TextEdit::singleline(url).hint_text("https://github.com/owner/repo.git").desired_width(400.0));
                        // Focus once on open: the name if it is still empty, otherwise the URL.
                        if ui.memory(|m| m.focused().is_none()) {
                            if name.is_empty() { name_field.request_focus() } else { field.request_focus() }
                        }
                        ui.end_row();
                    });
                    let new_name = name.trim();
                    let new_url = hosting::clone_url(url);
                    let current = edit.as_ref().map(|(n, _)| n.as_str());
                    let taken = remote_name_taken(remotes, current, new_name);
                    if taken {
                        dialog::warning(ui, tr("A remote with this name already exists."));
                    }
                    let op = match edit.as_ref() {
                        None => Op::AddRemote { name: new_name.into(), url: new_url.clone() },
                        Some((old_name, old_url)) => Op::EditRemote {
                            name: old_name.clone(),
                            new_name: (old_name.as_str() != new_name).then(|| new_name.into()),
                            url: (url.as_str() != old_url.as_str()).then(|| new_url.clone()),
                        },
                    };
                    let unchanged = matches!(op, Op::EditRemote { new_name: None, url: None, .. });
                    // An existing name is only checked when it is being changed.
                    let name_ok = current == Some(new_name) || valid_remote_name(new_name);
                    let valid = name_ok && !new_url.is_empty() && !taken && !unchanged && !busy;
                    let ok = if edit.is_some() { tr("Save") } else { tr("Add") };
                    match dialog::foot(ui, &[(ok, Kind::Primary, valid)], true) {
                        Foot::Pick(_) => {
                            actions.push(Action::Op(op));
                            keep = false;
                        }
                        Foot::Cancel => keep = false,
                        Foot::None => {}
                    }
                }
                Dialog::ConfirmRemoveRemote { name, url, usage } => {
                    dialog::head(ui, icons::TRASH, &tf!("Remove remote '{name}'?", name), Some(url));
                    ui.label(tr("Only this repository forgets the remote; nothing is deleted on the server."));
                    ui.label(tf!("Remote-tracking branches removed here: {n}", n = usage.branches));
                    if !usage.upstream_of.is_empty() {
                        ui.add(egui::Label::new(tf!("Local branches that lose their upstream: {names}", names = usage.upstream_of.join(", "))).wrap());
                    }
                    if usage.only_here > 0 {
                        dialog::warning(ui, &tf!("{n} commits are only on this remote's branches and will disappear from the graph.", n = usage.only_here));
                    }
                    match dialog::foot(ui, &[(tr("Remove"), Kind::Danger, !busy)], false) {
                        Foot::Pick(_) => {
                            actions.push(Action::Op(Op::RemoveRemote(name.clone())));
                            keep = false;
                        }
                        Foot::Cancel => keep = false,
                        Foot::None => {}
                    }
                }
                Dialog::ConfirmDropStash(i, id) => {
                    dialog::head(ui, icons::TRASH, &tf!("Delete {stash}?", stash = format!("stash@{{{i}}}")), None);
                    dialog::warning(ui, tr("The changes in the stash are deleted permanently; this can't be undone."));
                    match dialog::foot(ui, &[(tr("Delete"), Kind::Danger, true)], false) {
                        Foot::Pick(_) => {
                            actions.push(Action::Op(Op::StashDrop(*i, *id)));
                            keep = false;
                        }
                        Foot::Cancel => keep = false,
                        Foot::None => {}
                    }
                }
                Dialog::RenameStash { index, id, current, name } => {
                    dialog::head(ui, icons::TRAY, tr("Rename stash"), Some(current));
                    ui.add(TextEdit::singleline(name).hint_text(tr("Name")).desired_width(f32::INFINITY)).request_focus();
                    let new = name.trim();
                    let valid = !new.is_empty() && new != gc_git::stash_name(current) && !busy;
                    match dialog::foot(ui, &[(tr("Rename"), Kind::Primary, valid)], true) {
                        Foot::Pick(_) => {
                            actions.push(Action::Op(Op::RenameStash { index: *index, id: *id, name: new.into() }));
                            keep = false;
                        }
                        Foot::Cancel => keep = false,
                        Foot::None => {}
                    }
                }
                Dialog::StashBranch { index, id, current, name } => {
                    dialog::head(ui, icons::GIT_BRANCH, tr("Create branch from stash"), Some(current));
                    ui.label(tr("The branch starts at the commit the stash was made on, so the changes fit there without conflicts. It is checked out, and the stash moves from the list to it."));
                    ui.add_space(6.0);
                    ui.add(TextEdit::singleline(name).hint_text(tr("branch name, e.g. feature/PVF-1234")).desired_width(f32::INFINITY)).request_focus();
                    let new = name.trim();
                    let snap = self.tabs.iter().find(|t| t.id == tab_id).and_then(|t| t.snap.as_deref());
                    // The unstaged files that are `Added` are the untracked ones, which may stay.
                    let edited = snap.is_some_and(|s| !s.staged.is_empty() || s.unstaged.iter().any(|f| f.change != gc_git::Change::Added));
                    let problem = if snap.is_some_and(|s| s.op != RepoOp::None) {
                        Some(tr("Resolve the conflicts or finish the operation in progress first."))
                    } else if edited {
                        Some(tr("There are uncommitted changes in the working directory; commit or stash them first."))
                    } else if snap.is_some_and(|s| has_local_branch(s, new)) {
                        Some(tr("A branch with this name already exists."))
                    } else if !new.is_empty() && !gc_git::valid_branch_name(new) {
                        Some(tr("This isn't a valid branch name."))
                    } else {
                        None
                    };
                    if let Some(problem) = problem {
                        ui.add_space(4.0);
                        dialog::warning(ui, problem);
                    }
                    match dialog::foot(ui, &[(tr("Create"), Kind::Primary, problem.is_none() && !new.is_empty() && !busy)], true) {
                        Foot::Pick(_) => {
                            actions.push(Action::Op(Op::StashBranch { index: *index, id: *id, name: new.into() }));
                            keep = false;
                        }
                        Foot::Cancel => keep = false,
                        Foot::None => {}
                    }
                }
                Dialog::DropBranch { source, target } => {
                    let cur = self.tabs.iter().find(|t| t.id == tab_id).and_then(|t| t.snap.as_ref()).and_then(|s| s.head_branch.clone());
                    dialog::head(ui, icons::GIT_BRANCH, &format!("{} → {}", source.name, target.name), Some(tr("What should happen?")));
                    let (s, t) = (&source.name, &target.name);
                    let is_cur = |b: &DragBranch| !b.remote && cur.as_deref() == Some(b.name.as_str());
                    let mut options: Vec<(&str, String, Action)> = Vec::new();
                    if is_cur(target) {
                        options.push((icons::GIT_MERGE, tf!("Merge {from} into {into}", from = s, into = t), Action::Op(Op::Merge(s.clone()))));
                        options.push((icons::ARROW_UP, tf!("Fast-forward '{cur}' to '{name}'", cur = t, name = s), Action::Op(Op::FastForward(s.clone()))));
                        options.push((icons::GIT_MERGE, tf!("Squash merge '{name}' into '{cur}'…", name = s, cur = t), Action::StartSquashMerge { name: s.clone(), remote: source.remote }));
                        options.push((icons::GIT_BRANCH, tf!("Rebase {branch} onto {onto}", branch = t, onto = s), Action::Op(Op::Rebase(s.clone()))));
                        options.push((icons::LIST, tf!("Interactive rebase {branch} onto {onto}…", branch = t, onto = s), Action::StartInteractive(s.clone())));
                    } else if is_cur(source) {
                        options.push((icons::GIT_BRANCH, tf!("Rebase {branch} onto {onto}", branch = s, onto = t), Action::Op(Op::Rebase(t.clone()))));
                        options.push((icons::LIST, tf!("Interactive rebase {branch} onto {onto}…", branch = s, onto = t), Action::StartInteractive(t.clone())));
                        options.push((icons::GIT_MERGE, tf!("Merge {from} into {into}", from = t, into = s), Action::Op(Op::Merge(t.clone()))));
                        options.push((icons::ARROW_UP, tf!("Fast-forward '{cur}' to '{name}'", cur = s, name = t), Action::Op(Op::FastForward(t.clone()))));
                        options.push((icons::GIT_MERGE, tf!("Squash merge '{name}' into '{cur}'…", name = t, cur = s), Action::StartSquashMerge { name: t.clone(), remote: target.remote }));
                    } else {
                        if !target.remote {
                            let op = Op::CheckoutAndMerge { target: t.clone(), source: s.clone() };
                            options.push((icons::GIT_MERGE, tf!("Check out {into} and merge {from} into it", into = t, from = s), Action::Op(op)));
                        }
                        if !source.remote {
                            let op = Op::RebaseBranch { branch: s.clone(), onto: t.clone() };
                            options.push((icons::GIT_BRANCH, tf!("Rebase {branch} onto {onto}", branch = s, onto = t), Action::Op(op)));
                        }
                    }
                    if options.is_empty() {
                        ui.label(tr("Both are remote branches. Check one of them out first to merge or rebase."));
                    }
                    for (icon, label, action) in options {
                        let button = egui::Button::new(RichText::new(format!("{icon}   {label}")).size(14.0))
                            .min_size(vec2(ui.available_width(), 34.0))
                            .corner_radius(4);
                        if ui.add(button).clicked() {
                            actions.push(action);
                            keep = false;
                        }
                    }
                    keep &= !matches!(dialog::foot(ui, &[], false), Foot::Cancel);
                }
                Dialog::ConfirmDeleteRemoteBranch { name, remote, branch, expected, only_here, tracking } => {
                    dialog::head(ui, icons::TRASH, &tf!("Delete '{name}'?", name), Some(&tf!("The branch '{branch}' is deleted on '{remote}', for everyone who uses it.", branch, remote)));
                    match only_here {
                        Some(0) => {
                            ui.label(RichText::new(tr("Its commits are also on another branch or tag.")).color(theme::c().text_dim));
                        }
                        Some(n) => dialog::warning(ui, &tf!("{n} commits aren't on any other branch or tag and may be lost.", n)),
                        None => dialog::warning(ui, tr("Couldn't check whether its commits exist elsewhere.")),
                    }
                    if !tracking.is_empty() {
                        let names = tracking.join(", ");
                        ui.label(RichText::new(tf!("Local branches are kept: {names}", names)).color(theme::c().text_dim));
                    }
                    ui.label(RichText::new(tr("Undo can't bring back a branch on the remote.")).color(theme::c().text_dim));
                    match dialog::foot(ui, &[(tr("Delete"), Kind::Danger, true)], false) {
                        Foot::Pick(_) => {
                            actions.push(Action::Op(Op::DeleteRemoteBranch { remote: remote.clone(), branch: branch.clone(), expected: *expected }));
                            keep = false;
                        }
                        Foot::Cancel => keep = false,
                        Foot::None => {}
                    }
                }
                Dialog::ConfirmDiscard { what, op } => {
                    dialog::head(ui, icons::ARROW_COUNTER_CLOCKWISE, tr("Discard the changes?"), None);
                    dialog::warning(ui, &tf!("{what} will be discarded permanently; this can't be undone.", what));
                    match dialog::foot(ui, &[(tr("Discard"), Kind::Danger, true)], false) {
                        Foot::Pick(_) => {
                            actions.push(Action::Op(op.clone()));
                            keep = false;
                        }
                        Foot::Cancel => keep = false,
                        Foot::None => {}
                    }
                }
                Dialog::Untrack(d) => keep = d.show(ui, actions),
                Dialog::ConfirmStop(op) => {
                    let skip = matches!(op, Op::RebaseSkip | Op::SequenceSkip);
                    let snap = self.tabs.iter().find(|t| t.id == tab_id).and_then(|t| t.snap.as_deref());
                    let committed = matches!(op, Op::SequenceAbort { .. }) && snap.and_then(|s| s.sequence.as_ref()).is_some_and(|s| s.committed);
                    let (title, what) = if committed {
                        (tr("Abort the operation?"), tr("You have made a commit since it stopped, so the commits made so far stay. Only the remaining ones are given up."))
                    } else if skip {
                        (tr("Skip this commit?"), tr("The commit is left out of the branch, and conflicts resolved for it are lost."))
                    } else {
                        (tr("Abort the operation?"), tr("Everything goes back to how it was before it started, and conflicts resolved so far are lost."))
                    };
                    dialog::head(ui, icons::WARNING, title, None);
                    dialog::warning(ui, what);
                    match dialog::foot(ui, &[(if skip { tr("Skip") } else { tr("Abort") }, Kind::Danger, !busy)], false) {
                        Foot::Pick(_) => {
                            actions.push(Action::Op(op.clone()));
                            keep = false;
                        }
                        Foot::Cancel => keep = false,
                        Foot::None => {}
                    }
                }
                Dialog::LeaveConflict { path, next } => {
                    dialog::head(ui, icons::WARNING, tr("Close without saving?"), Some(path));
                    dialog::warning(ui, tr("What you chose and typed for the conflicts in this file will be lost."));
                    match dialog::foot(ui, &[(tr("Close without saving"), Kind::Danger, true)], false) {
                        Foot::Pick(_) => {
                            // A finished clone may have opened its tab meanwhile.
                            if let Some(i) = self.tabs.iter().position(|t| t.id == tab_id) {
                                self.active = i;
                            }
                            actions.push(Action::DropConflict);
                            actions.extend(next.take().map(|a| *a));
                            keep = false;
                        }
                        Foot::Cancel => keep = false,
                        Foot::None => {}
                    }
                }
                Dialog::DiscardAll { backup } => {
                    dialog::head(ui, icons::TRASH, tr("Discard all changes?"), Some(tr("Staged, unstaged and untracked changes are discarded. Ignored files are kept.")));
                    ui.checkbox(backup, tr("Keep a backup in the stash list"));
                    ui.add_space(4.0);
                    if *backup {
                        ui.label(RichText::new(tr("Pop the stash to get them back.")).color(theme::c().text_dim));
                    } else {
                        dialog::warning(ui, tr("The changes are deleted permanently; this can't be undone."));
                    }
                    match dialog::foot(ui, &[(tr("Discard all"), Kind::Danger, true)], false) {
                        Foot::Pick(_) => {
                            let backup = backup.then(|| tr("Discarded changes").to_owned());
                            actions.push(Action::Op(Op::DiscardAll { backup }));
                            keep = false;
                        }
                        Foot::Cancel => keep = false,
                        Foot::None => {}
                    }
                }
                Dialog::ConfirmDeleteBranches { names, unpushed } => {
                    // The app decides: if the commits are on a remote nothing is lost; otherwise it warns and still
                    // deletes (Undo brings them back).
                    let title = match names.as_slice() {
                        [one] => tf!("Delete '{name}'?", name = one),
                        _ => tf!("Delete {n} branches?", n = names.len()),
                    };
                    dialog::head(ui, icons::TRASH, &title, None);
                    if names.len() > 1 {
                        egui::ScrollArea::vertical().max_height(160.0).show(ui, |ui| {
                            for n in names.iter() {
                                ui.label(RichText::new(format!("{}  {n}", icons::GIT_BRANCH)).color(theme::c().text_dim));
                            }
                        });
                        ui.add_space(6.0);
                    }
                    match unpushed {
                        Some(0) => {
                            ui.label(RichText::new(tr("Every commit is on a remote; nothing will be lost.")).color(theme::c().text_dim));
                        }
                        Some(n) => dialog::warning(ui, &tf!("{n} commits that aren't on any remote will be lost.", n)),
                        None => dialog::warning(ui, tr("Couldn't check whether its commits exist elsewhere.")),
                    }
                    let kind = if *unpushed == Some(0) { Kind::Primary } else { Kind::Danger };
                    match dialog::foot(ui, &[(tr("Delete"), kind, true)], false) {
                        Foot::Pick(_) => {
                            actions.push(Action::Op(Op::DeleteBranches(names.clone())));
                            keep = false;
                        }
                        Foot::Cancel => keep = false,
                        Foot::None => {}
                    }
                }
                Dialog::CleanupBranches(items) => {
                    let snap = self.tabs.iter().find(|t| t.id == tab_id).and_then(|t| t.snap.as_deref());
                    keep = cleanup_dialog(ui, items, snap, actions);
                }
                Dialog::LostCommits(state) => {
                    let snap = self.tabs.iter().find(|t| t.id == tab_id).and_then(|t| t.snap.as_deref());
                    keep = crate::lost_commits::show(ui, state, snap, actions);
                }
                Dialog::Containing(d) => {
                    let snap = self.tabs.iter().find(|t| t.id == tab_id).and_then(|t| t.snap.as_deref());
                    keep = d.show(ui, snap, actions);
                }
                Dialog::TagDetails(d) => keep = d.show(ui, &mut self.avatars, actions),
                Dialog::InteractiveRebase { onto, items } => {
                    keep = interactive_rebase_dialog(ui, onto, items, actions);
                }
                Dialog::SquashMerge(d) => {
                    let snap = self.tabs.iter().find(|t| t.id == tab_id).and_then(|t| t.snap.as_deref());
                    keep = d.show(ui, snap, busy, actions);
                }
                Dialog::ReopenConflicts(d) => {
                    let snap = self.tabs.iter().find(|t| t.id == tab_id).and_then(|t| t.snap.as_deref());
                    keep = d.show(ui, snap, busy, actions);
                }
                Dialog::RevertMerge(r) => keep = r.show(ui, actions),
                Dialog::ApplyPatch(patch) => {
                    let snap = self.tabs.iter().find(|t| t.id == tab_id).and_then(|t| t.snap.as_deref());
                    keep = crate::patch::show(ui, patch, snap, actions);
                }
                Dialog::ChangeAuthor(d) => keep = d.show(ui, actions),
                Dialog::DropCommits(d) => keep = d.show(ui, has_wip, actions),
                Dialog::MoveCommits(d) => {
                    let snap = self.tabs.iter().find(|t| t.id == tab_id).and_then(|t| t.snap.as_deref());
                    keep = d.show(ui, snap, actions);
                }
                Dialog::UpstreamReset(info) => {
                    let snap = self.tabs.iter().find(|t| t.id == tab_id).and_then(|t| t.snap.as_deref());
                    keep = crate::reset_upstream::show(ui, info, snap, actions);
                }
                Dialog::CreatePr { head, base, title, body, sending } => {
                    dialog::head(ui, icons::GIT_PULL_REQUEST, tr("Create pull request"), Some(&format!("{head}  →  {base}")));
                    let bases: Vec<String> = self
                        .tabs
                        .iter()
                        .find(|t| t.id == tab_id)
                        .and_then(|t| t.snap.as_ref())
                        .and_then(|s| {
                            let prefix = format!("{}/", hosting::primary(s)?.0);
                            Some(s.branches.iter().filter_map(|b| b.name.strip_prefix(&prefix).map(str::to_owned)).collect())
                        })
                        .unwrap_or_default();
                    egui::Grid::new("pr_dialog").num_columns(2).spacing(vec2(10.0, 8.0)).show(ui, |ui| {
                        ui.label(tr("Base"));
                        egui::ComboBox::from_id_salt("pr_base").width(240.0).selected_text(base.as_str()).show_ui(ui, |ui| {
                            for b in &bases {
                                ui.selectable_value(base, b.clone(), b);
                            }
                        });
                        ui.end_row();
                        ui.label(tr("Title"));
                        let field = ui.add(TextEdit::singleline(title).desired_width(400.0));
                        if ui.memory(|m| m.focused().is_none()) && !egui::Popup::is_any_open(ui.ctx()) {
                            field.request_focus();
                        }
                        ui.end_row();
                        ui.label(tr("Description"));
                        ui.add(TextEdit::multiline(body).desired_rows(6).desired_width(400.0));
                        ui.end_row();
                    });
                    ui.add_space(4.0);
                    ui.label(RichText::new(tr("The branch must be pushed first.")).small().color(theme::c().text_dim));
                    if *sending {
                        ui.horizontal(|ui| {
                            ui.spinner();
                            ui.label(tr("Sending…"));
                        });
                    }
                    match dialog::foot(ui, &[(tr("Create PR"), Kind::Primary, !*sending && !title.trim().is_empty())], false) {
                        Foot::Pick(_) => {
                            *sending = true;
                            submit_pr = Some((head.clone(), base.clone(), title.clone(), body.clone()));
                        }
                        Foot::Cancel => keep = false,
                        Foot::None => {}
                    }
                }
                Dialog::Behind { behind, never } => {
                    keep = rebase_guard::reminder(ui, behind, never, has_wip, actions);
                }
                Dialog::CheckedOp { op, check } => {
                    keep = rebase_guard::question(ui, op, check, has_wip, &mut self.avatars, actions);
                }
                Dialog::MergePreview(d) => {
                    let snap = self.tabs.iter().find(|t| t.id == tab_id).and_then(|t| t.snap.as_deref());
                    keep = d.show(ui, snap, actions);
                }
                Dialog::Clone { url, parent, pick } => {
                    dialog::head(ui, icons::CLOUD_ARROW_DOWN, tr("Clone repo"), Some(tr("Private repos use the active profile's token or SSH key.")));
                    egui::Grid::new("clone_dialog").num_columns(2).spacing(vec2(10.0, 8.0)).show(ui, |ui| {
                        clone_ask = pick.rows(ui, &accounts, url);
                        ui.label(tr("URL"));
                        let field = ui.add(TextEdit::singleline(url).hint_text("https://bitbucket.org/workspace/repo.git").desired_width(400.0));
                        if ui.memory(|m| m.focused().is_none()) && !egui::Popup::is_any_open(ui.ctx()) {
                            field.request_focus();
                        }
                        ui.end_row();
                        ui.label(tr("Folder"));
                        ui.horizontal(|ui| {
                            ui.add(TextEdit::singleline(parent).desired_width(330.0));
                            if ui.button(tr("Choose…")).clicked()
                                && let Some(d) = system::pick_folder(tr("Target folder"))
                            {
                                *parent = d.to_string_lossy().into_owned();
                            }
                        });
                        ui.end_row();
                    });
                    pick.problem(ui);
                    let clone_url = hosting::clone_url(url);
                    let name = gc_git::repo_dir_name(&clone_url);
                    let dest = Path::new(parent.as_str()).join(&name);
                    let exists = !name.is_empty() && dest.exists();
                    let parent_ok = Path::new(parent.as_str()).is_dir();
                    let note = if !parent_ok { tr("Folder not found").to_owned() } else if exists { tf!("{path} already exists", path = dest.display()) } else { tf!("Target: {path}", path = dest.display()) };
                    ui.add_space(4.0);
                    ui.label(RichText::new(note).small().color(if exists || !parent_ok { theme::c().red } else { theme::c().text_dim }));
                    let ok = !name.is_empty() && !exists && parent_ok;
                    match dialog::foot(ui, &[(tr("Clone"), Kind::Primary, ok)], !list_open && !egui::Popup::is_any_open(ui.ctx())) {
                        Foot::Pick(_) => {
                            submit_clone = Some((clone_url, name, Cloning { run: Arc::default(), url: url.clone(), parent: parent.clone(), dest }));
                            keep = false;
                        }
                        Foot::Cancel => keep = false,
                        Foot::None => {}
                    }
                }
                Dialog::ImportGitKraken(items) => {
                    dialog::head(
                        ui,
                        icons::ARROW_SQUARE_OUT,
                        tr("Import from GitKraken"),
                        Some(tr("The chosen profile's open tabs and Recent list are replaced with GitKraken's; its git name/email is taken too if empty. Tokens aren't imported.")),
                    );
                    ui.set_min_width(560.0);
                    egui::Grid::new("gk_import").num_columns(2).min_col_width(240.0).spacing(vec2(16.0, 8.0)).show(ui, |ui| {
                        for (n, (gk, target)) in items.iter_mut().enumerate() {
                            ui.vertical(|ui| {
                                ui.label(RichText::new(&gk.name).strong());
                                ui.label(RichText::new(tf!("{tabs} tabs · {repos} repos", tabs = gk.tabs.len(), repos = gk.recent.len())).small().color(theme::c().text_dim));
                            });
                            let label = |t: ImportTarget| match t {
                                ImportTarget::Skip => tr("Skip").to_owned(),
                                ImportTarget::Existing(i) => format!("→ {}", profile_names[i]),
                                ImportTarget::New => format!("→ {}", tr("New profile")),
                            };
                            egui::ComboBox::from_id_salt(("gk_target", n)).width(180.0).selected_text(label(*target)).show_ui(ui, |ui| {
                                let options = std::iter::once(ImportTarget::Skip)
                                    .chain((0..profile_names.len()).map(ImportTarget::Existing))
                                    .chain(std::iter::once(ImportTarget::New));
                                for t in options {
                                    ui.selectable_value(target, t, label(t));
                                }
                            });
                            ui.end_row();
                        }
                    });
                    let any = items.iter().any(|(_, t)| *t != ImportTarget::Skip);
                    match dialog::foot(ui, &[(tr("Import"), Kind::Primary, any)], false) {
                        Foot::Pick(_) => {
                            finish_import = Some(items.clone());
                            keep = false;
                        }
                        Foot::Cancel => keep = false,
                        Foot::None => {}
                    }
                }
                Dialog::Update { version, notes } => {
                    dialog::head(
                        ui,
                        icons::ARROW_CIRCLE_UP,
                        &tf!("Update to v{version}?", version),
                        Some(tr("The update is downloaded, its signature verified, then installed; GitCachalot restarts.")),
                    );
                    if !notes.trim().is_empty() {
                        egui::ScrollArea::vertical().max_height(200.0).show(ui, |ui| {
                            ui.label(RichText::new(notes.as_str()).color(theme::c().text_dim));
                        });
                    }
                    if busy {
                        dialog::warning(ui, tr("Wait for the running git operation to finish."));
                    }
                    match dialog::foot(ui, &[(tr("Update now"), Kind::Primary, !busy)], false) {
                        Foot::Pick(_) => {
                            start_update = true;
                            keep = false;
                        }
                        Foot::Cancel => keep = false,
                        Foot::None => {}
                    }
                }
                Dialog::Workspace { edit, name, folder, all_profiles } => {
                    let title = if edit.is_some() { tr("Edit workspace") } else { tr("New workspace") };
                    dialog::head(ui, icons::FOLDER, title, Some(tr("The repos inside the folder (up to two levels deep) are listed on the start page automatically.")));
                    egui::Grid::new("ws_dialog").num_columns(2).spacing(vec2(10.0, 8.0)).show(ui, |ui| {
                        ui.label(tr("Name"));
                        ui.add(TextEdit::singleline(name).hint_text(tr("e.g. Work, OpenSource")).desired_width(360.0));
                        ui.end_row();
                        ui.label(tr("Folder"));
                        ui.horizontal(|ui| {
                            ui.add(TextEdit::singleline(folder).desired_width(290.0));
                            if ui.button(tr("Choose…")).clicked()
                                && let Some(d) = system::pick_folder(tr("Workspace folder"))
                            {
                                *folder = d.to_string_lossy().into_owned();
                            }
                        });
                        ui.end_row();
                        ui.label(tr("Visible in"));
                        ui.vertical(|ui| {
                            let active = self.config.profile().name.clone();
                            ui.radio_value(all_profiles, false, tf!("Only this profile ({profile})", profile = active));
                            ui.radio_value(all_profiles, true, tr("All profiles"));
                        });
                        ui.end_row();
                    });
                    let dir_ok = Path::new(folder.trim()).is_dir();
                    if !folder.trim().is_empty() && !dir_ok {
                        ui.label(RichText::new(tr("Folder not found")).small().color(theme::c().red));
                    }
                    let ok = dir_ok && !name.trim().is_empty();
                    match dialog::foot(ui, &[(if edit.is_some() { tr("Save") } else { tr("Create") }, Kind::Primary, ok)], true) {
                        Foot::Pick(_) => {
                            save_ws = Some((*edit, name.trim().to_owned(), PathBuf::from(folder.trim()), *all_profiles));
                            keep = false;
                        }
                        Foot::Cancel => keep = false,
                        Foot::None => {}
                    }
                }
            }
        });
        if modal.should_close() && !list_open {
            keep = false;
        }
        match clone_ask {
            Some(clone_picker::Ask::Load { host, workspace, session }) => self.load_clone_choices(ctx, host, workspace, session),
            Some(clone_picker::Ask::Connect) => {
                if let Dialog::Clone { url, parent, .. } = &dialog {
                    self.sign_in_to_clone(CloneWaiting { host: None, url: url.clone(), parent: parent.clone() });
                }
                keep = false;
            }
            None => {}
        }
        if keep {
            self.dialog = Some((tab_id, dialog));
        } else if let Dialog::Behind { behind, never } = &dialog
            && let Some(t) = self.tabs.iter().find(|t| t.id == tab_id)
            && let Some(snap) = &t.snap
        {
            rebase_guard::remember(&mut self.config.rebase_asked, &t.path.to_string_lossy(), behind, *never, &rebase_guard::today(), snap);
            self.save_config();
        }
        if start_update {
            self.install_update(ctx);
        }
        if let Some(items) = finish_import {
            self.finish_gitkraken_import(ctx, items);
        }
        if let Some((url, name, cloning)) = submit_clone {
            // For these the app has its own sign-in; the window of git's credential manager would bypass the profile.
            let env = GitEnv { background: hosting::web_host(&url).is_some(), ..self.git_env() };
            let (parent, run, repaint) = (PathBuf::from(&cloning.parent), cloning.run.clone(), ctx.clone());
            self.cloning = Some(cloning);
            self.spawn(ctx, move || {
                Msg::Cloned(gc_git::clone_repo(&parent, &env, &url, &name, &run, move || repaint.request_repaint()).map_err(|e| e.message))
            });
        }
        if let Some((head, base, title, body)) = submit_pr {
            self.submit_pr(ctx, tab_id, head, base, title, body);
        }
        if let Some((edit, name, folder, all)) = save_ws {
            let profile = (!all).then(|| self.config.profile().id.clone());
            match edit.and_then(|i| self.config.workspaces.get_mut(i)) {
                Some(w) => {
                    let rescan = w.folder != folder;
                    (w.name, w.folder, w.profile) = (name, folder.clone(), profile);
                    if rescan {
                        self.scan_folder(ctx, folder);
                    }
                }
                None => {
                    self.config.workspaces.push(Workspace { name, folder: folder.clone(), profile, collapsed: false });
                    self.scan_folder(ctx, folder);
                }
            }
            self.save_config();
        }
    }

    /// The services the active profile is connected to, with the account's name.
    fn accounts(&mut self) -> Vec<(Host, String)> {
        let github = self.has_token(&self.config.profile().id.clone());
        let p = self.config.profile();
        let mut out = Vec::new();
        if github {
            out.push((Host::GitHub, if p.github_user.is_empty() { Host::GitHub.label().into() } else { format!("@{}", p.github_user) }));
        }
        if p.has_bitbucket() {
            out.push((Host::Bitbucket, if p.bitbucket_name.is_empty() { p.bitbucket_email.clone() } else { p.bitbucket_name.clone() }));
        }
        out
    }

    fn load_clone_choices(&mut self, ctx: &egui::Context, host: Host, workspace: Option<String>, session: Weak<()>) {
        let p = self.config.profile();
        let (id, user, email) = (p.id.clone(), p.github_user.clone(), p.bitbucket_email.clone());
        self.spawn(ctx, move || {
            let result = oauth::access(host, &id).and_then(|token| {
                let token = token.ok_or(tr("This profile has no saved token"))?;
                clone_picker::load(host, &token, &user, &email, workspace.as_deref(), &session)
            });
            Msg::CloneChoices { session, result }
        });
    }

    fn load_prs(&mut self, ctx: &egui::Context, i: usize) {
        let t = &mut self.tabs[i];
        t.pr_generation += 1;
        let (tab, generation) = (t.id, t.pr_generation);
        let Some((host, owner, repo)) = t.snap.as_deref().and_then(hosting::repository) else {
            t.prs = Arc::default();
            t.prs_error = None;
            return;
        };
        let p = self.config.profile();
        let (id, email) = (p.id.clone(), p.bitbucket_email.clone());
        let connected = p.has_bitbucket();
        self.spawn(ctx, move || {
            let result = if host == Host::Bitbucket && !connected { Ok(None) } else { oauth::access(host, &id) }
                .and_then(|token| match host {
                    Host::GitHub => github::list_prs(token.as_deref(), &owner, &repo),
                    Host::Bitbucket => bitbucket::list_prs(&email, token.as_deref(), &owner, &repo),
                });
            Msg::Prs { tab, generation, result }
        });
    }

    fn submit_pr(&mut self, ctx: &egui::Context, tab_id: u64, head: String, base: String, title: String, body: String) {
        let remote = self.tab_index(tab_id).and_then(|i| self.tabs[i].snap.as_deref()).and_then(hosting::repository);
        let fail = |app: &mut Self, msg: &str| {
            app.status = Some((msg.into(), true));
            if let Some((_, Dialog::CreatePr { sending, .. })) = &mut app.dialog {
                *sending = false;
            }
        };
        let Some((host, owner, repo)) = remote else { return fail(self, tr("Unsupported pull request remote")) };
        let p = self.config.profile();
        let (id, email) = (p.id.clone(), p.bitbucket_email.clone());
        let connected = p.has_bitbucket();
        self.spawn(ctx, move || Msg::Pr(oauth::access(host, &id).and_then(|token| {
            let token = token.filter(|_| host == Host::GitHub || connected).ok_or(match host {
                Host::GitHub => tr("Enter a GitHub token in the profile settings"),
                Host::Bitbucket => tr("Connect Bitbucket Cloud in Integrations."),
            })?;
            let req = PrRequest { token, owner, repo, head, base, title, body };
            match host {
                Host::GitHub => github::create_pr(&req),
                Host::Bitbucket => bitbucket::create_pr(&email, &req),
            }
        })));
    }
}

impl eframe::App for GcApp {
    // A minimized window still runs logic, but may skip ui until restored.
    fn logic(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.handle_messages(ctx);
        self.auto_fetch(ctx);
        if ctx.input(|i| i.viewport().close_requested())
            && let Some(i) = self.unsaved_conflict()
        {
            ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
            ctx.send_viewport_cmd(egui::ViewportCommand::Minimized(false));
            ctx.send_viewport_cmd(egui::ViewportCommand::Focus);
            self.ask_about_conflict(ctx, i, Action::Quit);
        }
    }

    fn on_exit(&mut self) {
        self.keep_drafts();
    }

    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        graphics::drawn(&ctx);

        // The actual refresh comes from the file watcher; returning to the window and F5 remain as a fallback.
        let focused = ctx.input(|i| i.viewport().focused.unwrap_or(true));
        let refresh = (focused && !self.was_focused) || ctx.input(|i| i.key_pressed(egui::Key::F5));
        if self.was_focused && !focused {
            // In case the app doesn't get to close normally.
            self.keep_drafts();
        }
        self.was_focused = focused;
        // Skipped while loading: at startup the window gaining focus made the repository load twice.
        if refresh && !self.tabs.is_empty() && !self.start_active && !self.tabs[self.active].loading {
            self.reload(&ctx, self.active);
        }

        if self.welcome {
            if crate::welcome::show(ui, &mut self.config) {
                self.welcome = false;
                self.save_config();
            }
            return;
        }

        let mut actions = Vec::new();
        self.tab_bar(ui, &ctx);
        if self.settings.is_none() {
            // Left through a tab: the user went on with something else.
            self.clone_waiting = None;
        }
        if let Some(mut page) = self.settings.take() {
            self.status_bar(ui);
            let id = self.config.profiles[page.profile.min(self.config.profiles.len() - 1)].id.clone();
            let has_token = self.has_token(&id);
            let classic = self.config.ui.classic_graph;
            let out = settings::show(ui, &mut page, &mut self.config, has_token);
            if self.config.ui.classic_graph != classic {
                // Row heights differ. Bring the selected commit back into view.
                for tab in &mut self.tabs {
                    tab.scroll_to = tab.selected.and_then(|id| tab.snap.as_ref()?.index_of.get(&id).copied());
                }
            }
            self.settings = Some(page);
            for a in out {
                self.settings_action(&ctx, a);
            }
            self.dialogs(&ctx, &mut actions);
            // The restart button below asks about an unsaved conflict here too.
            for a in actions {
                self.apply(&ctx, a);
            }
            return;
        }
        if self.tabs.is_empty() || self.start_active {
            self.status_bar(ui);
            if ctx.input(|i| i.modifiers.command && i.modifiers.alt && i.key_pressed(egui::Key::F)) {
                self.start_focus = true;
            }
            self.scan_workspaces(&ctx, false);
            let (mut search, mut focus) = (std::mem::take(&mut self.start_search), self.start_focus);
            let open_tabs: Vec<PathBuf> = self.tabs.iter().map(RepoTab::workdir).collect();
            let workspaces = self
                .visible_workspaces()
                .map(|(index, ws)| WsView {
                    index,
                    ws,
                    repos: if self.ws_scanning.contains(&ws.folder) && !self.ws_repos.contains_key(&ws.folder) {
                        None
                    } else {
                        Some(self.ws_repos.get(&ws.folder).map_or(&[][..], Vec::as_slice))
                    },
                    scope: match &ws.profile {
                        None => tr("All profiles").into(),
                        Some(_) => self.config.profile().name.clone(),
                    },
                })
                .collect();
            let cx = StartCtx {
                recent: &self.config.profile().recent_repos,
                workspaces,
                open_tabs: &open_tabs,
                gitkraken_found: gk_import::data_dir().is_some(),
            };
            let mut start = None;
            egui::CentralPanel::default().frame(Frame::NONE.fill(theme::c().bg)).show(ui, |ui| {
                start = start_page::show(ui, &cx, &mut search, &mut focus);
            });
            (self.start_search, self.start_focus) = (search, focus);
            if let Some(a) = start {
                self.start_action(&ctx, a);
            }
            self.dialogs(&ctx, &mut actions);
            return;
        }
        let i = self.active;
        // Ctrl+Z / Ctrl+Y (Ctrl+Shift+Z): while a text box has focus, let the text's own undo work.
        // An open dialog asked about the repo as it is now.
        if self.dialog.is_none() && ctx.memory(|m| m.focused().is_none()) {
            let (z, y) = ctx.input(|i| (i.modifiers.command && i.key_pressed(egui::Key::Z), i.modifiers.command && i.key_pressed(egui::Key::Y)));
            let shift = ctx.input(|i| i.modifiers.shift);
            if z || y {
                actions.push(if z && !shift { Action::Undo } else { Action::Redo });
            }
        }
        // Ctrl+F: find in the open diff, otherwise commit search. A conflict view stays as it is.
        if self.dialog.is_none() && ctx.input(|i| i.modifiers.command && !i.modifiers.alt && i.key_pressed(egui::Key::F)) {
            let t = &mut self.tabs[i];
            match &mut t.diff {
                Some(dv) if t.conflict.is_none() => dv.open_search(),
                _ => actions.push(Action::Search),
            }
        }
        // Like commit search, the branch filter closes a diff, which hides the sidebar; a conflict stays.
        if self.dialog.is_none() && ctx.input(|i| i.modifiers.command && i.modifiers.alt && i.key_pressed(egui::Key::F)) {
            let t = &mut self.tabs[i];
            if t.conflict.is_none() {
                t.diff = None;
                t.ui.focus_filter = true;
            }
        }
        // Ctrl+B: switch to another branch.
        let ctrl_b = |i: &egui::InputState| i.modifiers.command && !i.modifiers.alt && !i.modifiers.shift && i.key_pressed(egui::Key::B);
        if self.dialog.is_none() && self.cloning.is_none() && can_switch_branch(&self.tabs[i]) && !egui::Popup::is_any_open(&ctx) && ctx.input(ctrl_b) {
            actions.push(Action::Dialog(Dialog::SwitchBranch(SwitchBranch::default())));
        }
        if self.tabs[i].snap.is_none() && !self.tabs[i].loading && self.tabs[i].error.is_none() {
            self.reload(&ctx, i);
        }

        self.toolbar(ui, &mut actions);
        self.banner(ui, &mut actions);
        self.status_bar(ui);

        let id = self.config.profile().id.clone();
        let profile = self.has_token(&id).then_some(id);
        let github = self.tabs[i].snap.as_ref().and_then(|s| {
            let (_, url) = hosting::primary(s)?;
            github::parse_github(url)
        });
        self.avatars.set_context(github, profile);
        self.avatars.poll();
        let win_w = ui.available_width();
        let content = ui.available_rect_before_wrap();
        if let Some((text, since)) = self.tabs[i].overlay {
            loading_overlay(&ctx, content, text, since);
        }
        let tab = &mut self.tabs[i];
        match tab.snap.clone() {
            None => {
                egui::CentralPanel::default().show(ui, |ui| match &tab.error {
                    Some(e) => open_failed(ui, &tab.path, e, !tab.loading, &mut actions),
                    None => drop(ui.centered_and_justified(|ui| ui.spinner())),
                });
            }
            Some(snap) => {
                let expanded = tab.diff.as_ref().is_some_and(|dv| dv.expanded);
                let hide_tree = tab.diff.is_some() || tab.conflict.is_some();
                egui::Panel::left("sidebar")
                    .resizable(true)
                    .default_size(242.0)
                    .size_range(180.0..=(win_w * 0.3).max(200.0))
                    .frame(Frame::NONE.fill(theme::c().panel))
                    .show_collapsible(ui, &mut !hide_tree, |ui| sidebar::show(ui, &snap, &tab.prs, tab.prs_error.as_deref(), tab.remote_status.failing(&snap.remotes), tab.selected, &mut tab.ui, &mut actions));
                egui::Panel::right("details")
                    .resizable(true)
                    .default_size(360.0)
                    .size_range(320.0..=(win_w * 0.5).max(340.0))
                    .frame(Frame::NONE.fill(theme::c().panel).inner_margin(Margin::symmetric(10, 0)))
                    .show_collapsible(ui, &mut !expanded, |ui| panel::show(ui, tab, &snap, self.config.profile(), &mut self.avatars, &mut actions));
                egui::CentralPanel::default().frame(Frame::NONE.fill(theme::c().bg)).show(ui, |ui| {
                    if let Some(cv) = tab.conflict.as_mut() {
                        conflict_view::show(ui, cv, &mut actions);
                    } else if let Some(dv) = tab.diff.as_mut() {
                        diff_view::show(ui, dv, &mut actions);
                    } else {
                        commit_search::show(ui, &snap, tab, &mut actions);
                        if snap.commits.is_empty() {
                            let hint = tr("No commits yet. Add files to the repo folder; they will show up here for the first commit.");
                            ui.centered_and_justified(|ui| ui.label(RichText::new(hint).color(theme::c().text_dim)));
                            return;
                        }
                        let before = self.config.ui.graph_columns;
                        let widths = &mut self.config.ui.graph_columns;
                        if self.config.ui.classic_graph {
                            graph_view::show(ui, &snap, tab.selected, &tab.multi, &tab.ui.summary, &mut tab.scroll_to, tab.keep_in_view.take(), tab.search.as_ref(), &mut tab.authors, widths, &mut self.avatars, &mut actions);
                        } else {
                            graph_view::modern::show(ui, &snap, tab, widths, &mut self.avatars, &mut actions);
                        }
                        // Saved when the drag ends (sync_ui_state).
                        if self.config.ui.graph_columns != before {
                            self.ui_unsaved = true;
                        }
                    }
                });
            }
        }

        // The dragged branch or section is shown as a label next to the pointer.
        let dragged = egui::DragAndDrop::payload::<DragBranch>(&ctx)
            .map(|b| format!("{}  {}", icons::GIT_BRANCH, b.name))
            .or_else(|| egui::DragAndDrop::payload::<DragSection>(&ctx).map(|s| format!("{}  {}", s.icon, s.title)));
        if let Some(label) = dragged
            && let Some(pos) = ctx.pointer_latest_pos()
        {
            let painter = ctx.layer_painter(egui::LayerId::new(egui::Order::Tooltip, egui::Id::unique("drag_label")));
            let galley = painter.layout_no_wrap(label, egui::FontId::proportional(13.0), Color32::WHITE);
            let rect = egui::Rect::from_min_size(pos + vec2(16.0, 6.0), galley.size()).expand2(vec2(8.0, 4.0));
            painter.rect_filled(rect, 4.0, theme::c().accent.gamma_multiply(0.9));
            painter.galley(rect.min + vec2(8.0, 4.0), galley, Color32::WHITE);
            ctx.set_cursor_icon(egui::CursorIcon::Grabbing);
        }
        if self.dialog.is_none() {
            actions.extend(arrow_keys::action(&ctx, &mut self.tabs[i]));
        }
        self.open_waiting_dialog(&ctx, focused);
        self.dialogs(&ctx, &mut actions);
        for a in actions {
            self.apply(&ctx, a);
        }
        self.sync_ui_state(ctx.input(|i| i.pointer.any_down()));
    }
}

/// The page of a tab whose repository can't be opened.
fn open_failed(ui: &mut egui::Ui, path: &Path, error: &str, can_retry: bool, actions: &mut Vec<Action>) {
    ui.add_space(ui.available_height() * 0.25);
    ui.vertical_centered(|ui| {
        ui.set_max_width(620.0);
        ui.label(RichText::new(icons::WARNING_CIRCLE).size(34.0).color(theme::c().red));
        ui.label(RichText::new(tf!("Couldn't open the repo: {e}", e = error)).color(theme::c().text));
        let path = path.to_string_lossy();
        // Git's message often names the folder already.
        if !error.contains(&*path) {
            ui.label(RichText::new(path).color(theme::c().text_dim));
        }
        ui.add_space(12.0);
        if ui.add_enabled(can_retry, egui::Button::new(tr("Try again"))).clicked() {
            actions.push(Action::Reload);
        }
        if ui.button(tr("Close tab")).clicked() {
            actions.push(Action::CloseTab);
        }
    });
}

fn refresh_failed(error: &str) -> String {
    format!("{}\n{error}", tr("Couldn't refresh the repo; what you see may be out of date."))
}

/// Ends the merge, rebase… in progress, or a commit of it, without its result.
fn stops_operation(op: &Op) -> bool {
    matches!(op, Op::RebaseAbort | Op::RebaseSkip | Op::MergeAbort | Op::SequenceSkip | Op::SequenceAbort { .. })
}

/// Actions that put something else in place of the conflict view.
fn leaves_conflict(action: &Action) -> bool {
    matches!(action, Action::CloseConflict | Action::OpenConflict(_) | Action::OpenDiff { .. } | Action::Select(_) | Action::SelectMore { .. } | Action::Reveal(_))
}

fn is_conflicted(snap: &RepoSnapshot, path: &str) -> bool {
    snap.unstaged.iter().any(|f| f.change == gc_git::Change::Conflicted && f.path == path)
}

fn has_local_branch(snap: &RepoSnapshot, name: &str) -> bool {
    snap.branches.iter().any(|b| b.remote.is_none() && b.name == name)
}

/// What the running clone is doing, and the button that stops it. Esc and a click outside do nothing, so that a long
/// download isn't lost by accident.
fn clone_progress(ui: &mut egui::Ui, c: &Cloning) {
    let name = c.dest.file_name().unwrap_or_default().to_string_lossy();
    dialog::head(ui, icons::CLOUD_ARROW_DOWN, &tf!("Cloning {name}", name), Some(&tf!("Target: {path}", path = c.dest.display())));
    let canceling = c.run.canceled();
    let progress = c.run.progress().filter(|_| !canceling);
    ui.horizontal(|ui| {
        ui.spinner();
        ui.label(match &progress {
            _ if canceling => tr("Stopping the clone and removing what was downloaded…"),
            None => tr("Cloning…"),
            Some(p) => match p.phase {
                gc_git::ClonePhase::Receiving => tr("Downloading…"),
                gc_git::ClonePhase::Resolving => tr("Processing what was downloaded…"),
                gc_git::ClonePhase::CheckingOut => tr("Writing the files…"),
            },
        });
    });
    if let Some(p) = progress {
        let detail = if p.detail.is_empty() { String::new() } else { format!("   ·   {}", p.detail) };
        ui.add(egui::ProgressBar::new(f32::from(p.percent) / 100.0).text(format!("{}%{detail}", p.percent)));
    }
    if !canceling && matches!(dialog::foot(ui, &[], false), Foot::Cancel) {
        c.run.cancel();
    }
}

/// Translates the whole message, or only its first line when the rest is data (a path).
pub fn tr_error(message: &str) -> String {
    let whole = tr(message);
    match message.split_once('\n') {
        Some((head, rest)) if whole == message => format!("{}\n{rest}", tr(head)),
        _ => whole.to_owned(),
    }
}

/// A full commit SHA cut to its short form; a branch name stays as it is.
fn short_sha(name: &str) -> &str {
    if name.len() == 40 && name.bytes().all(|b| b.is_ascii_hexdigit()) { &name[..7] } else { name }
}

/// Name of the operation as shown in the interface (status bar, notification, Undo list).
fn op_label(op: &Op) -> String {
    match op {
        Op::WithoutHooks { op, .. } => op_label(op),
        Op::Fetch => tr("Fetch").into(),
        Op::FetchRemote(name) => tf!("Fetch {remote}", remote = name),
        Op::AddRemote { name, .. } => tf!("Add remote: {name}", name),
        Op::EditRemote { name, .. } => tf!("Edit remote: {name}", name),
        Op::RemoveRemote(name) => tf!("Remove remote: {name}", name),
        Op::Pull { rebase: true } => tr("Pull (rebase)").into(),
        Op::Pull { .. } => tr("Pull").into(),
        Op::Push { force: true, .. } => tr("Force push").into(),
        Op::Push { .. } => tr("Push").into(),
        Op::UpdateBranch(name) => tf!("Pull {branch}", branch = name),
        Op::UpdateBranches => tr("Update all other branches").into(),
        Op::PushBranch(name) => tf!("Push {branch}", branch = name),
        Op::PushUpTo { id, .. } => tf!("Push up to {sha}", sha = short(*id)),
        Op::Checkout(b) | Op::CheckoutRemote(b) | Op::CheckoutPullRequest { branch: b, .. } => tf!("Checkout {branch}", branch = b),
        Op::CheckoutDetached(id) => tf!("Checkout {branch}", branch = short(*id)),
        Op::CreateBranch { name, .. } => tf!("Create branch: {name}", name),
        Op::DeleteBranches(names) => match names.as_slice() {
            [one] => tf!("Delete branch: {name}", name = one),
            _ => tf!("Delete {n} branches", n = names.len()),
        },
        Op::CreateTag { name, .. } => tf!("Create tag: {name}", name),
        Op::PushTag { name, .. } => tf!("Push tag: {name}", name),
        Op::DeleteTag { name, .. } => tf!("Delete tag: {name}", name),
        Op::RenameBranch(r) => tf!("Rename branch: {from} → {to}", from = r.from, to = r.to),
        Op::SetUpstream { branch, upstream: Some(up) } => tf!("Set upstream: {branch} → {upstream}", branch, upstream = upstream::plain(up)),
        Op::SetUpstream { branch, upstream: None } => tf!("Stop tracking: {branch}", branch),
        Op::Merge(b) => tf!("Merge {branch}", branch = b),
        Op::FastForward(b) => tf!("Fast-forward to {branch}", branch = b),
        Op::SquashMerge { name, .. } => tf!("Squash merge {branch}", branch = name),
        Op::Rebase(b) => tf!("Rebase onto {branch}", branch = short_sha(b)),
        Op::CheckoutAndMerge { target, source } => tf!("Merge {from} into {into}", from = source, into = target),
        Op::RebaseBranch { branch, onto } => tf!("Rebase {branch} onto {onto}", branch, onto),
        Op::InteractiveRebase { onto, .. } => tf!("Interactive rebase onto {onto}", onto = short_sha(onto)),
        Op::RebaseContinue => tr("Rebase continue").into(),
        Op::RebaseSkip => tr("Rebase skip").into(),
        Op::RebaseAbort => tr("Rebase abort").into(),
        Op::MergeContinue => tr("Commit merge").into(),
        Op::MergeAbort => tr("Merge abort").into(),
        Op::DeleteRemoteBranch { remote, branch, .. } => tf!("Delete branch: {name}", name = format!("{remote}/{branch}")),
        Op::CherryPick(ids) => match ids.as_slice() {
            [one] => tf!("Cherry-pick {sha}", sha = short(*one)),
            _ => tf!("Cherry-pick {n} commits", n = ids.len()),
        },
        Op::Revert(ids) => match ids.as_slice() {
            [one] => tf!("Revert {sha}", sha = short(*one)),
            _ => tf!("Revert {n} commits", n = ids.len()),
        },
        Op::SequenceContinue { revert: true } => tr("Revert continue").into(),
        Op::SequenceContinue { .. } => tr("Cherry-pick continue").into(),
        Op::SequenceSkip => tr("Skip").into(),
        Op::RevertMerge { id, .. } => tf!("Revert merge {sha}", sha = short(*id)),
        Op::SequenceAbort { .. } => tr("Abort").into(),
        Op::Reset { to, mode } => {
            let mode = match mode {
                ResetMode::Soft => "soft",
                ResetMode::Mixed => "mixed",
                ResetMode::Hard => "hard",
            };
            tf!("Reset ({mode}) to {sha}", mode, sha = short(*to))
        }
        Op::ResetToUpstream { branch, upstream: up, .. } => tf!("Reset {branch} to {upstream}", branch, upstream = upstream::plain(up)),
        Op::Stage(_) | Op::StageAll | Op::ApplyPatch { cached: true, reverse: false, .. } => tr("Stage").into(),
        Op::Unstage(_) | Op::UnstageAll | Op::ApplyPatch { cached: true, .. } => tr("Unstage").into(),
        Op::SavePatch { to, .. } => tf!("Save patch: {name}", name = to.file_name().unwrap_or_default().to_string_lossy()),
        Op::ApplyPatchFile(patch) => tf!("Apply patch: {name}", name = patch.name),
        Op::TakeSide { ours: true, .. } => tr("Took ours").into(),
        Op::TakeSide { .. } => tr("Took theirs").into(),
        Op::ReopenConflicts(_) => tr("Bring back conflicts").into(),
        Op::ApplyPatch { .. } | Op::Discard { .. } | Op::DiscardFiles { .. } => tr("Discard").into(),
        Op::DiscardAll { .. } => tr("Discard all").into(),
        Op::Commit { amend: true, .. } => tr("Amend").into(),
        Op::RewordHead(_) => tr("Edit commit message").into(),
        Op::Commit { .. } => tr("Commit").into(),
        Op::AddToCommit(id) => tf!("Add to commit {sha}", sha = short(*id)),
        Op::ChangeAuthor { ids, .. } => match ids.as_slice() {
            [one] => tf!("Change the author of {sha}", sha = short(*one)),
            _ => tf!("Change the author of {n} commits", n = ids.len()),
        },
        Op::MoveToNewBranch { name, .. } => tf!("Move commits to {name}", name),
        Op::DropCommits { ids, .. } => match ids.as_slice() {
            [one] => tf!("Drop commit {sha}", sha = short(*one)),
            _ => tf!("Drop {n} commits", n = ids.len()),
        },
        Op::Ignore { pattern, .. } => tf!("Add {pattern} to .gitignore", pattern),
        Op::Untrack { path, .. } => tf!("Stop tracking {path}", path),
        Op::StashPush(_) | Op::StashFile { .. } | Op::StashStaged { .. } => tr("Stash").into(),
        Op::StashApply(i, _) => tf!("Stash apply #{i}", i),
        Op::StashPop(i, _) => tf!("Stash pop #{i}", i),
        Op::StashDrop(i, _) => tf!("Stash drop #{i}", i),
        Op::StashBranch { name, .. } => tf!("Create branch from stash: {name}", name),
        Op::RenameStash { index, .. } => tf!("Rename stash #{i}", i = index),
        Op::RestoreFile { path, .. } => tf!("Restore file: {path}", path),
        Op::AddWorktree { branch, .. } => tf!("Create worktree: {branch}", branch),
        Op::RemoveWorktree { path, .. } => tf!("Remove worktree: {path}", path = path.display()),
        Op::Restore { label, .. } | Op::RestoreRename { label, .. } => label.clone(),
    }
}

fn saved_heights(ui: &UiState) -> [Option<f32>; 6] {
    let mut saved = ui.section_heights.into_iter().chain(ui.more_section_heights);
    std::array::from_fn(|_| saved.next().filter(|h| *h > 0.0))
}

/// Next to the main checkout: `…/web` and branch `feature/x` give `…/web-feature-x`.
fn worktree_folder(main: &Path, branch: &str) -> String {
    let repo = main.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    // Characters that a branch name may have but Windows folder names may not.
    let branch: String = branch.chars().map(|c| if matches!(c, '/' | '"' | '<' | '>' | '|') { '-' } else { c }).collect();
    main.with_file_name(format!("{repo}-{branch}")).components().collect::<PathBuf>().to_string_lossy().into_owned()
}

/// git accepts a path that doesn't exist yet, or an empty folder.
fn is_free_folder(path: &Path) -> bool {
    !path.exists() || std::fs::read_dir(path).is_ok_and(|mut entries| entries.next().is_none())
}

/// The new row and commit if HEAD moved after a merge, rebase, commit, pull, checkout…
/// An operation left halfway (with conflicts) is waited for; the focus moves when it finishes.
fn moved_head(old: &RepoSnapshot, new: &RepoSnapshot) -> Option<(usize, Oid)> {
    let moved = old.head_id != new.head_id || old.op != RepoOp::None;
    let head = new.head_id.filter(|_| moved && new.op == RepoOp::None)?;
    Some((*new.index_of.get(&head)?, head))
}

/// Loading screen text for operations that change the working directory ("Checking out branch" in GitKraken).
fn overlay_text(op: &Op) -> Option<&'static str> {
    Some(match op {
        Op::Checkout(_) | Op::CheckoutRemote(_) | Op::CheckoutDetached(_) | Op::CreateBranch { checkout: true, .. } | Op::StashBranch { .. } => tr("Checking out branch"),
        Op::CheckoutAndMerge { .. } | Op::Merge(_) | Op::FastForward(_) | Op::MergeContinue => tr("Merging"),
        Op::Rebase(_) | Op::RebaseBranch { .. } | Op::InteractiveRebase { .. } | Op::DropCommits { .. } | Op::RebaseContinue | Op::RebaseSkip => tr("Rebasing"),
        Op::SquashMerge { .. } => tr("Merging"),
        Op::RebaseAbort | Op::MergeAbort | Op::SequenceAbort { .. } => tr("Aborting"),
        Op::Reset { .. } | Op::ResetToUpstream { .. } => tr("Resetting"),
        Op::AddToCommit(_) | Op::ChangeAuthor { .. } => tr("Rewriting commits"),
        Op::DeleteRemoteBranch { .. } => tr("Deleting remote branch"),
        Op::Pull { .. } | Op::UpdateBranch(_) => tr("Pulling"),
        Op::FetchRemote(_) => tr("Fetching"),
        Op::Push { force: true, .. } => tr("Force pushing"),
        Op::Push { .. } => tr("Pushing"),
        Op::PushTag { .. } | Op::PushBranch(_) | Op::PushUpTo { .. } => tr("Pushing"),
        Op::CheckoutPullRequest { .. } => tr("Checking out branch"),
        Op::DeleteTag { remote: Some(_), .. } => tr("Deleting tag"),
        Op::WithoutHooks { op, .. } => return overlay_text(op),
        Op::Restore { undo: true, .. } | Op::RestoreRename { undo: true, .. } => tr("Undoing"),
        Op::Restore { undo: false, .. } | Op::RestoreRename { undo: false, .. } => tr("Redoing"),
        Op::StashPop(..) | Op::StashApply(..) => tr("Applying stash"),
        Op::ApplyPatchFile(_) => tr("Applying patch"),
        Op::AddWorktree { .. } => tr("Creating worktree"),
        Op::RemoveWorktree { .. } => tr("Removing worktree"),
        _ => return None,
    })
}

/// Translucent layer over the repository view: a pulsing logo and the name of the job; swallows the clicks meant for
/// what is below. Appears after a short delay so that quick jobs don't make it flash.
fn loading_overlay(ctx: &egui::Context, rect: egui::Rect, text: &str, since: std::time::Instant) {
    const DELAY: f32 = 0.15;
    let age = since.elapsed().as_secs_f32();
    ctx.request_repaint();
    egui::Area::new(egui::Id::unique("loading_overlay"))
        .fixed_pos(rect.min)
        .order(egui::Order::Middle)
        .show(ctx, |ui| {
            let (r, _) = ui.allocate_exact_size(rect.size(), Sense::click_and_drag());
            if age < DELAY {
                return;
            }
            let fade = ((age - DELAY) / 0.2).min(1.0);
            let p = ui.painter();
            let bg = theme::c().bg;
            p.rect_filled(r, 0.0, Color32::from_rgba_unmultiplied(bg.r(), bg.g(), bg.b(), (225.0 * fade) as u8));
            let pulse = 0.6 + 0.4 * ((age * 3.0).sin() * 0.5 + 0.5);
            let logo = egui::Rect::from_center_size(r.center() - vec2(0.0, 30.0), vec2(96.0, 96.0));
            egui::Image::new(egui::include_image!("../../../logo/Logo.svg"))
                .tint(Color32::WHITE.gamma_multiply(pulse * fade))
                .paint_at(ui, logo);
            p.text(logo.center_bottom() + vec2(0.0, 26.0), egui::Align2::CENTER_CENTER, text, theme::semibold(17.0), theme::c().text_strong.gamma_multiply(fade));
        });
}

fn push_op(s: &RepoSnapshot) -> Option<Op> {
    let b = s.current_branch()?;
    let set_upstream = match &b.upstream {
        Some(_) => None,
        None => {
            let (remote, _) = hosting::primary(s)?;
            Some((remote.clone(), b.name.clone()))
        }
    };
    Some(Op::Push { force: false, set_upstream })
}

/// Whether another remote than `current` has this name. Letter case is ignored: on Windows and macOS
/// `Origin` and `origin` would share one folder of remote-tracking branches and overwrite each other.
fn remote_name_taken(remotes: &[(String, String)], current: Option<&str>, name: &str) -> bool {
    let name = name.to_lowercase();
    remotes.iter().any(|(n, _)| current != Some(n) && n.to_lowercase() == name)
}

/// Names git would refuse or that the sidebar can't group (it splits at the first `/`).
fn valid_remote_name(name: &str) -> bool {
    !name.is_empty()
        && !name.starts_with(['-', '.'])
        && !name.ends_with('.')
        && !name.ends_with(".lock")
        && !name.contains("..")
        && !name.contains("@{")
        && !name.contains(|c: char| c.is_whitespace() || c.is_control() || "~^:?*[\\/".contains(c))
}

fn cleanup_dialog(ui: &mut egui::Ui, items: &mut Result<Vec<(gc_git::StaleBranch, bool)>, String>, snap: Option<&RepoSnapshot>, actions: &mut Vec<Action>) -> bool {
    let sub = tr("Branches that are merged, or whose remote branch was deleted. Fetch first for an up-to-date list.");
    dialog::head(ui, icons::TRASH, tr("Clean up branches"), Some(sub));
    let items = match items {
        Ok(items) => items,
        Err(e) => {
            dialog::warning(ui, e);
            return !dialog::close(ui);
        }
    };
    if items.is_empty() {
        ui.label(tr("Nothing to clean up."));
        return !dialog::close(ui);
    }
    egui::ScrollArea::vertical().max_height(260.0).show(ui, |ui| {
        for (b, ticked) in items.iter_mut() {
            ui.horizontal_wrapped(|ui| {
                ui.checkbox(ticked, b.name.as_str());
                let mut note = |text: &str, color| ui.label(RichText::new(text).small().color(color));
                if b.merged {
                    note(tr("merged"), theme::c().text_dim);
                }
                if b.gone {
                    note(tr("remote branch deleted"), theme::c().text_dim);
                }
                if b.only_here > 0 {
                    note(&tf!("{n} commits only here", n = b.only_here), theme::c().yellow);
                }
            });
        }
    });
    let n = items.iter().filter(|(_, ticked)| *ticked).count();
    let risky = items.iter().any(|(b, ticked)| *ticked && b.only_here > 0);
    if risky {
        ui.add_space(6.0);
        // A squash or rebase merge looks like this too, so the choice stays with the user.
        dialog::warning(ui, tr("Some ticked branches have commits that aren't merged or on any remote. They will be lost unless they were squash merged."));
    }
    let kind = if risky { Kind::Danger } else { Kind::Primary };
    match dialog::foot(ui, &[(&tf!("Delete {n} branches", n), kind, n > 0)], false) {
        Foot::Pick(_) => {
            // Leave out a branch that moved or was checked out while the dialog was open.
            let names: Vec<String> = items
                .iter()
                .filter(|(b, ticked)| {
                    *ticked && snap.is_some_and(|s| s.branches.iter().any(|l| l.remote.is_none() && !l.is_head && l.name == b.name && l.target == b.target))
                })
                .map(|(b, _)| b.name.clone())
                .collect();
            if !names.is_empty() {
                actions.push(Action::Op(Op::DeleteBranches(names)));
            }
            false
        }
        Foot::Cancel => false,
        Foot::None => true,
    }
}

/// Ordering, choice of action and reword message. The dialog closes when it returns `false`.
fn interactive_rebase_dialog(ui: &mut egui::Ui, onto: &str, items: &mut [TodoItem], actions: &mut Vec<Action>) -> bool {
    dialog::head(ui, icons::LIST, "Interactive rebase", Some(&tf!("onto {onto} · oldest to newest", onto = short_sha(onto))));
    let mut swap = None;
    egui::ScrollArea::vertical().max_height(420.0).show(ui, |ui| {
        let n = items.len();
        for (i, it) in items.iter_mut().enumerate() {
            ui.horizontal(|ui| {
                let mut arrow = |icon, enabled, tip| {
                    let r = ui.add_enabled(enabled, egui::Button::new(icon).small()).on_hover_text(tip);
                    rows::name(&r, tip);
                    r.clicked()
                };
                if arrow(icons::ARROW_UP, i > 0, tr("Move up")) {
                    swap = Some((i, i - 1));
                }
                if arrow(icons::ARROW_DOWN, i + 1 < n, tr("Move down")) {
                    swap = Some((i, i + 1));
                }
                egui::ComboBox::from_id_salt(("todo", i)).width(80.0).selected_text(it.action.label()).show_ui(ui, |ui| {
                    for a in TodoAction::ALL {
                        ui.selectable_value(&mut it.action, a, a.label());
                    }
                });
                ui.label(RichText::new(short(it.id)).monospace().color(theme::c().text_dim));
                let text = RichText::new(&it.summary);
                let text = if it.action == TodoAction::Drop { text.strikethrough().color(theme::c().text_dim) } else { text };
                // Cut to the dialog's width; egui shows the whole text on hover.
                ui.add(egui::Label::new(text).truncate());
            });
            if it.action == TodoAction::Reword {
                ui.add(TextEdit::multiline(&mut it.message).desired_rows(3).desired_width(f32::INFINITY));
            }
        }
    });
    if let Some((a, b)) = swap {
        items.swap(a, b);
    }
    // The first remaining commit can't be squash/fixup: there is no earlier commit to combine it with.
    let first = items.iter().find(|it| it.action != TodoAction::Drop);
    let valid = first.is_some_and(|it| !matches!(it.action, TodoAction::Squash | TodoAction::Fixup));
    if !valid {
        ui.label(RichText::new(tr("The first commit can't be squash/fixup, and at least one commit must remain.")).color(theme::c().red));
    }
    match dialog::foot(ui, &[(tr("Start rebase"), Kind::Primary, valid)], false) {
        Foot::Pick(_) => {
            actions.push(Action::Op(Op::InteractiveRebase { onto: onto.to_owned(), items: items.to_vec() }));
            false
        }
        Foot::Cancel => false,
        Foot::None => true,
    }
}

/// Not while a conflict is being resolved (git refuses then) or a job covers the view.
fn can_switch_branch(t: &RepoTab) -> bool {
    t.snap.is_some() && t.conflict.is_none() && t.overlay.is_none()
}

fn tool_button(ui: &mut egui::Ui, icon: &str, label: &str, enabled: bool) -> bool {
    let compact = matches!(icon, icons::ARROW_COUNTER_CLOCKWISE | icons::ARROW_CLOCKWISE | icons::MAGNIFYING_GLASS);
    let text = if compact { icon.to_owned() } else { format!("{icon}  {label}") };
    let push = icon == icons::ARROW_LINE_UP;
    let color = if push { Color32::from_rgb(40, 30, 12) } else { theme::c().text };
    let mut button = egui::Button::new(RichText::new(text).size(if compact { 16.0 } else { 13.0 }).color(color))
        .min_size(vec2(28.0, 28.0)).corner_radius(5);
    if push {
        button = button.fill(Color32::from_rgb(255, 178, 26));
    } else {
        button = button.frame_when_inactive(false);
    }
    // Buttons with only an icon need their name while disabled, too.
    let r = ui.add_enabled(enabled, button).on_hover_text(label).on_disabled_hover_text(label);
    rows::name(&r, label);
    r.clicked()
}

fn icon_button(ui: &mut egui::Ui, icon: &str, tip: &str) -> bool {
    // The frame is visible only on hover.
    let btn = egui::Button::new(RichText::new(icon).size(17.0)).frame_when_inactive(false).min_size(vec2(30.0, 30.0));
    let r = ui.add(btn).on_hover_cursor(egui::CursorIcon::PointingHand).on_hover_text(tip);
    rows::name(&r, tip);
    r.clicked()
}

fn tab_widget(ui: &mut egui::Ui, label: &str, icon: &str, selected: bool, max_w: f32, closable: bool) -> (egui::Response, bool) {
    let icon_w = if icon.is_empty() { 0.0 } else { 20.0 };
    let pad = icon_w + 52.0;
    let color = if selected { theme::c().text_strong } else { theme::c().text_dim };
    let font = if selected { theme::semibold(14.0) } else { egui::FontId::proportional(14.0) };
    let mut job = egui::text::LayoutJob::simple_singleline(label.to_owned(), font, color);
    job.wrap = egui::text::TextWrapping { max_width: max_w - pad, max_rows: 1, break_anywhere: true, overflow_character: Some('…') };
    let galley = ui.painter().layout_job(job);
    let width = (galley.size().x + pad).clamp(110.0_f32.min(max_w), max_w);
    let (rect, resp) = ui.allocate_exact_size(vec2(width, 34.0), Sense::click());
    rows::name(&resp, label);
    let p = ui.painter_at(rect);
    let hovered = ui.rect_contains_pointer(rect);
    if selected || hovered {
        p.rect_filled(rect.shrink2(vec2(1.0, 3.0)), 5.0, if selected { theme::c().panel_hi } else { theme::c().toolbar_hover });
    } else {
        p.vline(rect.right() - 0.5, rect.y_range().shrink(8.0), egui::Stroke::new(1.0, theme::c().border));
    }
    let y = rect.center().y;
    let mut x = rect.left() + 16.0;
    if !icon.is_empty() {
        p.text(egui::pos2(x, y), egui::Align2::LEFT_CENTER, icon, egui::FontId::proportional(13.0), color);
        x += icon_w;
    }
    p.galley(egui::pos2(x, y - galley.size().y / 2.0), galley, color);
    let mut close = false;
    if closable && (selected || hovered) {
        let close_rect = egui::Rect::from_center_size(egui::pos2(rect.right() - 16.0, y), vec2(20.0, 20.0));
        let cr = ui.interact(close_rect, resp.id.with("close"), Sense::click());
        rows::name(&cr, &format!("{}: {label}", tr("Close")));
        if cr.hovered() {
            p.rect_filled(close_rect, 3.0, theme::c().toolbar_hover);
        }
        p.text(close_rect.center(), egui::Align2::CENTER_CENTER, icons::X, egui::FontId::proportional(12.0), color);
        // It covers the tab, which doesn't get the middle click then.
        close = cr.clicked() || cr.middle_clicked();
    }
    (resp, close)
}

fn open_terminal(dir: &Path) -> Result<(), String> {
    #[cfg(windows)]
    {
        let tab = std::process::Command::new("wt").arg("-d").arg(dir).spawn();
        tab.or_else(|_| std::process::Command::new("cmd").args(["/C", "start", "cmd"]).current_dir(dir).spawn()).map(|_| ()).map_err(|e| e.to_string())
    }
    #[cfg(target_os = "macos")]
    {
        std::process::Command::new("open").args(["-a", "Terminal"]).arg(dir).spawn().map(|_| ()).map_err(|e| e.to_string())
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        // $TERMINAL first; otherwise the first one found of the common terminals.
        let preferred = std::env::var("TERMINAL").ok();
        let candidates = preferred.iter().map(String::as_str).chain(["x-terminal-emulator", "gnome-terminal", "konsole", "xfce4-terminal", "kitty", "alacritty", "xterm"]);
        let mut result = Err(String::new());
        for t in candidates {
            result = std::process::Command::new(t).current_dir(dir).spawn().map(|_| ()).map_err(|e| e.to_string());
            if result.is_ok() {
                break;
            }
        }
        result
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn suggests_a_worktree_folder_next_to_the_main_checkout() {
        let folder = worktree_folder(Path::new("/code/web/"), "feature/login");
        assert_eq!(Path::new(&folder), Path::new("/code/web-feature-login"));
        let ui = UiState { section_heights: [0.0, 200.0, 0.0, 150.0], more_section_heights: [180.0, 0.0], ..UiState::default() };
        assert_eq!(saved_heights(&ui), [None, Some(200.0), None, Some(150.0), Some(180.0), None]);
    }

    #[test]
    fn a_commit_clears_its_message_but_keeps_the_sidebar_layout() {
        let order = vec![TAGS_SECTION.to_owned(), "sec:local".to_owned()];
        let mut ui = TabUi { summary: "done".into(), amend: true, section_order: order.clone(), ..TabUi::default() };
        ui.section_user_h[1] = Some(200.0);
        ui.toggle("sec:pr");
        ui.after_commit();
        assert!(ui.summary.is_empty() && !ui.amend && !ui.is_open("sec:pr"));
        assert_eq!((ui.section_order, ui.section_user_h[1]), (order, Some(200.0)));
    }

    /// A tab on a repository stopped at a merge conflict in `f.txt`; the other branch's `g.txt` came along.
    fn conflicted_app(name: &str) -> (GcApp, egui::Context, PathBuf) {
        let dir = std::env::temp_dir().join(format!("gc-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let env = GitEnv { identity: Some(("t".into(), "t@example.com".into())), ..GitEnv::default() };
        gc_git::init_repo(&dir, &env).unwrap();
        let run = |op: Op| gc_git::run_op(&dir, &env, &op);
        let commit = |text: &str| {
            std::fs::write(dir.join("f.txt"), text).unwrap();
            run(Op::Commit { message: text.into(), amend: false, all: true }).unwrap();
        };
        commit("base\n");
        let main = gc_git::load(&dir, 10).unwrap().head_branch.unwrap();
        run(Op::CreateBranch { name: "other".into(), at: "HEAD".into(), checkout: true }).unwrap();
        std::fs::write(dir.join("g.txt"), "g").unwrap();
        commit("theirs\n");
        run(Op::Checkout(main)).unwrap();
        commit("ours\n");
        run(Op::Merge("other".into())).unwrap_err();

        let ctx = egui::Context::default();
        let (tx, rx) = channel();
        let mut app = GcApp {
            config: Config::default(),
            tabs: Vec::new(),
            active: 0,
            next_id: 0,
            tx,
            rx,
            dialog: None,
            cloning: None,
            status: None,
            notice: None,
            status_seen: None,
            // Known, so that the tests don't ask the credential store.
            tokens: HashMap::from([("work".to_owned(), false)]),
            exe: PathBuf::new(),
            was_focused: true,
            start_open: false,
            start_active: false,
            start_search: String::new(),
            start_focus: false,
            avatars: Avatars::new(),
            settings: None,
            clone_waiting: None,
            welcome: false,
            ws_repos: HashMap::new(),
            ws_scanning: HashSet::new(),
            update: UpdateState::None,
            ui_unsaved: false,
        };
        app.add_tab(dir.clone());
        loaded(&mut app, &ctx, gc_git::load(&dir, 10).map_err(|e| e.message().to_owned()));
        assert_eq!(app.tabs[0].snap.as_ref().unwrap().conflicts(), 1);
        app.apply(&ctx, Action::OpenConflict("f.txt".into()));
        assert!(app.tabs[0].conflict.is_some());
        (app, ctx, dir)
    }

    fn loaded(app: &mut GcApp, ctx: &egui::Context, result: Result<RepoSnapshot, String>) {
        app.tx.send(Msg::Loaded { tab: app.tabs[0].id, result: result.map(Arc::new) }).unwrap();
        app.handle_messages(ctx);
    }

    #[test]
    fn leaving_a_conflict_asks_only_when_something_would_be_lost() {
        let (mut app, ctx, dir) = conflicted_app("leave-conflict");
        let other = || Action::OpenDiff { source: DiffSource::Index, path: "g.txt".into() };
        app.apply(&ctx, other());
        assert!(app.dialog.is_none() && app.tabs[0].conflict.is_none() && app.tabs[0].diff.is_some(), "the diff takes its place");

        app.apply(&ctx, Action::OpenConflict("f.txt".into()));
        app.tabs[0].conflict.as_mut().unwrap().choose_all_ours();
        app.apply(&ctx, Action::OpenConflict("f.txt".into()));
        assert!(app.tabs[0].conflict.as_ref().unwrap().unsaved(), "clicking the open file keeps the choices");
        app.apply(&ctx, other());
        assert!(app.tabs[0].conflict.is_some() && app.tabs[0].diff.is_none());
        let Some((_, Dialog::LeaveConflict { next: Some(next), .. })) = app.dialog.take() else { panic!("no question") };
        app.apply(&ctx, Action::DropConflict);
        app.apply(&ctx, *next);
        assert!(app.dialog.is_none() && app.tabs[0].conflict.is_none() && app.tabs[0].diff.is_some());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_conflict_that_is_over_closes_its_view() {
        let (mut app, ctx, dir) = conflicted_app("stale-conflict");
        let env = GitEnv::default();
        app.tabs[0].conflict.as_mut().unwrap().choose_all_ours();
        gc_git::run_op(&dir, &env, &Op::MergeAbort).unwrap();
        let load = || gc_git::load(&dir, 10).map_err(|e| e.message().to_owned());
        loaded(&mut app, &ctx, load());
        assert!(app.tabs[0].conflict.is_some(), "aborted elsewhere: the choices aren't thrown away silently");
        app.tx.send(Msg::OpDone { tab: app.tabs[0].id, op: Op::MergeAbort, result: Ok(String::new()) }).unwrap();
        app.handle_messages(&ctx);
        assert!(app.tabs[0].conflict.is_none(), "aborted here, after the question");

        app.tabs[0].conflict = Some(ConflictView::new("f.txt".into(), "ours\n"));
        loaded(&mut app, &ctx, load());
        assert!(app.tabs[0].conflict.is_none(), "nothing chosen yet");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn only_a_full_sha_is_shortened() {
        assert_eq!(super::short_sha("3970e5e5004811d3f94c042e42e266a40f942f4b"), "3970e5e");
        assert_eq!(super::short_sha("feature/an-öncelik-name-that-is-long-40"), "feature/an-öncelik-name-that-is-long-40");
    }

    #[test]
    fn a_failed_refresh_is_reported_once() {
        let (mut app, ctx, dir) = conflicted_app("failed-refresh");
        loaded(&mut app, &ctx, Err("gone".into()));
        assert!(matches!(&app.status, Some((why, true)) if why.contains("gone")));
        app.status = None;
        loaded(&mut app, &ctx, Err("gone".into()));
        assert!(app.status.is_none());
        // Once it works again, a warning that is still open goes away; other messages stay.
        for (shown, stays) in [(super::refresh_failed("gone"), false), ("Pull failed".to_owned(), true)] {
            loaded(&mut app, &ctx, Err("gone".into()));
            app.status = Some((shown, true));
            loaded(&mut app, &ctx, gc_git::load(&dir, 10).map_err(|e| e.message().to_owned()));
            assert_eq!(app.status.is_some(), stays);
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn remote_names_differing_in_case_count_as_taken() {
        let remotes = [("origin".to_owned(), String::new()), ("fork".to_owned(), String::new())];
        assert!(super::remote_name_taken(&remotes, None, "Origin"));
        assert!(super::remote_name_taken(&remotes, Some("fork"), "origin"));
        assert!(!super::remote_name_taken(&remotes, None, "upstream"));
        // A remote may keep its name or only change its case.
        assert!(!super::remote_name_taken(&remotes, Some("origin"), "origin"));
        assert!(!super::remote_name_taken(&remotes, Some("origin"), "Origin"));
    }

    #[test]
    fn remote_names_are_checked() {
        for ok in ["origin", "upstream-2", "my.fork", "yedek_çalışma"] {
            assert!(super::valid_remote_name(ok), "{ok}");
        }
        for bad in ["", "-x", "a b", "a/b", "a..b", ".a", "a.", "a.lock", "a:b", "a@{1", "a\\b"] {
            assert!(!super::valid_remote_name(bad), "{bad}");
        }
    }

    /// In a real repository: after a merge the focus goes to the merge commit at the top; if HEAD didn't move, it
    /// stays.
    #[test]
    fn merge_moves_focus_to_new_commit() {
        let dir = std::env::temp_dir().join(format!("gc-moved-head-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let env = GitEnv { identity: Some(("t".into(), "t@example.com".into())), ..GitEnv::default() };
        gc_git::init_repo(&dir, &env).unwrap();
        let run = |op: Op| gc_git::run_op(&dir, &env, &op).unwrap();
        let commit = |n: &str| {
            std::fs::write(dir.join("f.txt"), n).unwrap();
            run(Op::StageAll);
            run(Op::Commit { message: n.into(), amend: false, all: false });
        };
        commit("a");
        run(Op::CreateBranch { name: "hedef".into(), at: "HEAD".into(), checkout: false });
        run(Op::CreateBranch { name: "kaynak".into(), at: "HEAD".into(), checkout: true });
        commit("b");
        run(Op::Checkout("hedef".into()));
        let load = || gc_git::load(&dir, 100).unwrap();
        let before = load();
        run(Op::CreateBranch { name: "baska".into(), at: "HEAD".into(), checkout: false });
        let same = load();
        assert!(moved_head(&before, &same).is_none());
        run(Op::Merge("kaynak".into()));
        let after = load();
        let (row, head) = moved_head(&same, &after).unwrap();
        assert_eq!((row, after.commits[row].parents.len()), (0, 2));
        assert_eq!(Some(head), after.head_id);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
