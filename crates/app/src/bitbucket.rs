//! Bitbucket Cloud REST v2. Git HTTPS uses a different username from REST.
use base64::{Engine, engine::general_purpose::STANDARD};
use serde_json::{Value, json};

use crate::clone_picker::Choice;
use crate::github::{PrRequest, PullRequest};
use crate::i18n::t;

fn authorization(email: &str, token: &str) -> String {
    if email.is_empty() {
        format!("Bearer {token}")
    } else {
        format!("Basic {}", STANDARD.encode(format!("{email}:{token}")))
    }
}

fn request(path: &str, auth: Option<(&str, &str)>, body: Option<Value>) -> Result<Value, String> {
    let url = format!("{}/{path}", crate::system::bitbucket_api());
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .max_redirects(0)
        .http_status_as_error(false)
        .timeout_global(Some(std::time::Duration::from_secs(15)))
        .build().into();
    // OAuth uses Bearer. Only manual API tokens need an Atlassian account email.
    let credentials = auth.map(|(email, token)| authorization(email, token));
    let response = match body {
        Some(data) => agent.post(&url)
            .header("Authorization", credentials.ok_or(t("Connect Bitbucket Cloud in Integrations."))?)
            .send_json(data),
        None => {
            let mut req = agent.get(&url);
            if let Some(value) = credentials {
                req = req.header("Authorization", value);
            }
            req.call()
        }
    };
    let mut resp = response.map_err(|e| e.to_string())?;
    let status = resp.status().as_u16();
    if auth.is_some_and(|(email, _)| email.is_empty()) && matches!(status, 401 | 403) {
        return Err(format!("Bitbucket {status} · {}", t("Check the connected account and OAuth permissions.")));
    }
    if path == "user" && matches!(status, 401 | 403) {
        return Err(format!("Bitbucket {status} · {}", t("Check your Atlassian email and make sure your scoped API token includes read:user:bitbucket.")));
    }
    if path.starts_with("user/workspaces") && matches!(status, 401 | 403) {
        return Err(format!("Bitbucket {status} · {}", t("Check that your scoped API token includes read:workspace:bitbucket.")));
    }
    if matches!(status, 401 | 403 | 404) {
        return Err(format!("Bitbucket {status} · {}", t("Check the Atlassian email, API token and access permissions.")));
    }
    let data: Value = resp.body_mut().read_json().map_err(|_| format!("Bitbucket {status}"))?;
    if !resp.status().is_success() {
        return Err(format!("Bitbucket {status} · {}", data["error"]["message"].as_str().unwrap_or(t("unknown error"))));
    }
    Ok(data)
}

pub fn account(email: &str, token: &str) -> Result<String, String> {
    let user = request("user", Some((email, token)), None)?;
    user["display_name"].as_str().or(user["nickname"].as_str()).map(str::to_owned)
        .ok_or_else(|| t("Invalid Bitbucket response").into())
}

/// All pages of a list, for as long as they are `wanted`.
fn pages(path: &str, auth: (&str, &str), wanted: impl Fn() -> bool, parse: fn(&Value) -> Option<Choice>) -> Result<Vec<Choice>, String> {
    let mut out = Vec::new();
    for page in 1.. {
        if !wanted() {
            break;
        }
        let data = request(&format!("{path}?pagelen=100&page={page}"), Some(auth), None)?;
        out.extend(data["values"].as_array().ok_or(t("Invalid Bitbucket response"))?.iter().filter_map(parse));
        if data["next"].as_str().is_none() {
            break;
        }
    }
    Ok(out)
}

fn parse_choice(v: &Value) -> Option<Choice> {
    let id = v["slug"].as_str()?;
    Some(Choice { id: id.into(), name: v["name"].as_str().unwrap_or(id).into() })
}

/// The workspaces the account is in. Each entry is a membership that holds the workspace.
pub fn list_workspaces(email: &str, token: &str, wanted: impl Fn() -> bool) -> Result<Vec<Choice>, String> {
    pages("user/workspaces", (email, token), wanted, |v| parse_choice(&v["workspace"]).or_else(|| parse_choice(v)))
}

pub fn list_repos(email: &str, token: &str, workspace: &str, wanted: impl Fn() -> bool) -> Result<Vec<Choice>, String> {
    pages(&format!("repositories/{workspace}"), (email, token), wanted, parse_choice)
}

fn web_url(pr: &Value) -> Option<String> {
    pr["links"]["html"]["href"].as_str().filter(|s| s.starts_with("https://bitbucket.org/")).map(str::to_owned)
}

fn parse_prs(data: &Value) -> Result<Vec<PullRequest>, String> {
    let values = data["values"].as_array().ok_or(t("Invalid Bitbucket response"))?;
    let repo = |pr: &Value, side: &str| pr[side]["repository"]["full_name"].as_str().map(str::to_owned);
    Ok(values.iter().filter_map(|pr| Some(PullRequest {
        fork: repo(pr, "source") != repo(pr, "destination"),
        head_repo: repo(pr, "source"),
        number: pr["id"].as_u64()?,
        title: pr["title"].as_str()?.into(),
        head: pr["source"]["branch"]["name"].as_str()?.into(),
        base: pr["destination"]["branch"]["name"].as_str()?.into(),
        author: pr["author"]["display_name"].as_str().unwrap_or_default().into(),
        draft: pr["draft"].as_bool().unwrap_or(false),
        url: web_url(pr)?,
    })).collect())
}

pub fn list_prs(email: &str, token: Option<&str>, owner: &str, repo: &str) -> Result<Vec<PullRequest>, String> {
    let path = format!("repositories/{owner}/{repo}/pullrequests?state=OPEN&pagelen=100");
    parse_prs(&request(&path, token.map(|tok| (email, tok)), None)?)
}

fn payload(req: &PrRequest) -> Value {
    json!({
        "title": req.title, "description": req.body,
        "source": {"branch": {"name": req.head}},
        "destination": {"branch": {"name": req.base}},
    })
}

pub fn create_pr(email: &str, req: &PrRequest) -> Result<String, String> {
    let path = format!("repositories/{}/{}/pullrequests", req.owner, req.repo);
    let pr = request(&path, Some((email, &req.token)), Some(payload(req)))?;
    web_url(&pr).ok_or_else(|| t("Invalid Bitbucket response").into())
}

#[test]
fn pull_request_mapping() {
    let req = PrRequest {
        token: "secret".into(), owner: "a".into(), repo: "b".into(), head: "feature/test".into(),
        base: "main".into(), title: "Update".into(), body: "Changes".into(),
    };
    let mut pr = payload(&req);
    assert_eq!(pr["source"]["branch"]["name"], "feature/test");
    assert_eq!(pr["destination"]["branch"]["name"], "main");
    assert!(!pr.to_string().contains("secret"));
    pr["id"] = json!(7);
    pr["links"] = json!({"html":{"href":"https://bitbucket.org/a/b/pull-requests/7"}});
    let list = parse_prs(&json!({"values":[pr, {}]})).unwrap();
    assert_eq!(list.len(), 1);
    assert_eq!(list[0].head, req.head);
    assert_eq!(list[0].base, req.base);
    assert!(parse_prs(&json!({})).is_err());
    assert!(web_url(&json!({"links":{"html":{"href":"file:///tmp/test"}}})).is_none());
}

#[test]
fn auth_scheme() {
    assert_eq!(authorization("", "demo"), "Bearer demo");
    assert_eq!(authorization("a@b", "demo"), "Basic YUBiOmRlbW8=");
}
