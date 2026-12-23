//! Takip edilmeyen dosyaları repo kökündeki `.gitignore`'a ekleme.

use std::io::Write as _;
use std::path::Path;

/// `path` (repo köküne göre, `/` ayraçlı; takip edilmeyen bir dosya) için önerilen kurallar:
/// dosyanın kendisi, uzantısı ve üst klasörleri (en yakından köke doğru).
pub fn ignore_patterns(path: &str) -> Vec<String> {
    // Satır sonu içeren bir ad `.gitignore`'da yazılamaz.
    if path.contains(['\n', '\r']) {
        return Vec::new();
    }
    // `/` ile biten yol bir klasördür (ör. iç içe repo).
    let mut out = vec![format!("/{}", escape(path))];
    let name = path.rsplit('/').next().unwrap_or_default();
    if let Some((stem, ext)) = name.rsplit_once('.')
        && !stem.is_empty()
        && !ext.is_empty()
    {
        out.push(format!("*.{}", escape(ext)));
    }
    let mut dir = path.trim_end_matches('/');
    while let Some((parent, _)) = dir.rsplit_once('/') {
        out.push(format!("/{}/", escape(parent)));
        dir = parent;
    }
    out
}

/// Git'in desen olarak yorumlayacağı karakterleri ve sondaki boşlukları kaçışlar.
/// (Baştaki `#` / `!` sorun olmaz: kurallar `/` ya da `*` ile başlar.)
fn escape(s: &str) -> String {
    let body = s.trim_end_matches(' ');
    let mut out = String::new();
    for c in body.chars() {
        if matches!(c, '\\' | '*' | '?' | '[') {
            out.push('\\');
        }
        out.push(c);
    }
    out.push_str(&"\\ ".repeat(s.len() - body.len()));
    out
}

