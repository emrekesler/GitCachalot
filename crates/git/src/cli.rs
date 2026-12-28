use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, ExitStatus, Stdio};
use std::thread::ScopedJoinHandle;
use std::time::Duration;

/// Constants that select the modes of our own exe when git calls it.
pub const ASKPASS_USER_ENV: &str = "GC_ASKPASS_USER";
pub const GITHUB_PROFILE_ENV: &str = "GC_GITHUB_PROFILE";
pub const BITBUCKET_PROFILE_ENV: &str = "GC_BITBUCKET_PROFILE";
pub const TODO_ENV: &str = "GC_REBASE_TODO";
pub const SEQ_EDITOR_ARG: &str = "--seq-editor";

/// The git environment that comes from the active profile.
#[derive(Debug, Clone, Default)]
pub struct GitEnv {
    /// Commit identity; overrides the repository's config with `-c`.
    pub identity: Option<(String, String)>,
    /// (user, profile) for GitHub over HTTPS. If set, github.com's credential helper is disabled and we answer
    /// askpass; other servers keep using the system's helper (e.g. Git Credential Manager).
    pub https: Option<(String, String)>,
    pub bitbucket_profile: Option<String>,
    pub ssh_key: Option<PathBuf>,
    /// Our own exe, used as GIT_ASKPASS and GIT_SEQUENCE_EDITOR.
    pub helper_exe: PathBuf,
    /// Fail instead of opening a sign-in or passphrase window: not started by the user, or the app asks itself.
    pub background: bool,
}

pub struct Output {
    pub ok: bool,
    pub stdout: String,
    pub stderr: String,
}

impl GitEnv {
    pub fn command(&self, repo: &Path, network: bool) -> Command {
        let mut cmd = Command::new("git");
        cmd.current_dir(repo)
            .env("GIT_TERMINAL_PROMPT", "0")
            .env("GIT_OPTIONAL_LOCKS", "0")
            .env("GIT_EDITOR", "true") // no command may open an editor and wait
            .env("LANGUAGE", "en"); // to be able to recognize error texts (rejected etc.)
        if let Some((name, email)) = &self.identity {
            cmd.arg("-c").arg(format!("user.name={name}"));
            cmd.arg("-c").arg(format!("user.email={email}"));
        }
        if self.background {
            cmd.env("GCM_INTERACTIVE", "never").env("SSH_ASKPASS_REQUIRE", "never").env_remove("SSH_ASKPASS");
        }
        if network {
            if let Some((user, id)) = &self.https {
                cmd.args(["-c", "credential.https://github.com.helper="])
                    .env("GIT_ASKPASS", &self.helper_exe)
                    .env(ASKPASS_USER_ENV, user)
                    .env(GITHUB_PROFILE_ENV, id);
            }
            if let Some(id) = &self.bitbucket_profile {
                cmd.args(["-c", "credential.https://bitbucket.org.helper="])
                    .env("GIT_ASKPASS", &self.helper_exe)
                    .env(BITBUCKET_PROFILE_ENV, id);
            }
            if let Some(key) = &self.ssh_key {
                cmd.env("GIT_SSH_COMMAND", format!("ssh -i \"{}\" -o IdentitiesOnly=yes", slash(key)));
            }
        }
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            cmd.creation_flags(0x0800_0000); // CREATE_NO_WINDOW: don't open a console window
        }
        cmd
    }
}

/// Runs it while reading stdout and stderr together (so a full pipe can't cause a deadlock).
pub fn run(cmd: Command, input: Option<&[u8]>) -> std::io::Result<Output> {
    let out = run_raw(cmd, input)?;
    Ok(output(out.status, &out.stdout, &out.stderr))
}

fn output(status: ExitStatus, stdout: &[u8], stderr: &[u8]) -> Output {
    Output {
        ok: status.success(),
        stdout: String::from_utf8_lossy(stdout).into_owned(),
        stderr: String::from_utf8_lossy(stderr).into_owned(),
    }
}

