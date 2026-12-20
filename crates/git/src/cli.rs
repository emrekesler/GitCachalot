use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

/// git'in çağırdığı kendi exe'mizin modlarını seçen sabitler.
pub const ASKPASS_USER_ENV: &str = "GC_ASKPASS_USER";
pub const ASKPASS_TOKEN_ENV: &str = "GC_ASKPASS_TOKEN";
pub const TODO_ENV: &str = "GC_REBASE_TODO";
pub const SEQ_EDITOR_ARG: &str = "--seq-editor";

/// Aktif profilden gelen git ortamı.
#[derive(Debug, Clone, Default)]
pub struct GitEnv {
    /// Commit kimliği; repo config'ini `-c` ile ezer.
    pub identity: Option<(String, String)>,
    /// GitHub HTTPS için (kullanıcı, token). Varsa github.com'un credential helper'ı devre dışı,
    /// askpass bizde; diğer sunucular sistemin helper'ıyla (örn. Git Credential Manager) devam eder.
    pub https: Option<(String, String)>,
    pub ssh_key: Option<PathBuf>,
    /// GIT_ASKPASS ve GIT_SEQUENCE_EDITOR olarak kullanılan kendi exe'miz.
    pub helper_exe: PathBuf,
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
        if network {
            if let Some((user, token)) = &self.https {
                // shortcut: token alt sürecin ortamında taşınıyor (aynı kullanıcı okuyabilir);
                // gerekirse named pipe + tek kullanımlık oturum anahtarına geçilmeli.
                cmd.args(["-c", "credential.https://github.com.helper="])
                    .env("GIT_ASKPASS", &self.helper_exe)
                    .env(ASKPASS_USER_ENV, user)
                    .env(ASKPASS_TOKEN_ENV, token);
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
/// Token yalnız github.com'a verilir; başka sunucunun sorusuna cevap verilmez.
pub fn askpass_main(args: &[String]) -> i32 {
    let prompt = args.get(1).map(|s| s.to_lowercase()).unwrap_or_default();
    if prompt_host(&prompt) != Some("github.com") {
        return 1;
    }
    let var = if prompt.starts_with("username") { ASKPASS_USER_ENV } else { ASKPASS_TOKEN_ENV };
    match std::env::var(var) {
        Ok(v) => {
            println!("{v}");
            0
        }
        Err(_) => 1,
    }
}

/// git'in istemindeki sunucu: `Password for 'https://user@github.com': ` → `github.com`.
fn prompt_host(prompt: &str) -> Option<&str> {
    let rest = prompt.split_once("://")?.1;
    let rest = rest.rsplit_once('@').filter(|(u, _)| !u.contains('/')).map_or(rest, |(_, h)| h);
    rest.split(['/', '\'', ':']).next()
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
    fn askpass_answers_only_github() {
        assert_eq!(prompt_host("password for 'https://x-access-token@github.com': "), Some("github.com"));
        assert_eq!(prompt_host("username for 'https://github.com': "), Some("github.com"));
        assert_eq!(prompt_host("password for 'https://user@dev.azure.com': "), Some("dev.azure.com"));
        assert_eq!(prompt_host("password for 'https://github.com.evil.io': "), Some("github.com.evil.io"));
        assert_eq!(prompt_host("password: "), None);
    }
}
