use gc_git::{Oid, Op, RepoSnapshot};

use crate::github::PullRequest;
use crate::sidebar::remote_of;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Host {
    GitHub,
    Bitbucket,
}

impl Host {
    pub fn label(self) -> &'static str {
        match self {
            Host::GitHub => "GitHub",
            Host::Bitbucket => "Bitbucket",
        }
    }
}

/// The service to sign in to when git couldn't clone `url` for lack of credentials. Not for SSH, which uses a key.
pub fn sign_in_for(url: &str, error: &str) -> Option<Host> {
    web_host(url).filter(|_| gc_git::FetchProblem::of(error) == gc_git::FetchProblem::SignIn)
}

/// The service behind an address that is reached with an account.
pub fn web_host(url: &str) -> Option<Host> {
    let url = clone_url(url);
    let (scheme, _) = url.split_once("://")?;
    parse(&url).map(|(host, ..)| host).filter(|_| scheme.starts_with("http"))
}

pub fn primary(snap: &RepoSnapshot) -> Option<&(String, String)> {
    snap.remotes.iter().find(|(name, _)| name == "origin").or(snap.remotes.first())
}

pub fn repository(snap: &RepoSnapshot) -> Option<(Host, String, String)> {
    parse(&primary(snap)?.1)
}

/// Where a commit can be seen in the browser: the first hosted remote (`origin` before the others) with a
/// branch that contains it. The address is `None` while no such branch is known, because the page wouldn't
/// exist; the whole result is `None` when no remote is hosted on a known site.
pub fn commit_page(snap: &RepoSnapshot, id: Oid) -> Option<(Host, Option<String>)> {
    let mut remotes: Vec<_> = snap.remotes.iter().filter_map(|(name, url)| Some((name.as_str(), parse(url)?))).collect();
    remotes.sort_by_key(|(name, _)| *name != "origin");
    let first = remotes.first()?.1.0;
    let found = remotes.into_iter().find(|(name, _)| on_remote(snap, name, id));
    Some(found.map_or((first, None), |(_, (host, owner, repo))| {
        let url = match host {
            Host::GitHub => format!("https://github.com/{owner}/{repo}/commit/{id}"),
            Host::Bitbucket => format!("https://bitbucket.org/{owner}/{repo}/commits/{id}"),
        };
        (host, Some(url))
    }))
}

/// Fetches the pull request and switches to it. `None` if there is nowhere to fetch it from.
pub fn checkout_pr(snap: &RepoSnapshot, pr: &PullRequest) -> Option<Op> {
    let (remote, url) = primary(snap)?;
    let (host, owner, repo) = parse(url)?;
    let (source, head) = match (pr.fork, host) {
        (false, _) => (remote.clone(), format!("refs/heads/{}", pr.head)),
        // GitHub also keeps the commits in the repository the pull request is opened in.
        (true, Host::GitHub) => (remote.clone(), format!("refs/pull/{}/head", pr.number)),
        (true, Host::Bitbucket) => (sibling_url(url, &owner, &repo, pr.head_repo.as_deref()?)?, format!("refs/heads/{}", pr.head)),
    };
    Some(Op::CheckoutPullRequest { branch: pr.local_branch(), source, head })
}

/// The address of `other` (`owner/repo`) on the same site, reached the same way as `url`: same SSH alias or user.
fn sibling_url(url: &str, owner: &str, repo: &str, other: &str) -> Option<String> {
    let url = clone_url(url);
    let path = format!("{owner}/{repo}");
    let at = url.rfind(&path)?;
    let sibling = format!("{}{other}{}", &url[..at], &url[at + path.len()..]);
    let (host, owner, repo) = parse(&sibling)?;
    (host == parse(&url)?.0 && format!("{owner}/{repo}") == other).then_some(sibling)
}

/// Does a remote-tracking branch of `remote` contain the commit? Asked of the repository, not of the loaded
/// commits: while a branch is in focus, the remote branches may not be among those.
fn on_remote(snap: &RepoSnapshot, remote: &str, id: Oid) -> bool {
    let names = || snap.remotes.iter().map(|(n, _)| n.as_str());
    let tips: Vec<Oid> = snap.branches.iter().filter(|b| remote_of(names(), b).is_some_and(|(r, _)| r == remote)).map(|b| b.target).collect();
    gc_git::is_contained(&snap.workdir, id, &tips).unwrap_or(false)
}

pub fn parse(url: &str) -> Option<(Host, String, String)> {
    parse_remote(&clone_url(url))
}

