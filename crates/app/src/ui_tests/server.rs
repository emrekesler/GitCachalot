//! GitHub, Bitbucket Cloud and the sign-in service in one small local server, as far as the app uses them.
//! It checks what a real one would refuse (missing or wrong credentials, a wrong sign-in proof), so the
//! integration can be tested from the button to the request without an account.

use std::collections::BTreeMap;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::{Arc, Mutex, MutexGuard};

use base64::{Engine, engine::general_purpose::{STANDARD, URL_SAFE_NO_PAD}};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

use crate::system;

pub const GITHUB_TOKEN: &str = "ghp_test";
pub const BITBUCKET_TOKEN: &str = "bb_test";
/// Access tokens handed out by the sign-in service; a refresh gives the second one.
pub const OAUTH_TOKENS: [&str; 2] = ["oauth-first", "oauth-second"];

/// Lists of repositories come in pages this long.
const PAGE: usize = 2;

#[derive(Default)]
pub struct Online {
    /// Open pull requests: number, title, source, target.
    pub prs: Vec<(u64, String, String, String)>,
    /// `owner/repo` of the pull requests that come from a fork, by number; empty if the fork was deleted.
    pub forks: BTreeMap<u64, String>,
    /// `owner/repo` of every repository the accounts can reach.
    pub repos: Vec<String>,
    /// Bodies of the pull requests the app created.
    pub created: Vec<Value>,
    /// Every request as `METHOD path`.
    pub requests: Vec<String>,
    /// The next requests fail with this status.
    pub outage: Option<u16>,
    /// What the browser was sent to the sign-in page with.
    challenge: String,
}

#[derive(Clone)]
pub struct Server(Arc<Mutex<Online>>);

struct Request {
    method: String,
    path: String,
    auth: Option<String>,
    body: Value,
}

impl Request {
    fn page(&self) -> usize {
        let query = self.path.split_once('?').map_or("", |(_, q)| q);
        query.split('&').find_map(|p| p.strip_prefix("page=")?.parse().ok()).unwrap_or(1)
    }

    fn page_of<T: Clone>(&self, all: &[T]) -> Vec<T> {
        all.iter().skip((self.page() - 1) * PAGE).take(PAGE).cloned().collect()
    }
}

impl Server {
    /// Starts the server and points the app at it. Call it after `Home::new`.
    pub fn start() -> Self {
        let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        system::state().server = format!("http://{}", listener.local_addr().unwrap());
        let server = Self(Arc::default());
        let me = server.clone();
        std::thread::spawn(move || {
            for stream in listener.incoming().flatten() {
                let me = me.clone();
                std::thread::spawn(move || drop(me.serve(stream)));
            }
        });
        server
    }

    pub fn online(&self) -> MutexGuard<'_, Online> {
        self.0.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub fn add_pr(&self, number: u64, title: &str, head: &str, base: &str) {
        self.online().prs.push((number, title.into(), head.into(), base.into()));
    }

    /// A pull request whose branch is in the repository `fork`.
    pub fn add_fork_pr(&self, number: u64, title: &str, fork: &str, head: &str, base: &str) {
        self.add_pr(number, title, head, base);
        self.online().forks.insert(number, fork.into());
    }

