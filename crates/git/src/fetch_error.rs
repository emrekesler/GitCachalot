//! Why a fetch failed: which remotes it was, and what kind of problem git describes.

use std::collections::BTreeMap;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FetchProblem {
    /// No network, or the server doesn't answer.
    Unreachable,
    /// The server wants other credentials or another SSH key.
    SignIn,
    /// The SSH key of the server is unknown or has changed.
    HostKey,
    NotFound,
    Other,
}

impl FetchProblem {
    /// Reads it from git's (English) output.
    pub fn of(message: &str) -> Self {
        let m = message.to_lowercase();
        let has = |parts: &[&str]| parts.iter().any(|p| m.contains(p));
        if has(&["host key verification failed"]) {
            Self::HostKey
        } else if has(&[
            "authentication failed", "could not read username", "could not read password", "permission denied (",
            "invalid username or", "returned error: 401", "returned error: 403",
        ]) {
            Self::SignIn
        } else if has(&["repository not found", "' not found", "does not appear to be a git repository", "returned error: 404"]) {
            Self::NotFound
        } else if has(&[
            "could not resolve", "couldn't resolve", "name resolution", "failed to connect", "couldn't connect", "could not connect",
            "connection refused", "connection reset", "connection was reset", "timed out", "network is unreachable", "no route to host",
        ]) {
            Self::Unreachable
        } else {
            Self::Other
        }
    }
}

/// The remotes among `remotes` that a failed `git fetch` names, each with its own part of the output.
/// Git names none when it fetched only one or failed before starting; then all of them get the whole message.
pub fn fetch_failures(message: &str, remotes: &[String]) -> BTreeMap<String, String> {
    let mut failures = BTreeMap::new();
    let mut part = Vec::new();
    for line in message.lines() {
        if let Some(name) = failed_remote(line).filter(|n| remotes.iter().any(|r| r == n)) {
            let text = part.join("\n").trim().to_owned();
            part.clear();
            failures.insert(name.to_owned(), if text.is_empty() { line.to_owned() } else { text });
        } else if !progress(line) {
            part.push(line);
        }
    }
    if failures.is_empty() {
        let text = part.join("\n").trim().to_owned();
        let text = if text.is_empty() { message.to_owned() } else { text };
        failures.extend(remotes.iter().map(|r| (r.clone(), text.clone())));
    }
    failures
}

/// `error: could not fetch origin`, or `could not fetch 'origin' (exit code: 128)` when fetching in parallel.
fn failed_remote(line: &str) -> Option<&str> {
    let line = line.strip_prefix("error: ").unwrap_or(line);
    let name = line.strip_prefix("could not fetch ").or_else(|| line.strip_prefix("Could not fetch "))?;
    let quoted = name.strip_prefix('\'').and_then(|n| n.rsplit_once("' (exit code"));
    Some(quoted.map_or(name, |(n, _)| n).trim())
}

/// Lines about what was fetched, also from the remotes that worked.
fn progress(line: &str) -> bool {
    line.starts_with("Fetching ") || line.starts_with("From ") || (line.starts_with(' ') && line.contains(" -> "))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn names(list: &[&str]) -> Vec<String> {
        list.iter().map(|s| (*s).to_owned()).collect()
    }

    #[test]
    fn each_failed_remote_gets_its_own_message() {
        let remotes = names(&["origin", "backup", "good"]);
        let offline = "fatal: unable to access 'https://x.test/a.git/': Could not resolve host: x.test";
        let missing = "fatal: '/nope' does not appear to be a git repository\nfatal: Could not read from remote repository.";
        let sequential = format!(
            "Fetching origin\nFetching good\nFetching backup\n{offline}\nerror: could not fetch origin\n\
             From /srv/good\n   1a2b3c4..5d6e7f8  main       -> good/main\n{missing}\nerror: could not fetch backup"
        );
        let parallel = format!(
            "Fetching origin\n{offline}\ncould not fetch 'origin' (exit code: 128)\n{missing}\ncould not fetch 'backup' (exit code: 128)"
        );
        for output in [sequential, parallel] {
            let failures = fetch_failures(&output, &remotes);
            assert_eq!(failures.len(), 2, "{output}");
            assert_eq!((failures["origin"].as_str(), failures["backup"].as_str()), (offline, missing));
        }
    }

    #[test]
    fn a_message_that_names_no_remote_belongs_to_all() {
        let failures = fetch_failures("Couldn't run git: not found", &names(&["a", "b"]));
        assert_eq!(failures.len(), 2);
        assert!(failures.values().all(|m| m == "Couldn't run git: not found"));
        // A name that isn't one of the remotes asked about must not hide the failure.
        assert_eq!(fetch_failures("fatal: x\nerror: could not fetch other", &names(&["a"])).len(), 1);
        assert!(!fetch_failures("", &names(&["a"])).is_empty());
    }

    #[test]
    fn problems_are_recognized() {
        use FetchProblem::*;
        let tail = "\nfatal: Could not read from remote repository.\n\nPlease make sure you have the correct access rights\nand the repository exists.";
        for (message, problem) in [
            ("fatal: unable to access 'https://x/': Could not resolve host: x", Unreachable),
            ("ssh: Could not resolve hostname x: No such host is known.", Unreachable),
            ("ssh: connect to host x port 22: Connection timed out", Unreachable),
            ("fatal: unable to access 'https://x/': Failed to connect to x port 443 after 21 ms: Couldn't connect to server", Unreachable),
            ("git@github.com: Permission denied (publickey).", SignIn),
            ("fatal: could not read Username for 'https://github.com': terminal prompts disabled", SignIn),
            ("fatal: Authentication failed for 'https://x/'", SignIn),
            ("Host key verification failed.", HostKey),
            ("ERROR: Repository not found.", NotFound),
            ("fatal: repository 'https://x/y.git/' not found", NotFound),
            ("fatal: '/nope' does not appear to be a git repository", NotFound),
            ("error: cannot open '.git/FETCH_HEAD': Permission denied", Other),
            ("fatal: unable to access 'https://x/': SSL certificate problem: certificate has expired", Other),
        ] {
            assert_eq!(FetchProblem::of(&format!("{message}{tail}")), problem, "{message}");
        }
    }

    /// The names are read from what the installed git really prints.
    #[test]
    fn real_fetch_names_the_failing_remote() {
        use crate::{run_op, GitEnv, Op};

        let root = std::env::temp_dir().join(format!("gc-fetch-failures-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let repo = root.join("repo");
        for dir in [&repo, &root.join("good")] {
            std::fs::create_dir_all(dir).unwrap();
            git2::Repository::init(dir).unwrap();
        }
        let env = GitEnv::default();
        for (name, dir) in [("good", "good"), ("gone", "missing")] {
            run_op(&repo, &env, &Op::AddRemote { name: name.into(), url: root.join(dir).to_string_lossy().into_owned() }).unwrap();
        }
        let error = run_op(&repo, &env, &Op::Fetch).unwrap_err().message;
        let failures = fetch_failures(&error, &names(&["good", "gone"]));
        let _ = std::fs::remove_dir_all(&root);
        assert_eq!(failures.keys().collect::<Vec<_>>(), ["gone"], "{error}");
        assert_eq!(FetchProblem::of(&failures["gone"]), FetchProblem::NotFound, "{error}");
    }
}
