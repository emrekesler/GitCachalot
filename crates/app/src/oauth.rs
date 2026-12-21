//! Browser sign-in for the GitCachalot Worker. Only the desktop knows the verifier.
use std::fs::{File, OpenOptions};
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::Weak;
use std::time::{Duration, Instant};

use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

use crate::{bitbucket, github, hosting::Host, i18n::t, profile};

#[cfg(test)]
#[path = "oauth_tests.rs"]
mod tests;

const ROOT: &str = "https://gitcachalot.emrekesler.com.tr/auth";
pub const PREFIX: &str = "gc-oauth-v1:";

fn provider(host: Host) -> &'static str {
    match host {
        Host::GitHub => "github",
        Host::Bitbucket => "bitbucket",
    }
}

#[derive(Serialize, Deserialize)]
struct Grant {
    access_token: String,
    refresh_token: String,
    expires_at: i64,
}

impl Grant {
    fn encode(&self) -> Result<String, String> {
        serde_json::to_string(self)
            .map(|json| format!("{PREFIX}{json}"))
            .map_err(|e| e.to_string())
    }

    fn expiring(&self) -> bool {
        self.expires_at <= chrono::Utc::now().timestamp() + 120
    }
}

fn reconnect() -> String {
    t("Sign-in expired. Disconnect and connect again.").into()
}

fn request(host: Host, path: &str, body: Value) -> Result<Grant, String> {
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .https_only(true)
        .max_redirects(0)
        .http_status_as_error(false)
        .timeout_global(Some(Duration::from_secs(18)))
        .build()
        .into();
    let failed = t("Could not reach the sign-in service. Try again.");
    let now = chrono::Utc::now().timestamp();
    let mut response = agent
        .post(format!("{ROOT}/{}/{path}", provider(host)))
        .send_json(body)
        .map_err(|_| failed)?;
    match response.status().as_u16() {
        200 => {}
        400 | 401 => return Err(reconnect()),
        _ => return Err(failed.into()),
    }
    #[derive(Deserialize)]
    struct Reply {
        access_token: String,
        refresh_token: String,
        expires_in: i64,
    }
    let data: Reply = response
        .body_mut()
        .with_config()
        .limit(32768)
        .read_json()
        .map_err(|_| failed)?;
    if data.access_token.is_empty() || data.refresh_token.is_empty() || data.expires_in <= 0 {
        return Err(failed.into());
    }
    Ok(Grant {
        access_token: data.access_token,
        refresh_token: data.refresh_token,
        expires_at: now.checked_add(data.expires_in).ok_or(failed)?,
    })
}

pub enum Account {
    Github(github::Account),
    Bitbucket(String),
}

pub fn login(host: Host, session: &Weak<()>) -> Result<(Account, String), String> {
    let listener = TcpListener::bind(("127.0.0.1", 0)).map_err(|e| e.to_string())?;
    let port = listener.local_addr().map_err(|e| e.to_string())?.port();
    let mut bytes = [0; 32];
    getrandom::fill(&mut bytes).map_err(|e| e.to_string())?;
    let verifier = URL_SAFE_NO_PAD.encode(bytes);
    let challenge = URL_SAFE_NO_PAD.encode(Sha256::digest(verifier.as_bytes()));
    let name = provider(host);
    crate::app::launch_browser(&format!("{ROOT}/{name}?port={port}&challenge={challenge}"))?;
    wait_for_ticket(listener, name, session, |ticket| {
        verify(host, session, ticket, verifier)
    })
}

fn verify(
    host: Host,
    session: &Weak<()>,
    ticket: String,
    verifier: String,
) -> Result<(Account, String), String> {
    if session.strong_count() == 0 {
        return Err(t("Sign-in cancelled.").into());
    }
    let grant = request(
        host,
        "exchange",
        json!({"ticket":ticket,"verifier":verifier}),
    )?;
    let account = match host {
        Host::GitHub => Account::Github(github::account(&grant.access_token)?),
        Host::Bitbucket => Account::Bitbucket(bitbucket::account("", &grant.access_token)?),
    };
    Ok((account, grant.encode()?))
}