    fn serve(&self, mut stream: TcpStream) -> std::io::Result<()> {
        let mut reader = BufReader::new(stream.try_clone()?);
        let mut line = String::new();
        reader.read_line(&mut line)?;
        let mut parts = line.split_whitespace().map(str::to_owned);
        let (Some(method), Some(path)) = (parts.next(), parts.next()) else { return Ok(()) };
        let (mut auth, mut length, mut chunked) = (None, 0, false);
        loop {
            let mut line = String::new();
            if reader.read_line(&mut line)? == 0 || line.trim().is_empty() {
                break;
            }
            let Some((key, value)) = line.split_once(':') else { continue };
            let value = value.trim();
            match key.to_ascii_lowercase().as_str() {
                "authorization" => auth = Some(value.to_owned()),
                "content-length" => length = value.parse().unwrap_or(0),
                "transfer-encoding" => chunked = value.eq_ignore_ascii_case("chunked"),
                _ => {}
            }
        }
        let mut body = vec![0; length];
        if chunked {
            loop {
                let mut size = String::new();
                reader.read_line(&mut size)?;
                let size = usize::from_str_radix(size.trim(), 16).unwrap_or(0);
                let mut chunk = vec![0; size + 2];
                reader.read_exact(&mut chunk)?;
                if size == 0 {
                    break;
                }
                body.extend(&chunk[..size]);
            }
        } else {
            reader.read_exact(&mut body)?;
        }
        let request = Request { method, path, auth, body: serde_json::from_slice(&body).unwrap_or(Value::Null) };
        let (status, reply) = self.answer(&request);
        let reply = reply.to_string();
        let more = request.path.starts_with("/github/user/repos") && request.page() * PAGE < self.online().repos.len();
        let link = if more { "Link: <https://api.github.com/user/repos?page=9>; rel=\"next\"\r\n" } else { "" };
        write!(stream, "HTTP/1.1 {status} X\r\n{link}Content-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{reply}", reply.len())
    }

