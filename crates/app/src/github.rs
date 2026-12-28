//! Creating and listing pull requests (GitHub REST). Uses the profile's token, so work and personal accounts don't
//! get mixed up.

use crate::i18n::t;
use crate::system::github_api;

/// Extracts `owner/repo`. Recognizes https, `git@github.com:`, `ssh://` and ssh host aliases such as
/// `github.com-work`.
pub fn parse_github(url: &str) -> Option<(String, String)> {
    let (host, owner, repo) = crate::hosting::parse(url)?;
    (host == crate::hosting::Host::GitHub).then_some((owner, repo))
}

/// All GitHub API requests: HTTP error codes don't count as `Err` (the caller checks them), and a request drops after
/// 15 s if the network hangs; otherwise the waiting job (PR list, "Connect") would hang forever.
pub fn api() -> &'static ureq::Agent {
    static AGENT: std::sync::OnceLock<ureq::Agent> = std::sync::OnceLock::new();
    AGENT.get_or_init(|| {
        ureq::Agent::config_builder()
            .http_status_as_error(false)
            .timeout_global(Some(std::time::Duration::from_secs(15)))
            .build()
            .into()
    })
}

/// Common headers; authorization if there is a token.
pub fn headers<B>(req: ureq::RequestBuilder<B>, token: Option<&str>) -> ureq::RequestBuilder<B> {
    let req = req.header("Accept", "application/vnd.github+json").header("User-Agent", "GitCachalot");
    match token {
        Some(t) => req.header("Authorization", &format!("Bearer {t}")),
        None => req,
    }
}

pub struct PrRequest {
    pub token: String,
    pub owner: String,
    pub repo: String,
    pub head: String,
    pub base: String,
    pub title: String,
    pub body: String,
}

/// Returns the web address of the PR if it succeeds.
pub fn create_pr(req: &PrRequest) -> Result<String, String> {
    let url = format!("{}/repos/{}/{}/pulls", github_api(), req.owner, req.repo);
    let mut resp = headers(api().post(&url), Some(&req.token))
        .send_json(serde_json::json!({
            "title": req.title, "body": req.body, "head": req.head, "base": req.base,
        }))
        .map_err(|e| e.to_string())?;
    let status = resp.status().as_u16();
    let json: serde_json::Value = resp.body_mut().read_json().map_err(|e| e.to_string())?;
    if status == 201 {
        return json["html_url"].as_str().map(str::to_owned).ok_or_else(|| t("html_url is missing from the response").into());
    }
    let detail = json["errors"][0]["message"].as_str().or(json["message"].as_str()).unwrap_or(t("unknown error"));
    Err(format!("GitHub {status}: {detail}"))
}

/// The GitHub account the token belongs to.
#[derive(Debug, Clone)]
pub struct Account {
    pub login: String,
    pub name: String,
    pub avatar_url: String,
    /// Verified emails, the primary one first. Only the public email if the token has no email permission.
    pub emails: Vec<String>,
}

fn get(url: &str, token: &str) -> Result<(u16, serde_json::Value), String> {
    let mut resp = headers(api().get(url), Some(token)).call().map_err(|e| e.to_string())?;
    let status = resp.status().as_u16();
    let json = resp.body_mut().read_json().unwrap_or(serde_json::Value::Null);
    Ok((status, json))
}

/// Verifies the token and returns the account (Integrations → Connect to GitHub).
pub fn account(token: &str) -> Result<Account, String> {
    let (status, user) = get(&format!("{}/user", github_api()), token)?;
    match status {
        200 => {}
        401 => return Err(t("The token is invalid or has expired").into()),
        _ => return Err(format!("GitHub {status}: {}", user["message"].as_str().unwrap_or(t("unknown error")))),
    }
    let login = user["login"].as_str().ok_or(t("login is missing from the response"))?.to_owned();
    let mut emails = match get(&format!("{}/user/emails", github_api()), token) {
        Ok((200, list)) => parse_emails(&list),
        _ => Vec::new(),
    };
    if let Some(public) = user["email"].as_str().filter(|e| !emails.iter().any(|x| x == e)) {
        emails.push(public.to_owned());
    }
    Ok(Account {
        name: user["name"].as_str().unwrap_or(&login).to_owned(),
        avatar_url: user["avatar_url"].as_str().unwrap_or_default().to_owned(),
        login,
        emails,
    })
}

