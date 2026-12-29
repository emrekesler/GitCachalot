//! What "Update all other branches" did, as a notification.

use gc_git::BranchUpdates;

use crate::i18n::t;
use crate::tf;

/// The first few names, so that the notification stays readable.
pub fn names(list: &[String]) -> String {
    const NAMED: usize = 5;
    let mut out = list[..list.len().min(NAMED)].join(", ");
    if list.len() > NAMED {
        out = format!("{out} {}", tf!("and {n} more", n = list.len() - NAMED));
    }
    out
}

/// The status (with whether it is an error) or, if some branches need the user, a notice; it stays longer.
pub fn report(u: &BranchUpdates) -> (Option<(String, bool)>, Option<String>) {
    let mut left = Vec::new();
    if !u.checked_out.is_empty() {
        left.push(tf!("Behind but checked out, use Pull there: {names}", names = names(&u.checked_out)));
    }
    if !u.diverged.is_empty() {
        left.push(tf!("Diverged from their upstream, check them out to merge or rebase: {names}", names = names(&u.diverged)));
    }
    if !u.other_name.is_empty() {
        left.push(tf!("They follow a branch with another name, pull them from their own menu: {names}", names = names(&u.other_name)));
    }
    let title = if !u.updated.is_empty() {
        tf!("Branches updated: {names}", names = names(&u.updated))
    } else if left.is_empty() && u.errors.is_empty() {
        t("There was nothing to update").into()
    } else {
        t("No branch was updated").into()
    };
    let mut lines = vec![title];
    if !u.errors.is_empty() {
        lines.push(t("Git couldn't move some branches:").into());
        lines.extend(u.errors.iter().cloned());
    }
    if !u.fetch_error.is_empty() {
        lines.push(t("Some remotes couldn't be fetched, so their branches may be out of date:").into());
        lines.extend(u.fetch_error.iter().cloned());
    }
    let failed = lines.len() > 1;
    let skipped = !left.is_empty();
    lines.splice(1..1, left);
    let text = lines.join("\n");
    if skipped && !failed { (None, Some(text)) } else { (Some((text, failed)), None) }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn long_lists_are_cut() {
        let list: Vec<String> = (1..=7).map(|n| format!("b{n}")).collect();
        assert_eq!(names(&list[..5]), "b1, b2, b3, b4, b5");
        assert!(names(&list).starts_with("b1, b2, b3, b4, b5 ") && names(&list).contains('2'));
    }
}
