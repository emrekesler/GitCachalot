//! Parses the conflict markers in the working directory (`<<<<<<<`, `|||||||`, `=======`, `>>>>>>>`) and produces the
//! content resolved according to the choices. Line endings (CRLF) are kept.

use std::ops::Range;

#[derive(Debug, Clone, PartialEq)]
pub enum Segment {
    Text(String),
    Conflict(Conflict),
}

#[derive(Debug, Clone, PartialEq)]
pub struct Conflict {
    /// Labels in the marker lines (e.g. `HEAD`, `abc123 (message)`).
    pub ours_label: String,
    pub theirs_label: String,
    pub ours: String,
    /// The common ancestor in diff3 style.
    pub base: Option<String>,
    pub theirs: String,
    /// The original block including its markers; stays as it is if neither side is chosen.
    pub raw: String,
}

/// Choice for one conflict: if both are chosen, ours first, then theirs.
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
    // Unclosed block: leave it as text without breaking the markers.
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

/// File content according to the choices; `choices` is in conflict order.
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

/// Where a conflict sits, as 0-based lines: its start in each side's file, and what it became in the result.
#[derive(Debug, Clone, PartialEq)]
pub struct Place {
    pub ours: usize,
    pub theirs: usize,
    /// Lines taken from ours, then from theirs; with nothing chosen the first is the whole marked block.
    pub output: [Range<usize>; 2],
}

/// One entry per conflict, for the content `resolve` produces with the same choices.
pub fn places(segments: &[Segment], choices: &[Choice]) -> Vec<Place> {
    let lines = |s: &str| s.matches('\n').count();
    let (mut ours, mut theirs, mut out) = (0, 0, 0);
    let mut places = Vec::new();
    for s in segments {
        match s {
            Segment::Text(t) => {
                let n = lines(t);
                (ours, theirs, out) = (ours + n, theirs + n, out + n);
            }
            Segment::Conflict(c) => {
                let ch = choices.get(places.len()).copied().unwrap_or_default();
                let first = match (ch.ours, ch.theirs) {
                    (true, _) => lines(&c.ours),
                    (false, true) => 0,
                    (false, false) => lines(&c.raw),
                };
                let mid = out + first;
                let end = mid + if ch.theirs { lines(&c.theirs) } else { 0 };
                places.push(Place { ours, theirs, output: [out..mid, mid..end] });
                (ours, theirs, out) = (ours + lines(&c.ours), theirs + lines(&c.theirs), end);
            }
        }
    }
    places
}

/// Whether the content still has conflict markers.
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
        // Without a choice the file stays as it is and the markers remain.
        let none = resolve(&segs, &[Choice::default()]);
        assert_eq!(none, FILE);
        assert!(has_markers(&none) && !has_markers(&resolve(&segs, &[both])));
    }

    #[test]
    fn places_follow_the_choices() {
        let segs = parse_conflicts("a\n<<<<<<< x\no1\no2\n=======\nt1\n>>>>>>> y\nb\n<<<<<<< x\no3\n=======\n>>>>>>> y\n");
        let both = Choice { ours: true, theirs: true };
        assert_eq!(
            places(&segs, &[both, Choice::default()]),
            [Place { ours: 1, theirs: 1, output: [1..3, 3..4] }, Place { ours: 4, theirs: 3, output: [5..9, 9..9] }]
        );
        assert_eq!(places(&segs, &[Choice { ours: false, theirs: true }, both])[0].output, [1..1, 1..2]);
    }

    #[test]
    fn unterminated_block_stays_as_text() {
        let segs = parse_conflicts("x\n<<<<<<< HEAD\nyarım\n");
        assert_eq!(segs, vec![Segment::Text("x\n<<<<<<< HEAD\nyarım\n".into())]);
    }
}
