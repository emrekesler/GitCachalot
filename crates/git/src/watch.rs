//! Watching a repository's files. After a change it waits 200 ms for `.git` and 2 s for the working directory, then
//! sends a single "changed" notification. Paths in `.gitignore` (bin/obj, node_modules), `.git/objects`, `.git/logs`
//! and lock files don't trigger a refresh.

use std::path::Path;
use std::sync::mpsc::{channel, RecvTimeoutError};
use std::time::{Duration, Instant};

use git2::Repository;
use notify::{EventKind, RecursiveMode, Watcher};

const WORKDIR_DELAY: Duration = Duration::from_millis(2000);
const GIT_DIR_DELAY: Duration = Duration::from_millis(200);

/// Watching stops when this is dropped; the background thread ends too, because the channel closes.
pub struct RepoWatcher {
    _inner: notify::RecommendedWatcher,
}

pub fn watch(workdir: &Path, git_dir: &Path, on_change: impl Fn() + Send + 'static) -> Result<RepoWatcher, String> {
    let (tx, rx) = channel::<notify::Result<notify::Event>>();
    let mut inner = notify::recommended_watcher(tx).map_err(|e| e.to_string())?;
    inner.watch(workdir, RecursiveMode::Recursive).map_err(|e| e.to_string())?;
    if !git_dir.starts_with(workdir) {
        // A worktree or a separate git directory: outside the working directory.
        inner.watch(git_dir, RecursiveMode::Recursive).map_err(|e| e.to_string())?;
    }
    let (workdir, git_dir) = (workdir.to_path_buf(), git_dir.to_path_buf());
    std::thread::spawn(move || {
        let repo = Repository::open(&workdir).ok();
        let ignored = |rel: &Path| repo.as_ref().is_some_and(|r| r.is_path_ignored(rel).unwrap_or(false));
        let mut deadline: Option<Instant> = None;
        loop {
            let wait = deadline.map_or(Duration::from_secs(3600), |d| d.saturating_duration_since(Instant::now()));
            match rx.recv_timeout(wait) {
                // Read events (on Linux including our own snapshot reads) must not cause a refresh loop.
                Ok(Ok(event)) if !matches!(event.kind, EventKind::Access(_)) => {
                    for path in &event.paths {
                        if let Some(delay) = delay_for(path, &workdir, &git_dir, &ignored) {
                            let at = Instant::now() + delay;
                            deadline = Some(deadline.map_or(at, |d| d.min(at)));
                        }
                    }
                }
                Ok(_) => {}
                Err(RecvTimeoutError::Timeout) => {
                    if deadline.take().is_some() {
                        on_change();
                    }
                }
                Err(RecvTimeoutError::Disconnected) => break,
            }
        }
    });
    Ok(RepoWatcher { _inner: inner })
}

/// How many ms after a change to this path a refresh should follow; `None` = ignore.
fn delay_for(path: &Path, workdir: &Path, git_dir: &Path, ignored: &dyn Fn(&Path) -> bool) -> Option<Duration> {
    if let Ok(rel) = path.strip_prefix(git_dir) {
        let noisy = rel.starts_with("objects") || rel.starts_with("logs") || rel.extension().is_some_and(|e| e == "lock");
        return (!noisy).then_some(GIT_DIR_DELAY);
    }
    let rel = path.strip_prefix(workdir).ok()?;
    (!ignored(rel)).then_some(WORKDIR_DELAY)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    #[test]
    fn classifies_paths() {
        let (w, g) = (PathBuf::from("/r"), PathBuf::from("/r/.git"));
        let ignored = |p: &Path| p.starts_with("bin");
        let d = |p: &str| delay_for(Path::new(p), &w, &g, &ignored);
        assert_eq!(d("/r/.git/index"), Some(GIT_DIR_DELAY));
        assert_eq!(d("/r/.git/refs/heads/main"), Some(GIT_DIR_DELAY));
        assert_eq!(d("/r/.git/objects/ab/cdef"), None);
        assert_eq!(d("/r/.git/index.lock"), None);
        assert_eq!(d("/r/src/main.rs"), Some(WORKDIR_DELAY));
        assert_eq!(d("/r/bin/Debug/app.dll"), None);
        assert_eq!(d("/elsewhere/file"), None);
    }

    #[test]
    fn notifies_after_file_change() {
        let dir = std::env::temp_dir().join(format!("gc-watch-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let repo = Repository::init(&dir).unwrap();
        let (tx, rx) = channel();
        let _w = watch(repo.workdir().unwrap(), repo.path(), move || {
            let _ = tx.send(());
        })
        .unwrap();
        std::thread::sleep(Duration::from_millis(200));
        std::fs::write(dir.join("a.txt"), "x").unwrap();
        let got = rx.recv_timeout(Duration::from_secs(6));
        let _ = std::fs::remove_dir_all(&dir);
        assert!(got.is_ok(), "değişiklik bildirimi gelmedi");
    }
}