// Keep the ticket out of browser history. Only this fixed script is permitted.
const CLEAN_URL: &str =
    "if(location.protocol==='http:')history.replaceState(null,'',location.pathname)";

fn browser_page(name: &str, lang: crate::i18n::Lang) -> String {
    let logo = base64::engine::general_purpose::STANDARD
        .encode(include_bytes!("../../../logo/icons/128x128.png"));
    include_str!("../assets/oauth.html")
        .replace(
            "{{lang}}",
            if lang == crate::i18n::Lang::Tr {
                "tr"
            } else {
                "en"
            },
        )
        .replace(
            "{{provider}}",
            if name == "github" {
                "GitHub"
            } else {
                "Bitbucket"
            },
        )
        .replace("{{host}}", name)
        .replace("{{script}}", CLEAN_URL)
        .replace("{{logo}}", &logo)
        .replace("{{sea}}", include_str!("../../../site/sea.svg"))
}

fn begin_page(stream: &mut TcpStream, name: &str, status: &str) -> std::io::Result<()> {
    let hash =
        base64::engine::general_purpose::STANDARD.encode(Sha256::digest(CLEAN_URL.as_bytes()));
    let page = browser_page(name, crate::i18n::current());
    // A close-delimited response lets the browser render the pending state during verification.
    write!(
        stream,
        "HTTP/1.1 {status}\r\nConnection: close\r\nCache-Control: no-store\r\nContent-Security-Policy: default-src 'none'; img-src data:; style-src 'unsafe-inline'; script-src 'sha256-{hash}'; frame-ancestors 'none'; base-uri 'none'; form-action 'none'\r\nReferrer-Policy: no-referrer\r\nX-Content-Type-Options: nosniff\r\nContent-Type: text/html; charset=utf-8\r\n\r\n{page}"
    )
}

fn end_page(state: &str) -> String {
    format!("<div hidden class=\"result {state}\"></div></body></html>")
}

fn wait_for_ticket<T>(
    listener: TcpListener,
    name: &str,
    session: &Weak<()>,
    verify_ticket: impl FnOnce(String) -> Result<T, String>,
) -> Result<T, String> {
    listener.set_nonblocking(true).map_err(|e| e.to_string())?;
    let port = listener.local_addr().map_err(|e| e.to_string())?.port();
    let started = Instant::now();
    while started.elapsed() < Duration::from_secs(600) {
        if session.strong_count() == 0 {
            return Err(t("Sign-in cancelled.").into());
        }
        match listener.accept() {
            Ok((mut stream, _)) => {
                let Some(ticket) = callback(&mut stream, name, port) else {
                    let _ = begin_page(&mut stream, name, "400 Bad Request");
                    let _ = stream.write_all(end_page("failed").as_bytes());
                    continue;
                };
                drop(listener);
                let _ = begin_page(&mut stream, name, "200 OK");
                let denied = ticket.is_err();
                let result = ticket.and_then(verify_ticket);
                let state = if denied || session.strong_count() == 0 {
                    "denied"
                } else if result.is_ok() {
                    "ok"
                } else {
                    "failed"
                };
                let _ = stream.write_all(end_page(state).as_bytes());
                return result;
            }
            Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                std::thread::sleep(Duration::from_millis(80))
            }
            Err(e) => return Err(e.to_string()),
        }
    }
    Err(t("Sign-in timed out. Try again.").into())
}