/// As `run`, but ends git as soon as `wanted` says no; the answer is `None` then. Only for commands that change
/// nothing, because git gets no chance to clean up.
pub(crate) fn run_while(cmd: Command, input: Option<&[u8]>, wanted: impl Fn() -> bool) -> std::io::Result<Option<Output>> {
    let mut child = start(cmd, input)?;
    let (out, err) = (child.stdout.take(), child.stderr.take());
    std::thread::scope(|s| {
        let out = s.spawn(|| read_all(out));
        let err = s.spawn(|| read_all(err));
        while !(out.is_finished() && err.is_finished()) {
            if !wanted() {
                crate::clone::stop(child.id(), true);
                let _ = child.kill();
                child.wait()?;
                return Ok(None);
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        let status = child.wait()?;
        let text = |t: ScopedJoinHandle<std::io::Result<Vec<u8>>>| t.join().unwrap_or_else(|_| Err(std::io::ErrorKind::Other.into()));
        Ok(Some(output(status, &text(out)?, &text(err)?)))
    })
}

fn read_all(from: Option<impl Read>) -> std::io::Result<Vec<u8>> {
    let mut all = Vec::new();
    if let Some(mut from) = from {
        from.read_to_end(&mut all)?;
    }
    Ok(all)
}

/// As `run`, with the output as git wrote it.
pub(crate) fn run_raw(cmd: Command, input: Option<&[u8]>) -> std::io::Result<std::process::Output> {
    start(cmd, input)?.wait_with_output()
}

/// Starts it and hands over the input.
fn start(mut cmd: Command, input: Option<&[u8]>) -> std::io::Result<Child> {
    cmd.stdin(if input.is_some() { Stdio::piped() } else { Stdio::null() })
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let mut child = cmd.spawn()?;
    if let (Some(data), Some(mut stdin)) = (input, child.stdin.take()) {
        // For small inputs (a commit message) and commands that read everything first (a patch); git stops reading
        // when stdin is closed.
        // Git may end before it has read everything, for example when a hook refuses a commit. Its exit code and output
        // say why; the closed pipe doesn't.
        stdin.write_all(data).or_else(|e| if e.kind() == std::io::ErrorKind::BrokenPipe { Ok(()) } else { Err(e) })?;
    }
    Ok(child)
}

pub fn slash(p: &Path) -> String {
    p.to_string_lossy().replace('\\', "/")
}

/// `GIT_ASKPASS` mode: answers git's prompts for a user name / password.
/// Uses only the credentials that belong to the server named in the HTTPS prompt.
pub fn askpass_main(args: &[String], credential: fn(&str, &str, bool) -> Option<String>) -> i32 {
    let prompt = args.get(1).map(|s| s.to_lowercase()).unwrap_or_default();
    let user = prompt.starts_with("username for 'https://");
    if !user && !prompt.starts_with("password for 'https://") { return 1; }
    let value = match prompt_host(&prompt) {
        Some("github.com") if user => std::env::var(ASKPASS_USER_ENV).ok(),
        Some("github.com") => std::env::var(GITHUB_PROFILE_ENV).ok().and_then(|id| credential("github.com", &id, false)),
        Some("bitbucket.org") => std::env::var(BITBUCKET_PROFILE_ENV).ok().and_then(|id| credential("bitbucket.org", &id, user)),
        _ => None,
    };
    let Some(value) = value else { return 1 };
    println!("{value}");
    0
}

/// The server in git's prompt: `Password for 'https://user@github.com': ` → `github.com`.
fn prompt_host(prompt: &str) -> Option<&str> {
    let rest = prompt.split_once("https://")?.1;
    let authority = rest.split(['/', '\'', '?', '#']).next()?;
    let host = authority.rsplit('@').next()?;
    Some(host.strip_suffix(":443").unwrap_or(host))
}

/// `GIT_SEQUENCE_EDITOR` mode: writes the rebase todo list prepared in the UI to git's file.
pub fn sequence_editor_main(args: &[String]) -> i32 {
    let (Some(target), Ok(todo)) = (args.get(2), std::env::var(TODO_ENV)) else {
        return 1;
    };
    match std::fs::copy(todo, target) {
        Ok(_) => 0,
        Err(_) => 1,
    }
}

#[cfg(test)]
mod tests {
    #[cfg(unix)]
    use std::time::{Duration, Instant};

    use super::prompt_host;

    /// More than fits in a pipe, for a command that never reads it.
    #[test]
    fn git_ending_before_it_read_everything_is_not_a_failure_of_its_own() {
        let input = vec![b'x'; 4 * 1024 * 1024];
        let run = |args: &[&str]| {
            let mut cmd = super::GitEnv::default().command(&std::env::temp_dir(), false);
            cmd.args(args);
            super::run(cmd, Some(&input)).unwrap()
        };
        let out = run(&["--version"]);
        assert!(out.ok && out.stdout.starts_with("git version"), "{}", out.stdout);
        let out = run(&["no-such-command"]);
        assert!(!out.ok && out.stderr.contains("no-such-command"), "{}", out.stderr);
    }

    // Not on Windows: there the shell that git starts for the alias isn't always part of its process tree.
    #[cfg(unix)]
    #[test]
    fn git_is_ended_when_nobody_waits_for_it() {
        let run = |alias: &str, limit: Duration| {
            let mut cmd = super::GitEnv::default().command(&std::env::temp_dir(), false);
            cmd.args(["-c", &format!("alias.work={alias}"), "work"]);
            let start = Instant::now();
            let out = super::run_while(cmd, None, || start.elapsed() < limit).unwrap();
            (out, start.elapsed())
        };
        let (out, took) = run("!sleep 60", Duration::from_millis(200));
        assert!(out.is_none() && took < Duration::from_secs(30), "{took:?}");
        let (out, _) = run("!echo out; echo err >&2; exit 3", Duration::from_secs(60));
        let out = out.unwrap();
        assert_eq!((out.ok, out.stdout.as_str(), out.stderr.trim()), (false, "out\n", "err"));
    }

    #[test]
    fn askpass_receives_profile_ids_only_for_network_commands() {
        let env = super::GitEnv {
            https: Some(("example".into(), "work".into())),
            bitbucket_profile: Some("team".into()),
            ..Default::default()
        };
        for network in [false, true] {
            let cmd = env.command(std::path::Path::new("."), network);
            let vars: std::collections::HashMap<_, _> = cmd.get_envs()
                .filter_map(|(k,v)| Some((k.to_str()?, v?.to_str()?))).collect();
            assert_eq!(vars.get(super::GITHUB_PROFILE_ENV).copied(), network.then_some("work"));
            assert_eq!(vars.get(super::BITBUCKET_PROFILE_ENV).copied(), network.then_some("team"));
            assert!(!vars.contains_key("GC_ASKPASS_TOKEN"));
        }
    }

    #[test]
    fn askpass_matches_exact_https_host() {
        assert_eq!(prompt_host("password for 'https://me@bitbucket.org': "), Some("bitbucket.org"));
        assert_ne!(prompt_host("password for 'https://bitbucket.org:1234': "), Some("bitbucket.org"));
        assert_ne!(prompt_host("password for 'https://bitbucket.org.evil.io': "), Some("bitbucket.org"));
        assert_ne!(prompt_host("password for 'https://evil.io/a@bitbucket.org': "), Some("bitbucket.org"));
        assert_eq!(prompt_host("password for 'http://bitbucket.org': "), None);
        assert_eq!(prompt_host("password for 'https://x-access-token@github.com': "), Some("github.com"));
        assert_eq!(prompt_host("username for 'https://github.com': "), Some("github.com"));
        assert_eq!(prompt_host("password for 'https://user@dev.azure.com': "), Some("dev.azure.com"));
        assert_eq!(prompt_host("password for 'https://github.com.evil.io': "), Some("github.com.evil.io"));
        assert_eq!(prompt_host("password: "), None);
    }
}