fn parse_remote(url: &str) -> Option<(Host, String, String)> {
    let (authority, path, ssh) = if let Some((scheme, rest)) = url.split_once("://") {
        if !matches!(scheme, "ssh" | "https" | "http" | "git") {
            return None;
        }
        let (authority, path) = rest.split_once('/')?;
        (authority, path, scheme == "ssh")
    } else {
        let (authority, path) = url.split_once(':')?;
        (authority, path, true)
    };
    if authority.contains(['/', '\\', '?', '#']) { return None; }
    let host = authority.rsplit('@').next()?.to_ascii_lowercase();
    let host = match host.as_str() {
        "github.com" | "github.com:443" | "github.com:22" => Host::GitHub,
        "bitbucket.org" | "bitbucket.org:443" | "bitbucket.org:22" => Host::Bitbucket,
        "altssh.bitbucket.org:443" if ssh => Host::Bitbucket,
        alias if ssh && alias.starts_with("github.com-") => Host::GitHub,
        alias if ssh && alias.starts_with("bitbucket.org-") => Host::Bitbucket,
        _ => return None,
    };
    let path = path.trim_end_matches('/');
    let (owner, repo) = path.strip_suffix(".git").unwrap_or(path).split_once('/')?;
    for part in [owner, repo] {
        if matches!(part, "" | "." | "..") || !part.bytes().all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b)) {
            return None;
        }
    }
    Some((host, owner.to_owned(), repo.to_owned()))
}

pub fn clone_url(input: &str) -> String {
    let url = input.trim();
    // /src/<branch>/<file> is used only in the Bitbucket web interface.
    if let Some(rest) = url.strip_prefix("https://")
        && let Some((authority, path)) = rest.split_once('/')
        && authority.eq_ignore_ascii_case("bitbucket.org")
        && let Some((owner, rest)) = path.split_once('/')
        && let Some((repo, tail)) = rest.split_once('/')
        && (tail == "src" || tail.starts_with("src/"))
    {
        let root = format!("https://bitbucket.org/{owner}/{repo}");
        if let Some((Host::Bitbucket, owner, repo)) = parse_remote(&root) {
            return format!("https://bitbucket.org/{owner}/{repo}.git");
        }
    }
    url.to_owned()
}

#[test]
fn bitbucket_source_links_clone_the_repository() {
    let repo = "https://bitbucket.org/team/app.example.com";
    for suffix in ["/src/master/", "/src/feature/ui/README.md?at=feature#L1"] {
        let input = format!("{repo}{suffix}");
        let url = clone_url(&input);
        assert_eq!(url, format!("{repo}.git"));
        assert_eq!(gc_git::repo_dir_name(&url), "app.example.com");
        assert_eq!(parse(&input), parse(&url));
    }
    for url in ["git@bitbucket.org:team/app.git", "https://me@bitbucket.org/team/app.git",
                "https://bitbucket.org/src/repo.git", "https://example.org/a/b/src/master/"] {
        assert_eq!(clone_url(url), url);
    }
}

#[test]
fn cloud_remotes() {
    for remote in ["https://me@bitbucket.org/team/web.git", "git@bitbucket.org:team/web.git",
        "ssh://git@bitbucket.org/team/web", "ssh://git@altssh.bitbucket.org:443/team/web.git"] {
        assert_eq!(parse(remote), Some((Host::Bitbucket, "team".into(), "web".into())));
    }
    for remote in ["https://bitbucket.org.evil.test/a/b", "https://bitbucket.org@other.test/a/b",
        "https://github.com/a/b/extra", "https://bitbucket.org/../user", "https://other.test/bitbucket.org/a/b"] {
        assert_eq!(parse(remote), None);
    }
}

#[test]
fn a_clone_without_credentials_leads_to_the_right_service() {
    // What git says when no window may open, with and without Git Credential Manager.
    let refused = "Cloning into 'web'...\nfatal: Cannot prompt because user interactivity has been disabled.\nfatal: could not read Username for 'https://github.com': terminal prompts disabled";
    assert_eq!(sign_in_for("https://github.com/acme/web.git", refused), Some(Host::GitHub));
    assert_eq!(sign_in_for("https://bitbucket.org/acme/web/src/main/", refused), Some(Host::Bitbucket));
    assert_eq!(sign_in_for("https://github.com/acme/web.git", "fatal: Authentication failed for 'https://github.com/acme/web.git/'"), Some(Host::GitHub));
    // No account helps here.
    assert_eq!(sign_in_for("https://github.com/acme/web.git", "fatal: unable to access 'https://github.com/': Could not resolve host: github.com"), None);
    assert_eq!(sign_in_for("git@github.com:acme/web.git", "git@github.com: Permission denied (publickey)."), None);
    assert_eq!(sign_in_for("https://git.example.com/acme/web.git", refused), None);
}

