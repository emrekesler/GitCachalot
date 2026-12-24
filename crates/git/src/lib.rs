//! GitCachalot git backend.
//!
//! Hibrit model: okuma (graph, ref'ler, status, diff) libgit2
//! (`git2`) ile, yazma ve ağ işlemleri git CLI ile yapılır. Böylece hook'lar,
//! imzalama ve credential davranışı gerçek git ile birebir aynı kalır.

mod change_author;
mod cleanup;
mod cli;
mod compare;
mod conflict;
mod diff;
mod discard;
mod fetch_error;
mod fixup;
mod history;
mod ignore;
mod lost_commits;
mod ops;
mod rebase_check;
mod rename_stash;
mod restore_file;
mod revert_merge;
mod snapshot;
mod stash;
mod sync;
mod upstream;
mod watch;
mod worktree;

pub use change_author::*;
pub use cleanup::*;
pub use cli::*;
pub use compare::*;
pub use conflict::*;
pub use diff::*;
pub use fetch_error::*;
pub use history::*;
pub use ignore::*;
pub use lost_commits::*;
pub use git2::Oid;
pub use ops::*;
pub use rebase_check::*;
pub use rename_stash::stash_name;
pub use revert_merge::{merge_sides, MergeSide};
pub use snapshot::*;
pub use upstream::{configured_upstream, Upstream};
pub use watch::*;
pub use worktree::*;