fn callback(stream: &mut TcpStream, name: &str, port: u16) -> Option<Result<String, String>> {
    stream.set_nonblocking(false).ok()?;
    stream
        .set_write_timeout(Some(Duration::from_secs(1)))
        .ok()?;
    let mut buf = [0; 16384];
    let mut used = 0;
    let deadline = Instant::now() + Duration::from_secs(2);
    loop {
        stream
            .set_read_timeout(Some(deadline.checked_duration_since(Instant::now())?))
            .ok()?;
        let n = stream.read(&mut buf[used..]).ok()?;
        if n == 0 {
            return None;
        }
        used += n;
        if buf[..used].windows(4).any(|w| w == b"\r\n\r\n") {
            break;
        }
    }
    let mut lines = std::str::from_utf8(&buf[..used]).ok()?.lines();
    let query = lines
        .next()?
        .strip_prefix(&format!("GET /oauth/{name}?"))?
        .strip_suffix(" HTTP/1.1")?;
    let mut hosts = lines
        .take_while(|s| !s.is_empty())
        .filter_map(|line| line.split_once(':'))
        .filter(|(k, _)| k.eq_ignore_ascii_case("host"));
    if hosts.next()?.1.trim() != format!("127.0.0.1:{port}") || hosts.next().is_some() {
        return None;
    }
    if query == "error=access_denied" {
        return Some(Err(t("Sign-in cancelled.").into()));
    }
    let ticket = query.strip_prefix("ticket=")?;
    ((1..=8192).contains(&ticket.len())
        && ticket
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || c == b'-' || c == b'_'))
    .then(|| Ok(ticket.to_owned()))
}

// Git askpass is a separate process. Serialize rotating refresh tokens across processes.
fn lock_file(host: Host, id: &str) -> Result<File, String> {
    let dir = dirs::config_dir()
        .ok_or_else(reconnect)?
        .join("GitCachalot");
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    let path = dir.join(format!(
        "{}-{}.lock",
        provider(host),
        URL_SAFE_NO_PAD.encode(Sha256::digest(id.as_bytes()))
    ));
    OpenOptions::new()
        .create(true)
        .truncate(false)
        .read(true)
        .write(true)
        .open(path)
        .map_err(|e| e.to_string())
}

pub fn save(host: Host, id: &str, value: &str) -> Result<(), String> {
    let file = lock_file(host, id)?;
    file.try_lock()
        .map_err(|_| t("Credentials are being refreshed. Try again."))?;
    store(host, id, value)
}

fn store(host: Host, id: &str, value: &str) -> Result<(), String> {
    match host {
        Host::GitHub => profile::token_set(id, value),
        Host::Bitbucket => profile::save_bitbucket_token(id, value),
    }
}

fn read(host: Host, id: &str) -> Option<String> {
    match host {
        Host::GitHub => profile::token_get(id),
        Host::Bitbucket => profile::bitbucket_token(id),
    }
}

fn parse(raw: &str) -> Result<Option<Grant>, String> {
    raw.strip_prefix(PREFIX)
        .map(|s| serde_json::from_str(s).map_err(|_| reconnect()))
        .transpose()
}

// Network calls belong on background threads, including PR and avatar requests.
pub fn access(host: Host, id: &str) -> Result<Option<String>, String> {
    access_with(
        || read(host, id),
        || lock_file(host, id),
        |token| request(host, "refresh", json!({"refresh_token":token})),
        |raw| store(host, id, raw),
    )
}

fn access_with(
    read: impl Fn() -> Option<String>,
    open_lock: impl FnOnce() -> Result<File, String>,
    refresh: impl FnOnce(&str) -> Result<Grant, String>,
    save: impl FnOnce(&str) -> Result<(), String>,
) -> Result<Option<String>, String> {
    let Some(raw) = read() else {
        return Ok(None);
    };
    let Some(grant) = parse(&raw)? else {
        return Ok(Some(raw));
    };
    if !grant.expiring() {
        return Ok(Some(grant.access_token));
    }
    let file = open_lock()?;
    file.lock().map_err(|e| e.to_string())?;
    let raw = read().ok_or_else(reconnect)?;
    let mut current = parse(&raw)?.ok_or_else(reconnect)?;
    if current.expiring() {
        current = refresh(&current.refresh_token)?;
        save(&current.encode()?)?;
    }
    Ok(Some(current.access_token))
}

pub fn git_credential(domain: &str, id: &str, username: bool) -> Option<String> {
    let host = match domain {
        "github.com" => Host::GitHub,
        "bitbucket.org" => Host::Bitbucket,
        _ => return None,
    };
    if username {
        let oauth = read(host, id)?.starts_with(PREFIX);
        return Some(
            if oauth {
                "x-token-auth"
            } else {
                "x-bitbucket-api-token-auth"
            }
            .into(),
        );
    }
    access(host, id).ok().flatten()
}