#[test]
fn a_fork_is_reached_like_the_remote() {
    for (url, fork) in [
        ("https://me@bitbucket.org/team/web.git", "https://me@bitbucket.org/bob/web-2.git"),
        ("git@bitbucket.org-work:team/web.git", "git@bitbucket.org-work:bob/web-2.git"),
        ("ssh://git@altssh.bitbucket.org:443/team/web", "ssh://git@altssh.bitbucket.org:443/bob/web-2"),
        ("https://bitbucket.org/team/web/src/main/", "https://bitbucket.org/bob/web-2.git"),
    ] {
        assert_eq!(sibling_url(url, "team", "web", "bob/web-2").as_deref(), Some(fork));
    }
    for odd in ["", "bob", "bob/web/extra", "../web", "@evil.test/a/b"] {
        assert_eq!(sibling_url("https://bitbucket.org/team/web.git", "team", "web", odd), None, "{odd}");
    }
}

#[test]
fn commit_pages_exist_only_for_pushed_commits() {
    use gc_git::{GitEnv, Op};
    let dir = std::env::temp_dir().join(format!("gc-commit-page-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let env = GitEnv { identity: Some(("t".into(), "t@example.com".into())), ..GitEnv::default() };
    gc_git::init_repo(&dir, &env).unwrap();
    let git = |args: &[&str]| {
        let mut cmd = env.command(&dir, false);
        cmd.args(args);
        let out = gc_git::run(cmd, None).unwrap();
        assert!(out.ok, "{}", out.stderr);
    };
    let load = || gc_git::load(&dir, 100).unwrap();
    let commit = |n: &str| {
        std::fs::write(dir.join(n), n).unwrap();
        gc_git::run_op(&dir, &env, &Op::Commit { message: n.into(), amend: false, all: true }).unwrap();
        load().head_id.unwrap()
    };
    let track = |name: &str, id: Oid| git(&["update-ref", &format!("refs/remotes/{name}"), &id.to_string()]);
    let page = |id| commit_page(&load(), id);

    let base = commit("base");
    git(&["branch", "side"]);
    let old = commit("old");
    git(&["checkout", "-q", "side"]);
    let side = commit("side");
    git(&["checkout", "-q", "-"]);
    git(&["merge", "-q", "--no-ff", "-m", "merge", "side"]);
    let merge = load().head_id.unwrap();
    let local = commit("local");
    std::fs::write(dir.join("wip"), "wip").unwrap();
    assert_eq!(page(old), None);

    // A remote on another site is passed over; its branches don't count for the others.
    git(&["remote", "add", "elsewhere", "https://git.example.com/a/b.git"]);
    track("elsewhere/main", local);
    assert_eq!(page(old), None);
    git(&["remote", "add", "fork", "git@bitbucket.org:team/web.git"]);
    git(&["remote", "add", "origin", "git@github.com-work:me/app.git"]);
    assert_eq!(page(old), Some((Host::GitHub, None)));

    let github = |id| Some((Host::GitHub, Some(format!("https://github.com/me/app/commit/{id}"))));
    let bitbucket = |id| Some((Host::Bitbucket, Some(format!("https://bitbucket.org/team/web/commits/{id}"))));
    track("origin/feature/x", old);
    assert_eq!((page(base), page(old)), (github(base), github(old)));
    assert_eq!((page(side), page(merge)), (Some((Host::GitHub, None)), Some((Host::GitHub, None))));
    // Only the fork has these; both parents of a pushed merge are there too. `origin` still comes first.
    track("fork/main", merge);
    assert_eq!((page(side), page(merge), page(old)), (bitbucket(side), bitbucket(merge), github(old)));
    assert_eq!(page(local), Some((Host::GitHub, None)));

    // With `side` in focus, the fork's branch that contains it is not in the graph.
    let focused = gc_git::load_focused(&dir, 100, &["refs/heads/side".into()]).unwrap();
    assert_eq!(commit_page(&focused, side), bitbucket(side));

    // A remote whose name starts with another one's keeps its own branches (newer git refuses to add one).
    git(&["config", "remote.origin/eu.url", "https://git.example.com/c/d.git"]);
    track("origin/eu/main", local);
    assert_eq!(page(local), Some((Host::GitHub, None)));
    let _ = std::fs::remove_dir_all(&dir);
}
