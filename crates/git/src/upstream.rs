//! Which branch a local branch tracks.

use std::path::Path;

use git2::{Config, ErrorCode, Repository};

use crate::cli::GitEnv;
use crate::ops::{git, OpError};

/// The configured upstream of a local branch.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Upstream {
    /// Full ref, e.g. `refs/remotes/origin/x` (`refs/heads/x` for a local upstream). If git can't map it
    /// to a ref (the remote is no longer configured, or doesn't fetch that branch): `remote/branch`.
    pub name: String,
    /// `false`: configured, but the ref isn't here (deleted on the server and pruned, or never fetched).
    pub exists: bool,
}

/// Unlike `Branch::upstream`, this also reports an upstream whose ref no longer exists.
pub fn configured_upstream(path: &Path, branch: &str) -> Result<Option<Upstream>, git2::Error> {
    let repo = Repository::open(path)?;
    let config = repo.config()?.snapshot()?;
    let (Some(remote), Some(merge)) = (value(&config, &format!("branch.{branch}.remote"))?, value(&config, &format!("branch.{branch}.merge"))?) else {
        return Ok(None);
    };
    let elsewhere = crate::checkout_pr::follows_elsewhere(&repo, branch)?;
    let mapped = repo.branch_upstream_name(&format!("refs/heads/{branch}")).ok();
    let Some(name) = mapped.and_then(|n| n.as_str().ok().map(str::to_owned)) else {
        let branch = merge.strip_prefix("refs/heads/").unwrap_or(&merge);
        // A pull request from another repository has no ref here that could be missing.
        return Ok(Some(Upstream { name: format!("{remote}/{branch}"), exists: elsewhere }));
    };
    let exists = repo.refname_to_id(&name).is_ok();
    Ok(Some(Upstream { name, exists }))
}

fn value(config: &Config, key: &str) -> Result<Option<String>, git2::Error> {
    match config.get_string(key) {
        Ok(v) => Ok(Some(v).filter(|v| !v.is_empty())),
        Err(e) if e.code() == ErrorCode::NotFound => Ok(None),
        Err(e) => Err(e),
    }
}

/// `upstream` is a full ref, so that a local branch or tag called `origin/x` isn't taken instead.
/// Only the configuration changes: no branch moves.
pub(crate) fn set_upstream(repo: &Path, env: &GitEnv, branch: &str, upstream: Option<&str>) -> Result<String, OpError> {
    let flag = upstream.map_or("--unset-upstream".to_owned(), |up| format!("--set-upstream-to={up}"));
    git(repo, env, false, &["branch", &flag, "--", branch], &[], None)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{load, run_op, Op};

    #[test]
    fn sets_changes_and_removes_the_upstream() {
        let dir = std::env::temp_dir().join(format!("gc-upstream-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let env = GitEnv { identity: Some(("t".into(), "t@example.com".into())), ..GitEnv::default() };
        crate::init_repo(&dir, &env).unwrap();
        let out = |args: &[&str]| git(&dir, &env, false, args, &[], None).unwrap();
        let commit = |name: &str| {
            std::fs::write(dir.join(name), name).unwrap();
            run_op(&dir, &env, &Op::Commit { message: name.into(), amend: false, all: true }).unwrap();
        };
        let set = |branch: &str, up: Option<&str>| run_op(&dir, &env, &Op::SetUpstream { branch: branch.into(), upstream: up.map(str::to_owned) });
        let configured = |branch: &str| configured_upstream(&dir, branch).unwrap().map(|u| (u.name, u.exists));
        let tracking = |branch: &str| {
            let b = load(&dir, 10).unwrap().branches.into_iter().find(|b| b.name == branch && b.remote.is_none()).unwrap();
            (b.upstream, b.ahead, b.behind)
        };

        commit("one");
        out(&["remote", "add", "origin", "nowhere"]);
        out(&["update-ref", "refs/remotes/origin/main", "HEAD"]);
        out(&["update-ref", "refs/remotes/origin/özellik/x", "HEAD"]);
        out(&["switch", "--no-track", "-c", "özellik/x"]);
        commit("two");
        let tip = out(&["rev-parse", "HEAD"]);
        // Neither of these may be taken for the remote branch.
        out(&["branch", "--no-track", "origin/main", "HEAD"]);
        out(&["tag", "origin/main"]);

        assert_eq!(configured("özellik/x"), None);
        assert!(set("özellik/x", None).is_err(), "nothing to remove");
        set("özellik/x", Some("refs/remotes/origin/main")).unwrap();
        assert_eq!(configured("özellik/x"), Some(("refs/remotes/origin/main".into(), true)));
        assert_eq!(tracking("özellik/x"), (Some("origin/main".into()), 1, 0));
        set("özellik/x", Some("refs/remotes/origin/özellik/x")).unwrap();
        assert_eq!(tracking("özellik/x"), (Some("origin/özellik/x".into()), 1, 0));

        // The remote branch disappeared: the setting is still reported, and can be removed.
        out(&["update-ref", "-d", "refs/remotes/origin/özellik/x"]);
        assert_eq!(tracking("özellik/x"), (None, 0, 0));
        assert_eq!(configured("özellik/x"), Some(("refs/remotes/origin/özellik/x".into(), false)));
        assert!(set("özellik/x", Some("refs/remotes/origin/özellik/x")).is_err());
        set("özellik/x", None).unwrap();
        assert_eq!(configured("özellik/x"), None);

        // A local upstream, one the remote doesn't fetch, and one on a remote that is no longer configured.
        set("özellik/x", Some("refs/heads/origin/main")).unwrap();
        assert_eq!(configured("özellik/x"), Some(("refs/heads/origin/main".into(), true)));
        out(&["config", "remote.origin.fetch", "+refs/heads/main:refs/remotes/origin/main"]);
        out(&["config", "branch.özellik/x.remote", "origin"]);
        out(&["config", "branch.özellik/x.merge", "refs/heads/özellik/x"]);
        assert_eq!(configured("özellik/x"), Some(("origin/özellik/x".into(), false)), "clone of a single branch");
        out(&["config", "branch.özellik/x.remote", "old"]);
        assert_eq!(configured("özellik/x"), Some(("old/özellik/x".into(), false)));
        set("özellik/x", None).unwrap();
        assert_eq!(configured("özellik/x"), None);

        assert!(set("missing", Some("refs/remotes/origin/main")).is_err());
        assert_eq!(out(&["rev-parse", "HEAD"]), tip);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