    fn answer(&self, r: &Request) -> (u16, Value) {
        let mut online = self.online();
        online.requests.push(format!("{} {}", r.method, r.path));
        if let Some(status) = online.outage {
            return (status, json!({"message": "Down for maintenance", "error": {"message": "Down for maintenance"}}));
        }
        let path = r.path.split('?').next().unwrap_or_default();
        let auth = r.auth.as_deref();
        let bearer = |tokens: &[&str]| tokens.iter().any(|t| auth == Some(&format!("Bearer {t}")));
        let github = bearer(&[GITHUB_TOKEN, OAUTH_TOKENS[0], OAUTH_TOKENS[1]]);
        let basic = format!("Basic {}", STANDARD.encode(format!("me@example.com:{BITBUCKET_TOKEN}")));
        let bitbucket = auth == Some(&basic) || bearer(&OAUTH_TOKENS);
        let forks = online.forks.clone();
        let source = |n: &u64| match forks.get(n).map(String::as_str) {
            Some("") => Value::Null,
            fork => json!({"full_name": fork.unwrap_or("acme/web")}),
        };
        match (r.method.as_str(), path) {
            (_, p) if p.starts_with("/github/user") && !github => (401, json!({"message": "Bad credentials"})),
            ("GET", "/github/user") => (200, json!({"login": "octo", "name": "Octo Cat", "avatar_url": "", "email": null})),
            ("GET", "/github/user/emails") => (200, json!([
                {"email": "second@example.com", "verified": true, "primary": false},
                {"email": "octo@example.com", "verified": true, "primary": true},
            ])),
            ("GET", "/github/user/repos") => (200, r.page_of(&online.repos).iter().map(|full| {
                let (owner, name) = full.split_once('/').unwrap();
                json!({"name": name, "full_name": full, "owner": {"login": owner}})
            }).collect()),
            // A private repository doesn't admit that it exists.
            (_, "/github/repos/acme/web/pulls") if !github => (404, json!({"message": "Not Found"})),
            ("GET", "/github/repos/acme/web/pulls") => (200, online.prs.iter().map(|(n, title, head, base)| json!({
                "number": n, "title": title, "head": {"ref": head, "repo": source(n)}, "base": {"ref": base, "repo": {"full_name": "acme/web"}}, "user": {"login": "octo"},
                "draft": false, "html_url": format!("https://github.com/acme/web/pull/{n}"),
            })).collect()),
            ("POST", "/github/repos/acme/web/pulls") => {
                let text = |key: &str| r.body[key].as_str().unwrap_or_default().to_owned();
                if online.prs.iter().any(|p| p.2 == text("head")) {
                    return (422, json!({"message": "Validation Failed", "errors": [{"message": format!("A pull request already exists for acme:{}.", text("head"))}]}));
                }
                online.prs.push((7, text("title"), text("head"), text("base")));
                online.created.push(r.body.clone());
                (201, json!({"html_url": "https://github.com/acme/web/pull/7"}))
            }
            (_, p) if p.starts_with("/bitbucket/") && !bitbucket => (401, json!({"error": {"message": "Unauthorized"}})),
            ("GET", "/bitbucket/user") => (200, json!({"display_name": "Bucket Bob"})),
            ("GET", "/bitbucket/user/workspaces") => {
                let owners: std::collections::BTreeSet<&str> = online.repos.iter().filter_map(|r| Some(r.split_once('/')?.0)).collect();
                (200, json!({"values": owners.iter().map(|o| json!({"type": "workspace_access", "workspace": {"slug": o}})).collect::<Vec<_>>()}))
            }
            ("GET", p) if p.strip_prefix("/bitbucket/repositories/").is_some_and(|w| !w.contains('/')) => {
                let start = format!("{}/", p.rsplit('/').next().unwrap());
                let all: Vec<_> = online.repos.iter().filter_map(|r| r.strip_prefix(&start)).map(|slug| json!({"slug": slug, "name": slug.replace('-', " ")})).collect();
                let mut reply = json!({"values": r.page_of(&all)});
                if r.page() * PAGE < all.len() {
                    reply["next"] = json!("https://api.bitbucket.org/2.0/elsewhere");
                }
                (200, reply)
            }
            ("GET", "/bitbucket/repositories/acme/web/pullrequests") => (200, json!({"values": online.prs.iter().map(|(n, title, head, base)| json!({
                "id": n, "title": title, "source": {"branch": {"name": head}, "repository": source(n)},
                "destination": {"branch": {"name": base}, "repository": {"full_name": "acme/web"}}, "author": {"display_name": "Bob"}, "links": {"html": {"href": format!("https://bitbucket.org/acme/web/pull-requests/{n}")}},
            })).collect::<Vec<_>>()})),
            ("POST", "/bitbucket/repositories/acme/web/pullrequests") => {
                let text = |v: &Value| v.as_str().unwrap_or_default().to_owned();
                online.prs.push((7, text(&r.body["title"]), text(&r.body["source"]["branch"]["name"]), text(&r.body["destination"]["branch"]["name"])));
                online.created.push(r.body.clone());
                (201, json!({"links": {"html": {"href": "https://bitbucket.org/acme/web/pull-requests/7"}}}))
            }
            ("POST", "/auth/github/exchange" | "/auth/bitbucket/exchange") => {
                let verifier = r.body["verifier"].as_str().unwrap_or_default();
                let proof = URL_SAFE_NO_PAD.encode(Sha256::digest(verifier.as_bytes()));
                if proof != online.challenge || r.body["ticket"] != "ticket-1" {
                    return (400, json!({}));
                }
                (200, json!({"access_token": OAUTH_TOKENS[0], "refresh_token": "refresh-1", "expires_in": 28800}))
            }
            ("POST", "/auth/github/refresh" | "/auth/bitbucket/refresh") if r.body["refresh_token"] == "refresh-1" => {
                (200, json!({"access_token": OAUTH_TOKENS[1], "refresh_token": "refresh-2", "expires_in": 28800}))
            }
            _ => (404, json!({"message": "Not Found"})),
        }
    }

    /// Plays the browser: takes the sign-in page the app opened and comes back with the user's answer.
    /// Returns the page the user is left with.
    pub fn approve_in_browser(&self, approve: bool) -> String {
        let page = system::state().opened.pop().expect("no sign-in page was opened");
        let (address, query) = page.split_once('?').unwrap();
        let provider = address.rsplit('/').next().unwrap();
        let param = |key: &str| query.split('&').find_map(|p| p.strip_prefix(key)?.strip_prefix('=')).unwrap().to_owned();
        self.online().challenge = param("challenge");
        let port = param("port");
        let answer = if approve { "ticket=ticket-1" } else { "error=access_denied" };
        let mut s = TcpStream::connect(format!("127.0.0.1:{port}")).unwrap();
        write!(s, "GET /oauth/{provider}?{answer} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\n\r\n").unwrap();
        let mut page = String::new();
        s.read_to_string(&mut page).unwrap();
        page
    }
}