/// `pattern`'i `dir/.gitignore`'un sonuna ayrı bir satır olarak ekler. Var olan içeriğe dokunmaz,
/// dosyanın satır sonu biçimini korur.
pub(crate) fn append_ignore(dir: &Path, pattern: &str) -> Result<(), String> {
    let file = dir.join(".gitignore");
    // Git çalışma dizinindeki sembolik bağlı `.gitignore`'u okumaz; yazmak da repo dışını değiştirebilir.
    if file.symlink_metadata().is_ok_and(|m| m.is_symlink()) {
        return Err(".gitignore is a symbolic link, which git doesn't read; it was left unchanged.".into());
    }
    let old = match std::fs::read(&file) {
        Ok(bytes) => bytes,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Vec::new(),
        Err(e) => return Err(e.to_string()),
    };
    if old.starts_with(&[0xff, 0xfe]) || old.starts_with(&[0xfe, 0xff]) {
        return Err(".gitignore is saved as UTF-16, which git can't read; save it as UTF-8 first.".into());
    }
    // Kural zaten varsa ve ardından gelen bir `!` satırı onu geçersiz kılamıyorsa yeniden yazılmaz.
    let mut last_rules = old.split(|&b| b == b'\n').rev().map(|l| l.strip_suffix(b"\r").unwrap_or(l)).take_while(|l| !l.starts_with(b"!"));
    if last_rules.any(|l| l == pattern.as_bytes()) {
        return Ok(());
    }
    let eol = if old.windows(2).any(|w| w == b"\r\n") { "\r\n" } else { "\n" };
    let lead = if old.is_empty() || old.ends_with(b"\n") { "" } else { eol };
    std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(&file)
        .and_then(|mut f| f.write_all(format!("{lead}{pattern}{eol}").as_bytes()))
        .map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{load, run_op, GitEnv, Op};

    /// Her test kendi boş reposunda çalışır.
    fn repo(name: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!("gc-ignore-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        git2::Repository::init(&dir).unwrap();
        dir
    }

    fn write(dir: &Path, file: &str, content: &str) {
        let path = dir.join(file);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, content).unwrap();
    }

    fn untracked(dir: &Path) -> Vec<String> {
        load(dir, 10).unwrap().unstaged.into_iter().map(|f| f.path).collect()
    }

    fn ignore(dir: &Path, pattern: &str, path: &str) -> Result<String, crate::OpError> {
        run_op(dir, &GitEnv::default(), &Op::Ignore { pattern: pattern.into(), path: path.into() })
    }

    #[test]
    fn offers_file_extension_and_folders() {
        assert_eq!(ignore_patterns("a/b/x.log"), ["/a/b/x.log", "*.log", "/a/b/", "/a/"]);
        assert_eq!(ignore_patterns(".env"), ["/.env"]);
        assert_eq!(ignore_patterns("Makefile"), ["/Makefile"]);
        assert_eq!(ignore_patterns("vendor/lib/"), ["/vendor/lib/", "/vendor/"]);
        assert_eq!(ignore_patterns("[id]*.tsx "), ["/\\[id]\\*.tsx\\ ", "*.tsx\\ "]);
        assert!(ignore_patterns("a\nb").is_empty());
    }

    #[test]
    fn ignores_only_the_chosen_files() {
        let dir = repo("choose");
        for f in ["[id].txt", "i.txt", "sub/[id].txt", "a.log", "sub/b.log", "out/bin/c", "#not a comment"] {
            write(&dir, f, "x\n");
        }
        ignore(&dir, &ignore_patterns("[id].txt")[0], "[id].txt").unwrap();
        ignore(&dir, &ignore_patterns("#not a comment")[0], "#not a comment").unwrap();
        ignore(&dir, "*.log", "a.log").unwrap();
        ignore(&dir, "/out/", "out/bin/c").unwrap();
        // `[id]` karakter sınıfı gibi okunmaz: `i.txt` görünür kalır.
        assert_eq!(untracked(&dir), [".gitignore", "i.txt", "sub/[id].txt"]);
    }

    #[test]
    fn appends_without_touching_existing_lines() {
        let dir = repo("append");
        // Windows satır sonu, sonda satır sonu yok.
        write(&dir, ".gitignore", "target\r\n# notes");
        write(&dir, "a.tmp", "x\n");
        ignore(&dir, "/a.tmp", "a.tmp").unwrap();
        assert_eq!(std::fs::read(dir.join(".gitignore")).unwrap(), b"target\r\n# notes\r\n/a.tmp\r\n");
    }

    #[test]
    fn repeats_a_rule_only_when_it_was_negated() {
        let dir = repo("repeat");
        write(&dir, ".gitignore", "*.log\r\ntarget\r\n");
        append_ignore(&dir, "*.log").unwrap();
        assert_eq!(std::fs::read_to_string(dir.join(".gitignore")).unwrap(), "*.log\r\ntarget\r\n");
        write(&dir, ".gitignore", "*.log\n!a.log\n");
        append_ignore(&dir, "*.log").unwrap();
        assert_eq!(std::fs::read_to_string(dir.join(".gitignore")).unwrap(), "*.log\n!a.log\n*.log\n");
    }

    #[test]
    fn reports_a_rule_that_does_not_take_effect() {
        let dir = repo("override");
        // Alt klasördeki `.gitignore` kökteki kuraldan önceliklidir.
        write(&dir, "sub/.gitignore", "!keep.log\n");
        write(&dir, "sub/keep.log", "x\n");
        let err = ignore(&dir, "*.log", "sub/keep.log").unwrap_err();
        assert!(err.message.contains("still not ignored"), "{}", err.message);
        assert_eq!(std::fs::read_to_string(dir.join(".gitignore")).unwrap(), "*.log\n");
    }

    #[test]
    fn leaves_a_utf16_file_alone() {
        let dir = repo("utf16");
        std::fs::write(dir.join(".gitignore"), [0xff, 0xfe, b'a', 0]).unwrap();
        assert!(ignore(&dir, "/a.tmp", "a.tmp").is_err());
        assert_eq!(std::fs::read(dir.join(".gitignore")).unwrap(), [0xff, 0xfe, b'a', 0]);
    }
}
