//! Full messages of the commits the user made lately, to write one of them again.

use std::collections::HashSet;
use std::path::Path;

use git2::{Commit, ErrorCode, Repository, Sort};

#[derive(Debug, Clone, PartialEq)]
pub struct RecentMessage {
    pub message: String,
    /// When it was committed, in Unix seconds.
    pub time: i64,
}

const MAX_MESSAGES: usize = 50;
/// How far back to look for the user's own commits, so that a long history of other people's work stays quick.
const MAX_WALK: usize = 5000;

/// Newest first, each message once. HEAD's reflog also knows the commits that an amend, a reset or an undo took out
/// of the history; `email` finds the user's commits in the history of HEAD, such as those made in another clone.
pub fn recent_messages(path: &Path, email: &str) -> Result<Vec<RecentMessage>, git2::Error> {
    let repo = Repository::open(path)?;
    let mut found = Vec::new();
    let mut note = |c: &Commit| {
        let message = String::from_utf8_lossy(c.message_bytes()).trim().to_owned();
        // Git writes the messages of merges itself.
        if c.parent_count() < 2 && !message.is_empty() {
            found.push(RecentMessage { message, time: c.time().seconds() });
        }
    };

    if repo.reference_has_log("HEAD")? {
        for e in repo.reflog("HEAD")?.iter() {
            // Not `commit (cherry-pick)`: that message is usually someone else's.
            let written = e.message().ok().flatten().is_some_and(|m| ["commit: ", "commit (amend): ", "commit (initial): "].iter().any(|k| m.starts_with(k)));
            // Git may already have deleted a commit that only the reflog mentions.
            if written && let Ok(c) = repo.find_commit(e.id_new()) {
                note(&c);
            }
        }
    }

    let email = email.trim().to_lowercase();
    match repo.head() {
        Ok(head) if !email.is_empty() => {
            let mut walk = repo.revwalk()?;
            walk.set_sorting(Sort::TIME)?;
            walk.push(head.peel_to_commit()?.id())?;
            for id in walk.take(MAX_WALK) {
                let c = repo.find_commit(id?)?;
                if String::from_utf8_lossy(c.author().email_bytes()).to_lowercase() == email {
                    note(&c);
                }
            }
        }
        Ok(_) => {}
        Err(e) if e.code() == ErrorCode::UnbornBranch => {}
        Err(e) => return Err(e),
    }

    found.sort_by_key(|m| std::cmp::Reverse(m.time));
    let mut seen = HashSet::new();
    found.retain(|m| seen.insert(m.message.clone()));
    found.truncate(MAX_MESSAGES);
    Ok(found)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::GitEnv;
    use std::path::PathBuf;

    struct Repo(PathBuf);

    impl Repo {
        fn new(name: &str) -> Self {
            let dir = std::env::temp_dir().join(format!("gc-messages-{name}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&dir);
            std::fs::create_dir_all(&dir).unwrap();
            let r = Self(dir);
            r.git(0, "me", &["init", "-q", "-b", "main"]);
            r
        }

        /// `minute` tells the commits apart by date.
        fn git(&self, minute: i64, who: &str, args: &[&str]) {
            let env = GitEnv { identity: Some((who.into(), format!("{who}@x.com"))), ..GitEnv::default() };
            let mut cmd = env.command(&self.0, false);
            let date = format!("{} +0000", 1_700_000_000 + minute * 60);
            cmd.args(["-c", "commit.gpgsign=false"]).args(args).env("GIT_AUTHOR_DATE", &date).env("GIT_COMMITTER_DATE", &date);
            let out = crate::run(cmd, None).unwrap();
            assert!(out.ok, "git {args:?}: {}", out.stderr);
        }

        fn commit(&self, minute: i64, who: &str, message: &str) {
            self.git(minute, who, &["commit", "-q", "--allow-empty", "-m", message]);
        }

        fn messages(&self, email: &str) -> Vec<String> {
            recent_messages(&self.0, email).unwrap().into_iter().map(|m| m.message).collect()
        }
    }

    impl Drop for Repo {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn messages_that_left_the_history_are_found_too() {
        let r = Repo::new("reflog");
        assert!(r.messages("me@x.com").is_empty(), "no commits yet");
        r.commit(1, "me", "One\n\nWhy: ışık\n\nCo-authored-by: Bo <bo@x.com>");
        r.commit(2, "me", "Same");
        r.commit(3, "me", "Tpyo");
        r.git(4, "me", &["commit", "-q", "--allow-empty", "--amend", "-m", "Typo"]);
        r.commit(5, "me", "Same");
        r.git(6, "me", &["reset", "-q", "--hard", "HEAD~3"]);
        assert_eq!(r.messages("me@x.com"), ["Same", "Typo", "Tpyo", "One\n\nWhy: ışık\n\nCo-authored-by: Bo <bo@x.com>"]);
        // On a branch without commits the reflog is all there is.
        r.git(7, "me", &["switch", "-q", "--orphan", "empty"]);
        assert_eq!(r.messages("me@x.com").len(), 4);
    }

    #[test]
    fn only_the_users_own_commits_come_from_the_history() {
        let r = Repo::new("own");
        r.commit(1, "me", "Mine");
        r.commit(2, "bo", "Theirs");
        r.git(3, "me", &["switch", "-q", "-c", "side", "HEAD~1"]);
        r.commit(4, "me", "On the side");
        r.git(5, "me", &["switch", "-q", "main"]);
        r.git(6, "me", &["merge", "-q", "--no-ff", "-m", "Merge side", "side"]);
        // As in a fresh clone: nothing was committed here.
        std::fs::remove_file(r.0.join(".git/logs/HEAD")).unwrap();
        assert_eq!(r.messages("ME@x.com "), ["On the side", "Mine"]);
        assert!(r.messages("").is_empty());
    }
}
