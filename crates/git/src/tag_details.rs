//! What an annotated tag says beyond the commit it points to.

use std::path::Path;

use git2::{ErrorCode, Oid, Repository};

use crate::snapshot::Commit;

#[derive(Debug, Clone)]
pub struct TagDetails {
    pub commit: Commit,
    /// The tag object the ref points to; `None` for a lightweight tag, which is only a name.
    pub annotation: Option<Annotation>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Annotation {
    pub id: Oid,
    /// Name, email and Unix seconds; very old tags have none.
    pub tagger: Option<(String, String, i64)>,
    /// Without the signature.
    pub message: String,
    pub signed: bool,
}

/// Reads a tag; `name` without `refs/tags/`.
pub fn tag_details(path: &Path, name: &str) -> Result<TagDetails, git2::Error> {
    let repo = Repository::open(path)?;
    let reference = match repo.find_reference(&format!("refs/tags/{name}")) {
        Err(e) if e.code() == ErrorCode::NotFound => return Err(git2::Error::from_str("This tag no longer exists.")),
        r => r?,
    };
    let commit = Commit::read(&reference.peel_to_commit()?);
    let id = reference.resolve()?.target().unwrap_or(commit.id);
    let object = repo.find_object(id, None)?;
    let annotation = object.as_tag().map(|tag| {
        let text = String::from_utf8_lossy(tag.message_bytes().unwrap_or_default());
        let (message, signed) = split_signature(&text);
        let lossy = |bytes: &[u8]| String::from_utf8_lossy(bytes).into_owned();
        Annotation {
            id: tag.id(),
            tagger: tag.tagger().map(|s| (lossy(s.name_bytes()), lossy(s.email_bytes()), s.when().seconds())),
            message: message.trim_end().to_owned(),
            signed,
        }
    });
    Ok(TagDetails { commit, annotation })
}

/// A signature is the end of the message, from the last line that starts one; git separates them the same way.
fn split_signature(text: &str) -> (&str, bool) {
    const STARTS: [&str; 4] = ["-----BEGIN PGP SIGNATURE-----", "-----BEGIN PGP MESSAGE-----", "-----BEGIN SIGNED MESSAGE-----", "-----BEGIN SSH SIGNATURE-----"];
    let mut at = 0;
    let mut found = None;
    for line in text.split_inclusive('\n') {
        if STARTS.iter().any(|s| line.starts_with(s)) {
            found = Some(at);
        }
        at += line.len();
    }
    (&text[..found.unwrap_or(text.len())], found.is_some())
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use super::*;
    use crate::cli::{run, GitEnv};

    struct Fixture(PathBuf);

    impl Fixture {
        fn new(name: &str) -> Self {
            let dir = std::env::temp_dir().join(format!("gc-tag-details-{name}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&dir);
            std::fs::create_dir_all(&dir).unwrap();
            let f = Self(dir);
            f.git(&["init", "-q", "-b", "main"], None);
            f.git(&["commit", "-q", "--allow-empty", "-m", "Release it"], None);
            f
        }

        fn git(&self, args: &[&str], input: Option<&[u8]>) -> String {
            let env = GitEnv { identity: Some(("Ada".into(), "ada@example.com".into())), ..GitEnv::default() };
            let mut cmd = env.command(&self.0, false);
            cmd.args(args).env("GIT_COMMITTER_DATE", "@1000 +0000");
            let out = run(cmd, input).unwrap();
            assert!(out.ok, "{args:?}: {}", out.stderr);
            out.stdout.trim().to_owned()
        }

        fn tag(&self, name: &str) -> TagDetails {
            tag_details(&self.0, name).unwrap()
        }
    }

    impl Drop for Fixture {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn an_annotated_tag_has_its_own_message_and_author() {
        let f = Fixture::new("annotated");
        f.git(&["tag", "-a", "sürüm/v1", "-m", "Version 1", "-m", "- açılış\n- fixes"], None);
        let tag = f.tag("sürüm/v1");
        assert_eq!(tag.commit.summary, "Release it");
        let a = tag.annotation.unwrap();
        assert_eq!(a.id.to_string(), f.git(&["rev-parse", "refs/tags/sürüm/v1"], None));
        assert_eq!(a.tagger, Some(("Ada".into(), "ada@example.com".into(), 1000)));
        assert_eq!((a.message.as_str(), a.signed), ("Version 1\n\n- açılış\n- fixes", false));

        // A tag of a tag speaks for itself, but still leads to the commit; so does a packed one.
        f.git(&["tag", "-a", "again", "-m", "Outer", "sürüm/v1"], None);
        f.git(&["pack-refs", "--all"], None);
        let outer = f.tag("again");
        assert_eq!((outer.annotation.unwrap().message.as_str(), outer.commit.id), ("Outer", tag.commit.id));
    }

    #[test]
    fn a_lightweight_tag_has_only_its_commit() {
        let f = Fixture::new("light");
        f.git(&["tag", "v1"], None);
        // A branch of the same name isn't mistaken for the tag.
        f.git(&["commit", "-q", "--allow-empty", "-m", "Later"], None);
        f.git(&["branch", "v1"], None);
        let tag = f.tag("v1");
        assert_eq!((tag.commit.summary.as_str(), tag.annotation), ("Release it", None));
    }

    #[test]
    fn a_missing_tag_is_an_error() {
        let f = Fixture::new("missing");
        assert_eq!(tag_details(&f.0, "gone").unwrap_err().message(), "This tag no longer exists.");
        f.git(&["tag", "tree", "HEAD^{tree}"], None);
        assert!(tag_details(&f.0, "tree").is_err());
    }

    #[test]
    fn a_tag_without_a_tagger_or_a_message_and_one_in_another_encoding() {
        let f = Fixture::new("old");
        let head = f.git(&["rev-parse", "HEAD"], None);
        let write = |name: &str, rest: &[u8]| {
            let mut raw = format!("object {head}\ntype commit\ntag {name}\n").into_bytes();
            raw.extend(rest);
            let id = f.git(&["hash-object", "-t", "tag", "-w", "--literally", "--stdin"], Some(&raw));
            f.git(&["update-ref", &format!("refs/tags/{name}"), &id], None);
            f.tag(name).annotation.unwrap()
        };
        let old = write("old", b"\nFrom 2005\n");
        assert_eq!((old.tagger, old.message.as_str()), (None, "From 2005"));
        assert_eq!(write("empty", b"tagger A <a@b> 5 +0000\n\n").message, "");
        // Latin-1: unreadable characters are replaced, the rest is still shown.
        assert_eq!(write("latin", b"tagger A <a@b> 5 +0000\n\ncaf\xe9 v1\n").message, "caf\u{fffd} v1");
    }

    #[test]
    fn the_signature_is_not_part_of_the_message() {
        for kind in ["PGP", "SSH"] {
            let text = format!("One\n\nabout -----BEGIN {kind} SIGNATURE-----\n-----BEGIN {kind} SIGNATURE-----\nabc\n-----END {kind} SIGNATURE-----\n");
            assert_eq!(split_signature(&text), (format!("One\n\nabout -----BEGIN {kind} SIGNATURE-----\n").as_str(), true));
        }
        assert_eq!(split_signature("ş\nplain"), ("ş\nplain", false));
        assert_eq!(split_signature(""), ("", false));
    }
}
