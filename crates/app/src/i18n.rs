//! Arayüz çevirisi. Temel dil İngilizce: koddaki metinler İngilizce yazılır ve anahtar olarak
//! kullanılır. Diğer diller `locales/<kod>.toml` içinde `"İngilizce metin" = "çeviri"` eşlemesidir;
//! çevirisi olmayan metin İngilizce görünür. Yeni dil: dosyayı ekle, `Lang`'a bir satır ekle.

use std::collections::HashMap;
use std::sync::LazyLock;
use std::sync::atomic::{AtomicU8, Ordering};

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Lang {
    #[serde(rename = "en")]
    En,
    #[serde(rename = "tr")]
    Tr,
}

impl Lang {
    pub const ALL: [Lang; 2] = [Lang::En, Lang::Tr];

    /// Dilin kendi dilindeki adı (seçim listesinde).
    pub fn name(self) -> &'static str {
        match self {
            Lang::En => "English",
            Lang::Tr => "Türkçe",
        }
    }

    /// İşletim sisteminin dili destekleniyorsa o, değilse İngilizce.
    pub fn system() -> Lang {
        match sys_locale::get_locale() {
            Some(l) if l.to_lowercase().starts_with("tr") => Lang::Tr,
            _ => Lang::En,
        }
    }

    fn table(self) -> Option<&'static HashMap<String, String>> {
        static TR: LazyLock<HashMap<String, String>> =
            LazyLock::new(|| toml::from_str(include_str!("../../../locales/tr.toml")).expect("locales/tr.toml okunamadı"));
        match self {
            Lang::En => None,
            Lang::Tr => Some(&TR),
        }
    }
}

#[cfg(not(test))]
static CURRENT: AtomicU8 = AtomicU8::new(0);
// Tests run side by side; one that switches the language must not change the texts of another.
#[cfg(test)]
thread_local!(static CURRENT: AtomicU8 = const { AtomicU8::new(0) });

/// The language chosen last.
fn chosen<R>(f: impl FnOnce(&AtomicU8) -> R) -> R {
    #[cfg(not(test))]
    return f(&CURRENT);
    #[cfg(test)]
    CURRENT.with(f)
}

pub fn set(lang: Lang) {
    chosen(|c| c.store(Lang::ALL.iter().position(|l| *l == lang).unwrap_or(0) as u8, Ordering::Relaxed));
}

pub fn current() -> Lang {
    Lang::ALL[chosen(|c| c.load(Ordering::Relaxed)) as usize]
}

/// İngilizce metnin etkin dildeki karşılığı; çevirisi yoksa metnin kendisi
/// (git'in kendi hata çıktısı gibi çevrilmeyecek metinler de olduğu gibi geçer).
pub fn t(en: &str) -> &str {
    current().table().and_then(|m| m.get(en)).map_or(en, String::as_str)
}

/// `{ad}` yer tutuculu çeviri: `tf!("Delete {n} branches", n = names.len())` ya da kısaca `tf!("Merge {s}", s)`.
#[macro_export]
macro_rules! tf {
    ($key:literal $(, $name:ident $(= $val:expr)?)* $(,)?) => {{
        #[allow(unused_mut)]
        let mut s = $crate::i18n::t($key).to_owned();
        $( s = s.replace(concat!("{", stringify!($name), "}"), &$crate::tf!(@val $name $(= $val)?).to_string()); )*
        s
    }};
    (@val $name:ident = $val:expr) => { $val };
    (@val $name:ident) => { $name };
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Kaynaktaki `t("…")` ve `tf!("…")` metinlerinin hepsi tr.toml'da olmalı; çevirmen eksik satırı buradan görür.
    #[test]
    fn every_ui_string_has_turkish_translation() {
        let tr = Lang::Tr.table().unwrap();
        let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
        let mut missing = Vec::new();
        // Bu dosya kendi örnek metinleri yüzünden taranmaz.
        for entry in std::fs::read_dir(dir).unwrap().flatten().filter(|e| e.path().is_file() && e.file_name() != "i18n.rs") {
            let src = std::fs::read_to_string(entry.path()).unwrap();
            for key in literals(&src) {
                if !tr.contains_key(&key) {
                    missing.push(format!("{:?} = \"\"  # {}", key, entry.file_name().to_string_lossy()));
                }
            }
        }
        missing.sort();
        missing.dedup();
        assert!(missing.is_empty(), "locales/tr.toml'da eksik çeviriler:\n{}", missing.join("\n"));
    }

    #[test]
    fn placeholders_are_filled() {
        set(Lang::En);
        let (n, name) = (3, "main");
        assert_eq!(crate::tf!("Delete {n} branches", n), "Delete 3 branches");
        assert_eq!(crate::tf!("Checkout {b}", b = name), "Checkout main");
    }

    /// `t("…")` / `tf!("…"` ile başlayan Rust metin sabitleri, kaçış dizileri çözülmüş olarak.
    fn literals(src: &str) -> Vec<String> {
        let mut out = Vec::new();
        for opener in ["t(\"", "tr(\"", "tf!(\""] {
            let mut rest = src;
            while let Some(i) = rest.find(opener) {
                // `xt("` gibi başka bir adın sonu değil, gerçekten t / tf! çağrısı olmalı.
                let before = rest[..i].chars().next_back();
                rest = &rest[i + opener.len()..];
                if before.is_some_and(|c| c.is_alphanumeric() || c == '_') {
                    continue;
                }
                let mut s = String::new();
                let mut chars = rest.chars();
                while let Some(c) = chars.next() {
                    match c {
                        '"' => break,
                        '\\' => match chars.next() {
                            Some('n') => s.push('\n'),
                            Some('t') => s.push('\t'),
                            Some(c) => s.push(c),
                            None => break,
                        },
                        c => s.push(c),
                    }
                }
                out.push(s);
            }
        }
        out
    }
}