fn parse_emails(json: &serde_json::Value) -> Vec<String> {
    let Some(list) = json.as_array() else { return Vec::new() };
    let mut out: Vec<(bool, String)> = list
        .iter()
        .filter(|e| e["verified"].as_bool().unwrap_or(false))
        .filter_map(|e| Some((!e["primary"].as_bool().unwrap_or(false), e["email"].as_str()?.to_owned())))
        .collect();
    out.sort_by_key(|(not_primary, _)| *not_primary);
    out.into_iter().map(|(_, e)| e).collect()
}

/// For commits to be linked to the GitHub account, the author email must be one of the account's emails
/// (`<id>+<login>@users.noreply.github.com` counts too).
pub fn email_matches(email: &str, login: &str, emails: &[String]) -> bool {
    let email = email.trim().to_lowercase();
    let noreply = email.strip_suffix("@users.noreply.github.com").is_some_and(|u| u.rsplit('+').next() == Some(&login.to_lowercase()));
    noreply || emails.iter().any(|e| e.to_lowercase() == email)
}

/// An open PR; `head` is the source branch name (without the remote prefix).
#[derive(Debug, Clone)]
pub struct PullRequest {
    pub number: u64,
    pub title: String,
    pub head: String,
    pub base: String,
    pub author: String,
    pub draft: bool,
    pub url: String,
    /// The branch is in another repository than the one the PR is opened in.
    pub fork: bool,
    /// `owner/repo` the branch is in; `None` if that repository was deleted.
    pub head_repo: Option<String>,
}

impl PullRequest {
    /// The local branch it is checked out as. A fork's branch is often called `main` or like one of ours.
    pub fn local_branch(&self) -> String {
        if self.fork { format!("pr/{}", self.number) } else { self.head.clone() }
    }
}

/// Open PRs (at most 100). Without a token it works only for public repositories.
pub fn list_prs(token: Option<&str>, owner: &str, repo: &str) -> Result<Vec<PullRequest>, String> {
    let url = format!("{}/repos/{owner}/{repo}/pulls?state=open&per_page=100", github_api());
    let mut resp = headers(api().get(&url), token).call().map_err(|e| e.to_string())?;
    let status = resp.status().as_u16();
    let json: serde_json::Value = resp.body_mut().read_json().map_err(|e| e.to_string())?;
    match status {
        200 => Ok(parse_prs(&json)),
        // A private repository returns 404 without a token (or with one that has no access).
        401 | 404 => Err(t("Can't access the repository; check the GitHub token in the profile settings").into()),
        _ => Err(format!("GitHub {status}: {}", json["message"].as_str().unwrap_or(t("unknown error")))),
    }
}

/// Every repository the account can reach, as `(owner, name)`: its own, those of its organizations and those it was
/// invited to. Asks for page after page for as long as they are `wanted`.
pub fn list_repos(token: &str, wanted: impl Fn() -> bool) -> Result<Vec<(String, String)>, String> {
    let mut out = Vec::new();
    for page in 1.. {
        if !wanted() {
            break;
        }
        let url = format!("{}/user/repos?per_page=100&page={page}", github_api());
        let mut resp = headers(api().get(&url), Some(token)).call().map_err(|e| e.to_string())?;
        let status = resp.status().as_u16();
        let more = resp.headers().get_all("link").iter().any(|l| l.to_str().is_ok_and(|l| l.contains("rel=\"next\"")));
        let json: serde_json::Value = resp.body_mut().read_json().map_err(|_| format!("GitHub {status}"))?;
        match status {
            200 => {}
            401 => return Err(t("The token is invalid or has expired").into()),
            _ => return Err(format!("GitHub {status}: {}", json["message"].as_str().unwrap_or(t("unknown error")))),
        }
        let text = |v: &serde_json::Value| v.as_str().map(str::to_owned);
        out.extend(json.as_array().into_iter().flatten().filter_map(|r| Some((text(&r["owner"]["login"])?, text(&r["name"])?))));
        if !more {
            break;
        }
    }
    Ok(out)
}

