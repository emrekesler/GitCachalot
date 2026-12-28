//! Cloning, with progress and a cancel that really stops git and removes what was downloaded so far.

use std::fs;
use std::io::Read;
use std::path::Path;
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use crate::cli::GitEnv;
use crate::ops::OpError;

/// The steps of a clone that git gives a percentage for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ClonePhase {
    Receiving,
    Resolving,
    CheckingOut,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CloneProgress {
    pub phase: ClonePhase,
    /// Of this phase only; each one starts from 0 again.
    pub percent: u8,
    /// Size and speed as git writes them (`12.30 MiB | 4.10 MiB/s`), or empty.
    pub detail: String,
}

/// A clone in progress, shared by the thread that runs it and the window that shows it.
#[derive(Default)]
pub struct CloneRun {
    canceled: AtomicBool,
    over: AtomicBool,
    progress: Mutex<Option<CloneProgress>>,
}

impl CloneRun {
    /// Asks the clone to stop; `clone_repo` returns once it has.
    pub fn cancel(&self) {
        self.canceled.store(true, Ordering::SeqCst);
    }

    pub fn canceled(&self) -> bool {
        self.canceled.load(Ordering::SeqCst)
    }

    /// Stops the clone and waits until it is cleaned up, at most for `limit`.
    pub fn cancel_and_wait(&self, limit: Duration) {
        self.cancel();
        let start = Instant::now();
        while !self.over.load(Ordering::SeqCst) && start.elapsed() < limit {
            std::thread::sleep(POLL);
        }
    }

    /// `None` until git reports the first percentage, and always for a clone from a local folder.
    pub fn progress(&self) -> Option<CloneProgress> {
        self.progress.lock().unwrap_or_else(PoisonError::into_inner).clone()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CloneEnd {
    /// The repository is there, even if a cancel came at the last moment.
    Done,
    /// Nothing is left of it.
    Canceled,
}

const POLL: Duration = Duration::from_millis(30);
/// How long git may take to stop by itself before it is killed.
const PATIENCE: Duration = Duration::from_secs(5);

/// Clones into the new folder `dir_name` below `parent` (with the profile's credentials). `changed` is called
/// whenever `run` has new progress.
pub fn clone_repo(parent: &Path, env: &GitEnv, url: &str, dir_name: &str, run: &Arc<CloneRun>, changed: impl Fn() + Send + 'static) -> Result<CloneEnd, OpError> {
    let end = run_clone(parent, env, url, dir_name, run, changed);
    run.over.store(true, Ordering::SeqCst);
    end
}

fn run_clone(parent: &Path, env: &GitEnv, url: &str, dir_name: &str, run: &Arc<CloneRun>, changed: impl Fn() + Send + 'static) -> Result<CloneEnd, OpError> {
    let error = |message: String| OpError { message, rejected: false };
    let dest = parent.join(dir_name);
    // Fails if anything has that name, so whatever is in the folder later came from this clone and can be removed.
    fs::create_dir(&dest).map_err(|e| error(format!("Couldn't create the folder:\n{}\n{e}", dest.display())))?;
    let mut cmd = env.command(parent, true);
    cmd.args(["clone", "--progress", "--", url, dir_name]).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::piped());
    let mut child = cmd.spawn().map_err(|e| {
        let _ = fs::remove_dir(&dest);
        error(format!("Couldn't run git: {e}"))
    })?;
    let stderr = child.stderr.take();
    let shared = run.clone();
    let reader = std::thread::spawn(move || stderr.map(|s| read_output(s, &shared, changed)).unwrap_or_default());

    let mut asked: Option<Instant> = None;
    let status = loop {
        let canceled = run.canceled();
        // After a cancel, something that outlived git may still hold its output open; don't wait for that.
        if let Some(status) = child.try_wait().map_err(|e| error(format!("Couldn't run git: {e}")))?
            && (canceled || reader.is_finished())
        {
            break status;
        }
        if canceled && asked.is_none_or(|t| t.elapsed() > PATIENCE) {
            stop(child.id(), asked.is_some());
            if asked.is_some() {
                let _ = child.kill();
            }
            asked = Some(Instant::now());
        }
        std::thread::sleep(POLL);
    };
    if status.success() {
        return Ok(CloneEnd::Done);
    }
    if run.canceled() {
        return match remove(&dest) {
            Ok(()) => Ok(CloneEnd::Canceled),
            Err(e) => Err(error(format!("The clone was canceled, but its folder couldn't be removed:\n{}\n{e}", dest.display()))),
        };
    }
    // Only if it is empty: git keeps the repository when just the checkout failed.
    let _ = fs::remove_dir(&dest);
    let text = reader.join().unwrap_or_default();
    Err(error(if text.is_empty() { "Git failed without saying why.".into() } else { text }))
}

/// Keeps `run` up to date and returns everything that isn't progress.
fn read_output(mut from: impl Read, run: &CloneRun, changed: impl Fn()) -> String {
    let mut text: Vec<String> = Vec::new();
    let mut take = |line: &[u8]| {
        let line = String::from_utf8_lossy(line);
        let line = line.trim_end();
        if let Some((title, percent, detail)) = percentage(line) {
            let phase = match title {
                "Receiving objects" => ClonePhase::Receiving,
                "Resolving deltas" => ClonePhase::Resolving,
                "Updating files" | "Checking out files" | "Filtering content" => ClonePhase::CheckingOut,
                _ => return,
            };
            let new = Some(CloneProgress { phase, percent, detail: detail.to_owned() });
            let mut progress = run.progress.lock().unwrap_or_else(PoisonError::into_inner);
            if *progress != new {
                *progress = new;
                drop(progress);
                changed();
            }
        } else if !line.is_empty() && !line.starts_with("remote: Enumerating objects:") && !line.starts_with("remote: Total ") {
            text.push(line.to_owned());
        }
    };
    let (mut buf, mut line) = ([0; 4096], Vec::new());
    loop {
        let n = match from.read(&mut buf) {
            Ok(0) => break,
            Ok(n) => n,
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(_) => break,
        };
        for &b in &buf[..n] {
            // Git goes back to the start of the line to update a percentage.
            if b == b'\r' || b == b'\n' {
                take(&line);
                line.clear();
            } else {
                line.push(b);
            }
        }
    }
    take(&line);
    text.join("\n")
}

/// `Receiving objects:  45% (9/20), 1.20 MiB | 500.00 KiB/s` → (`Receiving objects`, 45, `1.20 MiB | 500.00 KiB/s`).
fn percentage(line: &str) -> Option<(&str, u8, &str)> {
    let line = line.strip_prefix("remote: ").unwrap_or(line);
    let (title, rest) = line.split_once(':')?;
    let (percent, rest) = rest.split_once("% (")?;
    let percent = percent.trim().parse().ok().filter(|p| *p <= 100)?;
    let detail = rest.split_once(')')?.1.trim_end_matches("done.").trim_matches([',', ' ']);
    Some((title, percent, detail))
}

/// Tells git and everything it started to stop. The programs that talk to the server are not always stopped by git
/// itself and would go on downloading.
#[cfg(unix)]
pub(crate) fn stop(pid: u32, force: bool) {
    let list = Command::new("ps").args(["-A", "-o", "pid=", "-o", "ppid="]).stderr(Stdio::null()).output();
    let list = list.map(|o| String::from_utf8_lossy(&o.stdout).into_owned()).unwrap_or_default();
    let mut cmd = Command::new("sh");
    cmd.args(["-c", "kill \"$@\"", "sh", if force { "-KILL" } else { "-TERM" }]);
    cmd.args(family(pid, &list).iter().map(u32::to_string));
    let _ = cmd.stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).status();
}

