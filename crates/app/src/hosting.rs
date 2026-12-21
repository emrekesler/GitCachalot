use gc_git::RepoSnapshot;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Host {
    GitHub,
    Bitbucket,
}

pub fn primary(snap: &RepoSnapshot) -> Option<&(String, String)> {
    snap.remotes.iter().find(|(name, _)| name == "origin").or(snap.remotes.first())
}

pub fn repository(snap: &RepoSnapshot) -> Option<(Host, String, String)> {
    parse(&primary(snap)?.1)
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
    // /src/<dal>/<dosya> yalnızca Bitbucket web arayüzünde kullanılır.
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