fn parse_prs(json: &serde_json::Value) -> Vec<PullRequest> {
    let Some(list) = json.as_array() else { return Vec::new() };
    list.iter()
        .filter_map(|p| {
            let repo = |side: &str| p[side]["repo"]["full_name"].as_str();
            Some(PullRequest {
                fork: repo("head") != repo("base"),
                head_repo: repo("head").map(str::to_owned),
                number: p["number"].as_u64()?,
                title: p["title"].as_str()?.to_owned(),
                head: p["head"]["ref"].as_str()?.to_owned(),
                base: p["base"]["ref"].as_str()?.to_owned(),
                author: p["user"]["login"].as_str().unwrap_or("").to_owned(),
                draft: p["draft"].as_bool().unwrap_or(false),
                url: p["html_url"].as_str()?.to_owned(),
            })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::{email_matches, parse_emails, parse_github, parse_prs};

    #[test]
    fn verified_emails_primary_first() {
        let json = serde_json::json!([
            {"email": "b@x.com", "verified": true, "primary": false},
            {"email": "c@x.com", "verified": false, "primary": false},
            {"email": "a@x.com", "verified": true, "primary": true}
        ]);
        assert_eq!(parse_emails(&json), vec!["a@x.com", "b@x.com"]);
    }

    #[test]
    fn email_match_includes_noreply() {
        let emails = vec!["Ali@X.com".to_owned()];
        assert!(email_matches("ali@x.com", "ali", &emails));
        assert!(email_matches("123+Ali@users.noreply.github.com", "ali", &[]));
        assert!(email_matches("ali@users.noreply.github.com", "ali", &[]));
        assert!(!email_matches("veli@x.com", "ali", &emails));
    }

    #[test]
    fn parses_pull_list() {
        let json = serde_json::json!([
            {"number": 7, "title": "Ekle", "head": {"ref": "feature/x"}, "base": {"ref": "main"},
             "user": {"login": "ali"}, "draft": true, "html_url": "https://github.com/a/b/pull/7"},
            {"number": "bozuk"},
            {"number": 8, "title": "Fork", "head": {"ref": "main", "repo": {"full_name": "veli/b"}},
             "base": {"ref": "main", "repo": {"full_name": "a/b"}}, "html_url": "https://github.com/a/b/pull/8"},
            {"number": 9, "title": "Deleted fork", "head": {"ref": "main", "repo": null},
             "base": {"ref": "main", "repo": {"full_name": "a/b"}}, "html_url": "https://github.com/a/b/pull/9"}
        ]);
        let prs = parse_prs(&json);
        assert_eq!(prs.len(), 3);
        assert_eq!((prs[0].fork, prs[0].local_branch()), (false, "feature/x".into()));
        assert_eq!((prs[1].fork, prs[1].local_branch(), prs[1].head_repo.as_deref()), (true, "pr/8".into(), Some("veli/b")));
        assert_eq!((prs[2].fork, prs[2].head_repo.as_deref()), (true, None));
        assert_eq!((prs[0].number, prs[0].head.as_str(), prs[0].draft), (7, "feature/x", true));
    }

    #[test]
    fn parses_common_remote_forms() {
        let want = Some(("acme".to_owned(), "web".to_owned()));
        assert_eq!(parse_github("https://github.com/acme/web.git"), want);
        assert_eq!(parse_github("https://github.com/acme/web"), want);
        assert_eq!(parse_github("git@github.com:acme/web.git"), want);
        assert_eq!(parse_github("ssh://git@github.com/acme/web.git"), want);
        assert_eq!(parse_github("git@github.com-is:acme/web.git"), want);
        assert_eq!(parse_github("https://gitlab.com/acme/web.git"), None);
    }
}