/// `git` is often a small launcher on Windows; ending only that would leave the real git running.
#[cfg(windows)]
pub(crate) fn stop(pid: u32, _force: bool) {
    use std::os::windows::process::CommandExt;
    let mut cmd = Command::new("taskkill");
    cmd.args(["/T", "/F", "/PID", &pid.to_string()]).creation_flags(0x0800_0000); // CREATE_NO_WINDOW
    let _ = cmd.stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).status();
}

/// `pid` and all its descendants, from lines of `pid ppid`.
#[cfg(unix)]
fn family(pid: u32, list: &str) -> Vec<u32> {
    let pairs: Vec<(u32, u32)> = list
        .lines()
        .filter_map(|l| {
            let mut n = l.split_whitespace().map(str::parse);
            Some((n.next()?.ok()?, n.next()?.ok()?))
        })
        .collect();
    let mut all = vec![pid];
    let mut i = 0;
    while i < all.len() {
        for &(child, parent) in &pairs {
            if parent == all[i] && !all.contains(&child) {
                all.push(child);
            }
        }
        i += 1;
    }
    all
}

/// The programs just stopped, or a virus scanner, can hold on to a file for a moment.
fn remove(dir: &Path) -> std::io::Result<()> {
    let start = Instant::now();
    loop {
        match fs::remove_dir_all(dir) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => {
                if start.elapsed() > PATIENCE {
                    return Err(e);
                }
            }
            _ => return Ok(()),
        }
        std::thread::sleep(Duration::from_millis(100));
    }
}

#[cfg(test)]
mod tests {
    use std::net::TcpListener;
    use std::path::PathBuf;

    use super::*;

    struct Folder(PathBuf);

    impl Folder {
        fn new(name: &str) -> Self {
            let dir = std::env::temp_dir().join(format!("gc-clone-{name}-{}", std::process::id()));
            let _ = fs::remove_dir_all(&dir);
            fs::create_dir_all(&dir).unwrap();
            Self(dir)
        }

