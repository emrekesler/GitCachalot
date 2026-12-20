//! Pull request açma ve listeleme (GitHub REST). Profilin token'ı kullanılır, böylece iş/kişisel hesap karışmaz.

use crate::i18n::t;

/// `owner/repo` çıkarır. https, `git@github.com:`, `ssh://` ve `github.com-is` gibi ssh host alias'larını tanır.
pub fn parse_github(url: &str) -> Option<(String, String)> {
    let rest = url.split_once("github.com")?.1;
    let rest = rest.trim_start_matches(|c: char| c != ':' && c != '/');
    let rest = rest.trim_start_matches([':', '/']).trim_end_matches('/');
    let rest = rest.strip_suffix(".git").unwrap_or(rest);
    let (owner, repo) = rest.split_once('/')?;
    (!owner.is_empty() && !repo.is_empty()).then(|| (owner.to_owned(), repo.to_owned()))
}

/// Tüm GitHub API istekleri: HTTP hata kodları `Err` sayılmaz (çağıran bakar) ve ağ takılırsa
/// istek 15 sn'de düşer; yoksa bekleyen iş (PR listesi, "Bağlan") sonsuza dek asılı kalır.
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

/// Ortak başlıklar; token varsa yetkilendirme.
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

/// Başarılıysa PR'ın web adresini döndürür.
pub fn create_pr(req: &PrRequest) -> Result<String, String> {
    let url = format!("https://api.github.com/repos/{}/{}/pulls", req.owner, req.repo);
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

/// Token'ın ait olduğu GitHub hesabı.
#[derive(Debug, Clone)]
pub struct Account {
    pub login: String,
    pub name: String,
    pub avatar_url: String,
    /// Doğrulanmış e-postalar, birincil olan başta. Token'ın e-posta izni yoksa yalnız herkese açık e-posta.
    pub emails: Vec<String>,
}

fn get(url: &str, token: &str) -> Result<(u16, serde_json::Value), String> {
    let mut resp = headers(api().get(url), Some(token)).call().map_err(|e| e.to_string())?;
    let status = resp.status().as_u16();
    let json = resp.body_mut().read_json().unwrap_or(serde_json::Value::Null);
    Ok((status, json))
}

/// Token'ı doğrular ve hesabı döndürür (Entegrasyonlar → GitHub'a bağlan).
pub fn account(token: &str) -> Result<Account, String> {
    let (status, user) = get("https://api.github.com/user", token)?;
    match status {
        200 => {}
        401 => return Err(t("The token is invalid or has expired").into()),
        _ => return Err(format!("GitHub {status}: {}", user["message"].as_str().unwrap_or(t("unknown error")))),
    }
    let login = user["login"].as_str().ok_or(t("login is missing from the response"))?.to_owned();
    let mut emails = match get("https://api.github.com/user/emails", token) {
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

/// Commit'lerin GitHub hesabına bağlanması için yazar e-postası hesabın e-postalarından biri olmalı
/// (`<id>+<login>@users.noreply.github.com` da sayılır).
pub fn email_matches(email: &str, login: &str, emails: &[String]) -> bool {
    let email = email.trim().to_lowercase();
    let noreply = email.strip_suffix("@users.noreply.github.com").is_some_and(|u| u.rsplit('+').next() == Some(&login.to_lowercase()));
    noreply || emails.iter().any(|e| e.to_lowercase() == email)
}

/// Açık bir PR; `head` kaynak branch adı (remote öneki olmadan).
#[derive(Debug, Clone)]
pub struct PullRequest {
    pub number: u64,
    pub title: String,
    pub head: String,
    pub base: String,
    pub author: String,
    pub draft: bool,
    pub url: String,
}

/// Açık PR'lar (en fazla 100). Token yoksa yalnız public repolarda çalışır.
pub fn list_prs(token: Option<&str>, owner: &str, repo: &str) -> Result<Vec<PullRequest>, String> {
    let url = format!("https://api.github.com/repos/{owner}/{repo}/pulls?state=open&per_page=100");
    let mut resp = headers(api().get(&url), token).call().map_err(|e| e.to_string())?;
    let status = resp.status().as_u16();
    let json: serde_json::Value = resp.body_mut().read_json().map_err(|e| e.to_string())?;
    match status {
        200 => Ok(parse_prs(&json)),
        // Private repo token'sız (ya da yetkisiz token'la) 404 döner.
        401 | 404 => Err(t("Can't access the repository; check the GitHub token in the profile settings").into()),
        _ => Err(format!("GitHub {status}: {}", json["message"].as_str().unwrap_or(t("unknown error")))),
    }
}

fn parse_prs(json: &serde_json::Value) -> Vec<PullRequest> {
    let Some(list) = json.as_array() else { return Vec::new() };
    list.iter()
        .filter_map(|p| {
            Some(PullRequest {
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
            {"number": "bozuk"}
        ]);
        let prs = parse_prs(&json);
        assert_eq!(prs.len(), 1);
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
