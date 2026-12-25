//! GitCachalot git backend.
//!
//! Hybrid model: reading (graph, refs, status, diff) goes through libgit2 (`git2`), writing and network operations
//! through the git CLI. This way hooks, signing and credentials behave exactly as in real git.

mod change_author;
mod checkout_pr;
mod cleanup;
mod cli;
mod compare;
mod conflict;
mod containing;
mod diff;
mod discard;
mod fetch_error;
mod fixup;
mod history;
mod ignore;
mod lost_commits;
mod move_commits;
mod ops;
mod patch_file;
mod rebase_check;
mod recent_messages;
mod rename_stash;
mod restore_file;
mod revert_merge;
mod since;
mod snapshot;
mod merge_preview;
mod stash;
mod stash_branch;
mod sync;
mod text_search;
mod upstream;
mod untrack;
mod watch;
mod worktree;
mod squash_merge;

pub use change_author::*;
pub use squash_merge::{squash_info, SquashCommit, SquashInfo};
pub use cleanup::*;
pub use cli::*;
pub use compare::*;
pub use conflict::*;
pub use containing::*;
pub use diff::*;
pub use fetch_error::*;
pub use merge_preview::{merge_preview, ConflictKind, MergePreview, MergeTrial};
pub use history::*;
pub use ignore::*;
pub use lost_commits::*;
pub use move_commits::{commit_move, CommitMove};
pub use git2::Oid;
pub use ops::*;
pub use patch_file::{read_patch, PatchCommit, PatchFile, PatchedFile};
pub use rebase_check::*;
pub use recent_messages::*;
pub use rename_stash::stash_name;
pub use revert_merge::{merge_sides, MergeSide};
pub use since::{changes_since, history_start};
pub use snapshot::*;
pub use text_search::*;
pub use sync::{partial_push, PartialPush};
pub use upstream::{configured_upstream, Upstream};
pub use untrack::{untrack_info, UntrackInfo};
pub use watch::*;
pub use worktree::*;
