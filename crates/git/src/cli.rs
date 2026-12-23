use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

/// git'in çağırdığı kendi exe'mizin modlarını seçen sabitler.
pub const ASKPASS_USER_ENV: &str = "GC_ASKPASS_USER";
pub const GITHUB_PROFILE_ENV: &str = "GC_GITHUB_PROFILE";
pub const BITBUCKET_PROFILE_ENV: &str = "GC_BITBUCKET_PROFILE";
pub const TODO_ENV: &str = "GC_REBASE_TODO";
pub const SEQ_EDITOR_ARG: &str = "--seq-editor";

/// Aktif profilden gelen git ortamı.
#[derive(Debug, Clone, Default)]
pub struct GitEnv {
    /// Commit kimliği; repo config'ini `-c` ile ezer.
    pub identity: Option<(String, String)>,
    /// GitHub HTTPS için (kullanıcı, profil). Varsa github.com'un credential helper'ı devre dışı,
    /// askpass bizde; diğer sunucular sistemin helper'ıyla (örn. Git Credential Manager) devam eder.
    pub https: Option<(String, String)>,
    pub bitbucket_profile: Option<String>,
    pub ssh_key: Option<PathBuf>,
    /// GIT_ASKPASS ve GIT_SEQUENCE_EDITOR olarak kullanılan kendi exe'miz.
    pub helper_exe: PathBuf,
    /// Not started by the user: fail instead of opening a sign-in or passphrase window.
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
            .env("GIT_EDITOR", "true") // hiçbir komut editör açıp beklemesin
            .env("LANGUAGE", "en"); // hata metinlerini (rejected vb.) tanıyabilmek için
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
            cmd.creation_flags(0x0800_0000); // CREATE_NO_WINDOW: konsol penceresi açılmasın
        }
        cmd
    }
}

/// stdout ve stderr'i birlikte okuyarak çalıştırır (pipe dolup kilitlenmez).
pub fn run(mut cmd: Command, input: Option<&[u8]>) -> std::io::Result<Output> {
    cmd.stdin(if input.is_some() { Stdio::piped() } else { Stdio::null() })
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let mut child = cmd.spawn()?;
    if let (Some(data), Some(mut stdin)) = (input, child.stdin.take()) {
        // Küçük girdiler (commit mesajı) için; stdin kapanınca git okumayı bitirir.
        stdin.write_all(data)?;
    }
    let out = child.wait_with_output()?;
    Ok(Output {
        ok: out.status.success(),
        stdout: String::from_utf8_lossy(&out.stdout).into_owned(),
        stderr: String::from_utf8_lossy(&out.stderr).into_owned(),
    })
}

pub fn slash(p: &Path) -> String {
    p.to_string_lossy().replace('\\', "/")
}

/// `GIT_ASKPASS` modu: git'in sorduğu kullanıcı adı / şifre istemine cevap verir.
/// Yalnız HTTPS istemindeki sunucuya ait kimlik bilgisini kullan.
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

/// git'in istemindeki sunucu: `Password for 'https://user@github.com': ` → `github.com`.
fn prompt_host(prompt: &str) -> Option<&str> {
    let rest = prompt.split_once("https://")?.1;
    let authority = rest.split(['/', '\'', '?', '#']).next()?;
    let host = authority.rsplit('@').next()?;
    Some(host.strip_suffix(":443").unwrap_or(host))
}

/// `GIT_SEQUENCE_EDITOR` modu: UI'da hazırlanan rebase todo listesini git'in dosyasına yazar.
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
    use super::prompt_host;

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
