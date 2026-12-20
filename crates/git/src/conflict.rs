//! Çalışma dizinindeki çakışma işaretlerini (`<<<<<<<`, `|||||||`, `=======`, `>>>>>>>`)
//! ayrıştırır ve seçimlere göre çözülmüş içeriği üretir. Satır sonları (CRLF) korunur.

#[derive(Debug, Clone, PartialEq)]
pub enum Segment {
    Text(String),
    Conflict(Conflict),
}

#[derive(Debug, Clone, PartialEq)]
pub struct Conflict {
    /// İşaret satırlarındaki etiketler (örn. `HEAD`, `abc123 (mesaj)`).
    pub ours_label: String,
    pub theirs_label: String,
    pub ours: String,
    /// diff3 biçiminde ortak ata.
    pub base: Option<String>,
    pub theirs: String,
    /// İşaretleriyle birlikte orijinal blok; hiçbir taraf seçilmezse aynen kalır.
    pub raw: String,
}

/// Bir çakışma için seçim: ikisi de seçiliyse önce ours, sonra theirs.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Choice {
    pub ours: bool,
    pub theirs: bool,
}

fn marker<'a>(line: &'a str, m: &str) -> Option<&'a str> {
    let l = line.trim_end_matches(['\r', '\n']);
    let rest = l.strip_prefix(m)?;
    (rest.is_empty() || rest.starts_with(' ')).then(|| rest.trim())
}

pub fn parse_conflicts(content: &str) -> Vec<Segment> {
    #[derive(PartialEq)]
    enum At {
        Text,
        Ours,
        Base,
        Theirs,
    }
    let mut out = Vec::new();
    let mut text = String::new();
    let mut cur: Option<Conflict> = None;
    let mut at = At::Text;
    for line in content.split_inclusive('\n') {
        match (&at, &mut cur) {
            (At::Text, _) => {
                if let Some(label) = marker(line, "<<<<<<<") {
                    if !text.is_empty() {
                        out.push(Segment::Text(std::mem::take(&mut text)));
                    }
                    cur = Some(Conflict {
                        ours_label: label.to_owned(),
                        theirs_label: String::new(),
                        ours: String::new(),
                        base: None,
                        theirs: String::new(),
                        raw: line.to_owned(),
                    });
                    at = At::Ours;
                } else {
                    text.push_str(line);
                }
            }
            (_, Some(c)) => {
                c.raw.push_str(line);
                if at != At::Theirs && marker(line, "|||||||").is_some() {
                    c.base = Some(String::new());
                    at = At::Base;
                } else if at != At::Theirs && marker(line, "=======").is_some() {
                    at = At::Theirs;
                } else if at == At::Theirs && let Some(label) = marker(line, ">>>>>>>") {
                    c.theirs_label = label.to_owned();
                    out.push(Segment::Conflict(cur.take().expect("açık çakışma")));
                    at = At::Text;
                } else {
                    match at {
                        At::Ours => c.ours.push_str(line),
                        At::Base => c.base.get_or_insert_default().push_str(line),
                        _ => c.theirs.push_str(line),
                    }
                }
            }
            (_, None) => unreachable!("çakışma içindeyken blok her zaman açık"),
        }
    }
    // Kapanmamış blok: işaretleri bozmadan metin olarak bırak.
    if let Some(c) = cur {
        if let Some(Segment::Text(prev)) = out.last_mut() {
            prev.push_str(&c.raw);
        } else {
            text.push_str(&c.raw);
        }
    }
    if !text.is_empty() {
        out.push(Segment::Text(text));
    }
    out
}

/// Seçimlere göre dosya içeriği; `choices` çakışma sırasıyla.
pub fn resolve(segments: &[Segment], choices: &[Choice]) -> String {
    let mut out = String::new();
    let mut n = 0;
    for s in segments {
        match s {
            Segment::Text(t) => out.push_str(t),
            Segment::Conflict(c) => {
                let ch = choices.get(n).copied().unwrap_or_default();
                n += 1;
                if !ch.ours && !ch.theirs {
                    out.push_str(&c.raw);
                }
                if ch.ours {
                    out.push_str(&c.ours);
                }
                if ch.theirs {
                    out.push_str(&c.theirs);
                }
            }
        }
    }
    out
}

/// İçerikte hâlâ çakışma işareti var mı.
pub fn has_markers(content: &str) -> bool {
    content.lines().any(|l| marker(l, "<<<<<<<").is_some() || marker(l, ">>>>>>>").is_some())
}

#[cfg(test)]
mod tests {
    use super::*;

    const FILE: &str = "a\r\n<<<<<<< HEAD\r\nbiz\r\n||||||| base\r\neski\r\n=======\r\nonlar\r\n>>>>>>> feature (mesaj)\r\nz\r\n";

    #[test]
    fn parses_and_resolves_with_crlf() {
        let segs = parse_conflicts(FILE);
        assert_eq!(segs.len(), 3);
        let Segment::Conflict(c) = &segs[1] else { panic!("çakışma bekleniyordu") };
        assert_eq!((c.ours_label.as_str(), c.theirs_label.as_str()), ("HEAD", "feature (mesaj)"));
        assert_eq!((c.ours.as_str(), c.base.as_deref(), c.theirs.as_str()), ("biz\r\n", Some("eski\r\n"), "onlar\r\n"));
        let both = Choice { ours: true, theirs: true };
        assert_eq!(resolve(&segs, &[both]), "a\r\nbiz\r\nonlar\r\nz\r\n");
        assert_eq!(resolve(&segs, &[Choice { ours: false, theirs: true }]), "a\r\nonlar\r\nz\r\n");
        // Seçim yoksa dosya aynen kalır ve işaretler durur.
        let none = resolve(&segs, &[Choice::default()]);
        assert_eq!(none, FILE);
        assert!(has_markers(&none) && !has_markers(&resolve(&segs, &[both])));
    }

    #[test]
    fn unterminated_block_stays_as_text() {
        let segs = parse_conflicts("x\n<<<<<<< HEAD\nyarım\n");
        assert_eq!(segs, vec![Segment::Text("x\n<<<<<<< HEAD\nyarım\n".into())]);
    }
}