        fn origin(&self) -> String {
            let git = |args: &[&str]| crate::ops::git(&self.0, &GitEnv::default(), false, args, &[], None).unwrap();
            git(&["init", "-q", "-b", "main", "origin"]);
            fs::write(self.0.join("origin/a.txt"), "one\n").unwrap();
            git(&["-C", "origin", "add", "-A"]);
            git(&["-C", "origin", "-c", "user.name=t", "-c", "user.email=t@example.com", "-c", "commit.gpgsign=false", "commit", "-qm", "First"]);
            // As a URL, so that the objects are sent as they are from a server.
            let path = crate::cli::slash(&self.0.join("origin"));
            format!("file://{}{path}", if path.starts_with('/') { "" } else { "/" })
        }
    }

    impl Drop for Folder {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn clone(f: &Folder, url: &str, name: &str, run: &Arc<CloneRun>) -> Result<CloneEnd, OpError> {
        clone_repo(&f.0, &GitEnv::default(), url, name, run, || ())
    }

    #[test]
    fn reads_percentages_and_keeps_only_the_messages() {
        let text = "Cloning into 'web'...\nremote: Enumerating objects: 20, done.        \nremote: Counting objects:  50% (10/20)        \r\
            remote: Counting objects: 100% (20/20), done.        \nReceiving objects:  45% (9/20)\rReceiving objects:  50% (10/20), 1.20 MiB | 500.00 KiB/s\r\
            fatal: unable to access 'https://x/100% (a)': early EOF\nfatal: özür";
        let run = CloneRun::default();
        let calls = std::cell::Cell::new(0);
        let rest = read_output(text.as_bytes(), &run, || calls.set(calls.get() + 1));
        assert_eq!(rest, "Cloning into 'web'...\nfatal: unable to access 'https://x/100% (a)': early EOF\nfatal: özür");
        assert_eq!(run.progress(), Some(CloneProgress { phase: ClonePhase::Receiving, percent: 50, detail: "1.20 MiB | 500.00 KiB/s".into() }));
        assert_eq!(calls.get(), 2);
        assert_eq!(percentage("Resolving deltas: 100% (3/3), done."), Some(("Resolving deltas", 100, "")));
        assert_eq!(percentage("Receiving objects: 100% (3/3), 2.00 KiB | 1.00 MiB/s, done."), Some(("Receiving objects", 100, "2.00 KiB | 1.00 MiB/s")));
    }

    #[test]
    fn clones_and_reports_progress() {
        let f = Folder::new("done");
        let (url, run) = (f.origin(), Arc::default());
        assert_eq!(clone(&f, &url, "copy ş", &run).unwrap(), CloneEnd::Done);
        assert!(f.0.join("copy ş/a.txt").exists());
        assert_eq!(run.progress().map(|p| p.percent), Some(100));
    }

    #[test]
    fn a_failed_clone_leaves_no_folder_and_never_touches_an_existing_one() {
        let f = Folder::new("failed");
        let error = clone(&f, "file:///no/such/repo", "copy", &Arc::default()).unwrap_err().message;
        assert!(error.contains("fatal:"), "{error}");
        assert!(!f.0.join("copy").exists());

        fs::create_dir(f.0.join("mine")).unwrap();
        fs::write(f.0.join("mine/notes.txt"), "keep").unwrap();
        let run = Arc::<CloneRun>::default();
        run.cancel();
        assert!(clone(&f, "file:///no/such/repo", "mine", &run).is_err());
        assert_eq!(fs::read_to_string(f.0.join("mine/notes.txt")).unwrap(), "keep");
    }

    /// The server takes the connection and never answers; it notices when nobody is waiting any more.
    #[test]
    fn canceling_stops_every_program_and_removes_the_folder() {
        // Over HTTP another program than git itself holds the connection.
        for scheme in ["git", "http"] {
            let f = Folder::new(&format!("cancel-{scheme}"));
            let server = TcpListener::bind(("127.0.0.1", 0)).unwrap();
            let url = format!("{scheme}://{}/web.git", server.local_addr().unwrap());
            let run = Arc::<CloneRun>::default();
            let (dir, shared) = (f.0.clone(), run.clone());
            let worker = std::thread::spawn(move || clone_repo(&dir, &GitEnv::default(), &url, "web", &shared, || ()));
            let (mut stream, _) = server.accept().unwrap();
            assert!(f.0.join("web").exists());
            run.cancel_and_wait(Duration::from_secs(20));
            assert_eq!(worker.join().unwrap().unwrap(), CloneEnd::Canceled, "{scheme}");
            assert!(!f.0.join("web").exists());
            stream.set_read_timeout(Some(Duration::from_secs(10))).unwrap();
            let mut buf = [0; 1024];
            loop {
                match stream.read(&mut buf) {
                    Ok(0) => break,
                    Ok(_) => {}
                    Err(e) if e.kind() == std::io::ErrorKind::ConnectionReset => break,
                    Err(e) => panic!("{scheme}: still connected: {e}"),
                }
            }
        }
    }

    #[cfg(unix)]
    #[test]
    fn finds_all_descendants() {
        assert_eq!(family(5, "    1     0\n    5     1\n    8     5\n    9     8\n   10     1\n    7     9\n"), [5, 8, 9, 7]);
        assert_eq!(family(5, ""), [5]);
    }
}
