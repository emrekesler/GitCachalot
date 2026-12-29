//! Suggesting a rebase for a branch that fell behind, and the questions asked before a rebase or merge
//! that would cause trouble: rewriting a shared branch, or merging the main branch into one's own.

use std::collections::BTreeMap;
use std::hash::{DefaultHasher, Hash, Hasher};

use eframe::egui::{self, vec2, Align2, Frame, Margin, Rect, RichText, Sense};
use gc_git::{Behind, Check, Me, Op, Pushed, RebaseAdvice, RepoOp, RepoSnapshot, Way};
use serde::{Deserialize, Serialize};

use crate::app::Action;
use crate::avatar::{self, Avatars};
use crate::dialog::{self, Foot, Kind};
use crate::i18n::t;
use crate::profile::Profile;
use crate::theme::{self, icons};
use crate::tf;

/// The last reminder about a branch, so that it isn't repeated all day.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Asked {
    /// The local date, `2026-12-29`.
    day: String,
    /// What was offered; something else to do is worth another reminder.
    way: String,
    /// "Don't suggest this again for this branch".
    never: bool,
}

/// Per repository and local branch.
pub type AskedMap = BTreeMap<String, BTreeMap<String, Asked>>;

pub fn today() -> String {
    chrono::Local::now().format("%Y-%m-%d").to_string()
}

fn way_key(way: &Way) -> &'static str {
    match way {
        Way::Rebase => "rebase",
        Way::FastForward => "fast-forward",
        Way::MergeAgain | Way::MergeShared(_) => "merge",
        Way::PullFirst { .. } => "pull",
    }
}

/// Whether to show the reminder by itself: once a day for each branch.
pub fn should_ask(asked: &AskedMap, repo: &str, b: &Behind, today: &str) -> bool {
    asked.get(repo).and_then(|branches| branches.get(&b.advice.branch)).is_none_or(|a| !a.never && (a.day != today || a.way != way_key(&b.way)))
}

/// Whether the user doesn't want to be reminded of this branch.
pub fn is_muted(asked: &AskedMap, repo: &str, branch: &str) -> bool {
    asked.get(repo).and_then(|b| b.get(branch)).is_some_and(|a| a.never)
}

/// Remembers the reminder and forgets branches that no longer exist.
pub fn remember(asked: &mut AskedMap, repo: &str, b: &Behind, never: bool, today: &str, snap: &RepoSnapshot) {
    let branches = asked.entry(repo.to_owned()).or_default();
    branches.retain(|name, _| snap.branches.iter().any(|b| b.remote.is_none() && b.name == *name));
    branches.insert(b.advice.branch.clone(), Asked { day: today.to_owned(), way: way_key(&b.way).to_owned(), never });
}

/// Changes when the suggestion has to be worked out again; `None` if there can't be one now.
pub fn state_key(snap: &RepoSnapshot) -> Option<u64> {
    if snap.op != RepoOp::None || snap.current_branch().is_none() {
        return None;
    }
    let mut h = DefaultHasher::new();
    snap.head_branch.hash(&mut h);
    for b in &snap.branches {
        (b.full_ref(), b.target.as_bytes(), &b.upstream).hash(&mut h);
    }
    Some(h.finish())
}

/// The suggestion is still about what is on screen.
pub fn is_current(snap: &RepoSnapshot, advice: &RebaseAdvice) -> bool {
    snap.op == RepoOp::None && snap.conflicts() == 0 && snap.head_branch.as_ref() == Some(&advice.branch) && snap.head_id == Some(advice.tip)
}

/// Every address the profile's owner may have committed with.
pub fn me(p: &Profile) -> Me {
    let emails = [&p.git_email, &p.bitbucket_email].into_iter().chain(&p.github_emails).cloned().collect();
    Me { emails, github: p.github_user.clone() }
}

fn force_push_note(ui: &mut egui::Ui, pushed: Option<&str>) {
    if let Some(remote) = pushed {
        ui.add_space(6.0);
        dialog::warning(ui, &tf!("This branch is already pushed to {remote}. After the rebase you have to force push it (with lease).", remote));
    }
}

pub(crate) fn stash_note(ui: &mut egui::Ui, wip: bool) {
    if wip {
        ui.add_space(6.0);
        ui.label(RichText::new(t("Your uncommitted changes are set aside during the rebase and put back afterwards.")).color(theme::c().text_dim));
    }
}

fn rebase_op(a: &RebaseAdvice) -> Action {
    // Names the branch, so nothing else is rebased if another one was checked out in the meantime.
    Action::Op(Op::RebaseBranch { branch: a.branch.clone(), onto: a.onto.clone() })
}

/// "25 behind" beside the branch name in the toolbar; without `behind` only its place is taken. Returns whether it was
/// clicked.
pub fn mark(ui: &mut egui::Ui, size: egui::Vec2, behind: Option<&Behind>) -> bool {
    let (rect, resp) = ui.allocate_exact_size(size, if behind.is_some() { Sense::click() } else { Sense::hover() });
    let Some(Behind { advice: a, .. }) = behind else { return false };
    let c = theme::c();
    let n = if a.behind > 999 { "999+".to_owned() } else { a.behind.to_string() };
    let long = tf!("{n} behind", n);
    let text = if size.x < 60.0 { format!("↓{n}") } else { long.clone() };
    crate::rows::name(&resp, &long);
    let p = ui.painter_at(rect);
    p.rect_filled(rect, 5.0, c.yellow.gamma_multiply(if resp.hovered() { 0.32 } else { 0.18 }));
    p.text(rect.center(), Align2::CENTER_CENTER, text, theme::semibold(12.0), c.yellow);
    let tip = tf!("{onto} has {n} commits that '{branch}' doesn't have yet.", n = a.behind, branch = a.branch, onto = a.onto);
    resp.on_hover_cursor(egui::CursorIcon::PointingHand).on_hover_text(tip).clicked()
}

/// The reminder about a branch that fell behind, with the best way to bring it up to date. Returns whether it stays
/// open.
pub fn reminder(ui: &mut egui::Ui, Behind { advice: a, way }: &Behind, never: &mut bool, wip: bool, actions: &mut Vec<Action>) -> bool {
    let sub = tf!("{onto} has {n} commits that '{branch}' doesn't have yet.", n = a.behind, branch = a.branch, onto = a.onto);
    dialog::head(ui, icons::GIT_BRANCH, t("This branch has fallen behind"), Some(&sub));
    ui.label(t("Features added there since then are missing here, so they can look broken when this branch is tested."));
    ui.add_space(6.0);
    ui.label(match way {
        Way::Rebase => tf!("A rebase puts your {n} commits on top of the latest {onto}, as if you had started today. Conflicts come up now instead of when the branch is merged, and the history stays free of extra merge commits.", n = a.ahead, onto = a.onto),
        Way::FastForward => t("This branch has no commits of its own yet, so it simply moves forward. No merge commit is needed.").into(),
        Way::MergeAgain => t("This branch already has merge commits, so another merge is the easy way. A rebase gives a straight history, but it can bring back conflicts you resolved in those merges.").into(),
        Way::MergeShared(names) => tf!("Others have commits on this branch too: {names}. A merge leaves their copies working, while a rebase would break them.", names = crate::update_branches::names(names)),
        Way::PullFirst { .. } => t("Its remote branch has commits that you don't have yet. Pull them first.").into(),
    });
    if a.conflicts {
        ui.add_space(6.0);
        dialog::warning(ui, &tf!("Some of your changes conflict with {onto}; you will be asked to resolve them.", onto = a.onto));
    }
    if *way == Way::Rebase {
        force_push_note(ui, a.pushed.as_deref());
        stash_note(ui, wip);
    }
    ui.add_space(8.0);
    ui.checkbox(never, t("Don't remind me of this branch again"));
    let merge = Action::Op(Op::Merge(a.onto.clone()));
    // The recommended one is last, where the other dialogs have it.
    let ways = match way {
        Way::Rebase => vec![(t("Rebase"), rebase_op(a))],
        Way::FastForward => vec![(t("Fast-forward"), Action::Op(Op::FastForward(a.onto.clone())))],
        Way::MergeAgain | Way::MergeShared(_) => vec![(t("Rebase anyway"), rebase_op(a)), (t("Merge"), merge)],
        Way::PullFirst { diverged } => vec![(t("Pull"), Action::Op(Op::Pull { rebase: *diverged }))],
    };
    let last = ways.len() - 1;
    let buttons: Vec<_> = ways.iter().enumerate().map(|(i, (label, _))| (*label, if i == last { Kind::Primary } else { Kind::Plain }, true)).collect();
    match dialog::foot(ui, &buttons, false) {
        Foot::Pick(i) => {
            actions.extend(ways.into_iter().nth(i).map(|(_, action)| action));
            false
        }
        Foot::Cancel => false,
        Foot::None => true,
    }
}

/// The question that `check` raises about `op`. Returns whether it stays open.
pub fn question(ui: &mut egui::Ui, op: &Op, check: &Check, wip: bool, avatars: &mut Avatars, actions: &mut Vec<Action>) -> bool {
    let go = |actions: &mut Vec<Action>| actions.push(Action::Confirmed(op.clone(), check.clone()));
    // These rewrite commits without being a rebase.
    let anyway = if matches!(op, Op::AddToCommit(_) | Op::ChangeAuthor { .. } | Op::DropCommits { .. }) { t("Change anyway") } else { t("Rebase anyway") };
    let foot = match check {
        Check::RebaseInstead(a) => {
            dialog::head(ui, icons::GIT_BRANCH, t("Rebase instead of merging?"), Some(&format!("{}  →  {}", a.onto, a.branch)));
            ui.label(tf!("Merging {onto} into your own branch adds a merge commit each time and tangles the history.", onto = a.onto));
            ui.add_space(6.0);
            ui.label(if a.ahead == 0 {
                tf!("'{branch}' has no commits of its own yet, so a rebase simply moves it forward to {onto}.", branch = a.branch, onto = a.onto)
            } else {
                tf!("A rebase puts your {n} commits on top of {onto} instead: the same code with a straight history.", n = a.ahead, onto = a.onto)
            });
            force_push_note(ui, a.pushed.as_deref());
            stash_note(ui, wip);
            let foot = dialog::foot(ui, &[(t("Continue with merge"), Kind::Plain, true), (t("Rebase"), Kind::Primary, true)], false);
            if let Foot::Pick(1) = foot {
                actions.push(rebase_op(a));
                return false;
            }
            foot
        }
        Check::Shared(p) => {
            shared(ui, p, avatars);
            dialog::foot(ui, &[(anyway, Kind::Danger, true)], false)
        }
        Check::Unknown(why) => {
            dialog::head(ui, icons::WARNING, t("Couldn't check whether others work on this branch"), Some(why));
            dialog::warning(ui, t("If they do, a rebase breaks the history of their copies."));
            dialog::foot(ui, &[(anyway, Kind::Danger, true)], false)
        }
        Check::Overwrites(files) => {
            let merge = matches!(op, Op::Merge(_));
            dialog::head(ui, icons::WARNING, if merge { t("Merge over ignored files?") } else { t("Write over ignored files?") }, None);
            let paths: Vec<&str> = files.iter().map(String::as_str).collect();
            dialog::files(ui, if merge {
                t("The merge writes over these ignored files on your disk, and your version is lost. Copy them first if you need them:")
            } else {
                t("The commits bring these files back, but they are ignored and still on your disk. Your version is overwritten and lost. Copy them first if you need them:")
            }, &paths);
            dialog::foot(ui, &[(if merge { t("Merge anyway") } else { t("Overwrite") }, Kind::Danger, true)], false)
        }
        Check::Clear => return false,
    };
    match foot {
        Foot::Pick(_) => {
            go(actions);
            false
        }
        Foot::Cancel => false,
        Foot::None => true,
    }
}

fn shared(ui: &mut egui::Ui, p: &Pushed, avatars: &mut Avatars) {
    const ROW: f32 = 36.0;
    let remote = p.remote_name();
    dialog::head(ui, icons::WARNING, &tf!("Others work on '{branch}' too", branch = p.branch), None);
    ui.label(tf!("This rewrites commits that are already on {remote}. Once you force push it (with lease), the history of these people's copies no longer matches:", remote));
    ui.add_space(6.0);
    egui::ScrollArea::vertical().id_salt("shared people").max_height(ROW * 3.0).show_rows(ui, ROW, p.people.len(), |ui, rows| {
        for m in &p.people[rows] {
            let (rect, resp) = ui.allocate_exact_size(vec2(ui.available_width(), ROW), Sense::hover());
            let url = avatars.url(ui.ctx(), &m.email, m.last);
            avatar::paint(ui, Rect::from_center_size(rect.left_center() + vec2(14.0, 0.0), vec2(26.0, 26.0)), url.as_deref(), &m.name, theme::c().accent);
            let count = ui.painter().text(rect.right_center() - vec2(10.0, 0.0), Align2::RIGHT_CENTER, tf!("{n} commits", n = m.commits), egui::FontId::proportional(12.0), theme::c().text_dim);
            let text = Rect::from_min_max(rect.min + vec2(36.0, 0.0), egui::pos2(count.left() - 8.0, rect.max.y));
            let line = |text: &str, font, color, width| {
                let mut job = egui::text::LayoutJob::simple_singleline(text.to_owned(), font, color);
                job.wrap = egui::text::TextWrapping::truncate_at_width(width);
                ui.painter().layout_job(job)
            };
            let name = line(&m.name, theme::semibold(14.0), theme::c().text_strong, text.width());
            let mail = line(&m.email, egui::FontId::proportional(12.0), theme::c().text_dim, text.width());
            let top = text.center().y - (name.size().y + mail.size().y) / 2.0;
            let below = top + name.size().y;
            ui.painter().galley(egui::pos2(text.left(), top), name, theme::c().text_strong);
            ui.painter().galley(egui::pos2(text.left(), below), mail, theme::c().text_dim);
            resp.on_hover_text(format!("{} <{}>", m.name, m.email));
        }
    });
    ui.add_space(4.0);
    ui.label(RichText::new(t("People who pulled the branch but never committed to it can't be known from Git.")).small().color(theme::c().text_dim));
    if p.missing > 0 {
        ui.add_space(4.0);
        dialog::warning(ui, &tf!("{remote} has {n} commits that your branch doesn't have. Pull first, or the force push removes them.", remote, n = p.missing));
    }
    ui.add_space(8.0);
    let text = instructions(p);
    ui.horizontal(|ui| {
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            theme::copy_button(ui, &text, t("Copy this text to send it to them"));
            ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                ui.add(egui::Label::new(RichText::new(t("What they should do after your force push")).font(theme::semibold(14.0)).color(theme::c().text_strong)).wrap());
            });
        });
    });
    // All of it, unless the window is too low for the rest of the dialog.
    let steps_h = (ui.ctx().content_rect().height() - 480.0).clamp(90.0, 220.0);
    Frame::NONE.fill(theme::c().input).corner_radius(4).inner_margin(Margin::same(8)).show(ui, |ui| {
        ui.set_width(ui.available_width());
        egui::ScrollArea::vertical().id_salt("shared steps").max_height(steps_h).show(ui, |ui| {
            ui.add(egui::Label::new(RichText::new(&text).size(13.0)).wrap().selectable(true));
        });
    });
}

/// For the others on the branch, once the rewritten branch is pushed.
fn instructions(p: &Pushed) -> String {
    let remote = p.remote_name();
    [
        tf!("I rewrote the history of '{branch}' with a rebase and force pushed it. To update your copy:", branch = p.remote_branch),
        t("1. If you have uncommitted changes, commit or stash them first.").to_owned(),
        t("2. If you have no unpushed commits, delete your local branch and check it out again, or run this on the branch:").to_owned(),
        "    git fetch".to_owned(),
        format!("    git reset --hard {remote}"),
        t("3. If you have unpushed commits, don't delete the branch and don't reset it. Run this on the branch:").to_owned(),
        "    git pull --rebase".to_owned(),
    ]
    .join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;
    use gc_git::{Oid, Teammate};

    fn advice(behind: usize) -> RebaseAdvice {
        RebaseAdvice {
            branch: "feature/x".into(),
            tip: Oid::ZERO_SHA1,
            onto: "origin/dev".into(),
            fork: Oid::ZERO_SHA1,
            ahead: 2,
            behind,
            pushed: Some("origin/feature/x".into()),
            conflicts: true,
        }
    }

    fn pushed(people: usize) -> Pushed {
        let person = |i: usize| Teammate { name: format!("Çok Uzun Bir İsim {i} ").repeat(8), email: String::new(), commits: i, last: Oid::ZERO_SHA1 };
        Pushed {
            branch: "feature/x".into(),
            tip: Oid::ZERO_SHA1,
            remote: "origin".into(),
            remote_branch: "feature/x".into(),
            people: (0..people).map(person).collect(),
            missing: 1,
        }
    }

    fn behind(way: Way) -> Behind {
        Behind { advice: advice(12), way }
    }

    #[test]
    fn a_branch_is_brought_up_once_a_day() {
        let mut asked = AskedMap::new();
        let ask = |asked: &AskedMap, repo: &str, way: Way, day: &str| should_ask(asked, repo, &behind(way), day);
        assert!(ask(&asked, "repo", Way::Rebase, "2026-12-29"));
        let entry = |never| Asked { day: "2026-12-29".into(), way: "rebase".into(), never };
        asked.entry("repo".into()).or_default().insert("feature/x".into(), entry(false));
        assert!(!ask(&asked, "repo", Way::Rebase, "2026-12-29"));
        assert!(ask(&asked, "repo", Way::Rebase, "2026-12-30"));
        assert!(ask(&asked, "other", Way::Rebase, "2026-12-29"));
        // Pulled in between, for example.
        assert!(ask(&asked, "repo", Way::MergeAgain, "2026-12-29"));
        asked.entry("repo".into()).or_default().insert("feature/x".into(), entry(true));
        assert!(!ask(&asked, "repo", Way::MergeAgain, "2027-01-01") && is_muted(&asked, "repo", "feature/x"));
        // What an older version wrote; "never" still counts.
        let old: Asked = toml::from_str("fork = \"abc\"\nbehind = 10\nnever = true\n").unwrap();
        assert!(old.never);
        // Survives the settings file, whatever characters the names have.
        let mut config = crate::profile::Config { rebase_asked: asked.clone(), ..Default::default() };
        config.rebase_asked.insert("C:\\kod\\özel.repo".into(), asked["repo"].clone());
        let text = toml::to_string_pretty(&config).unwrap();
        assert_eq!(toml::from_str::<crate::profile::Config>(&text).unwrap().rebase_asked, config.rebase_asked);
    }

    #[test]
    fn instructions_name_the_remote_branch() {
        let text = instructions(&pushed(1));
        assert!(text.contains("git reset --hard origin/feature/x") && text.contains("git pull --rebase"), "{text}");
    }

    #[test]
    fn the_reminder_fits_and_offers_what_suits_the_branch() {
        let many: Vec<String> = (0..40).map(|i| format!("Çok Uzun Bir İsim {i}")).collect();
        for way in [Way::Rebase, Way::FastForward, Way::MergeAgain, Way::MergeShared(many), Way::PullFirst { diverged: true }] {
            let ctx = egui::Context::default();
            theme::apply(&ctx);
            let mut size = egui::Vec2::ZERO;
            let input = egui::RawInput { screen_rect: Some(Rect::from_min_size(egui::Pos2::ZERO, vec2(1000.0, 600.0))), ..Default::default() };
            for _ in 0..3 {
                ctx.run_ui(input.clone(), |ui| {
                    let r = ui.scope(|ui| {
                        ui.set_width(520.0);
                        assert!(reminder(ui, &behind(way.clone()), &mut false, true, &mut Vec::new()));
                    });
                    size = r.response.rect.size();
                })
                .drop_without_applying_deltas();
            }
            assert!(size.x <= 521.0 && size.y < 580.0, "{way:?}: {size:?}");
        }
    }

    /// Long names and a big team neither widen the dialog nor push its buttons off a small window.
    #[test]
    fn dialogs_keep_their_size() {
        let op = Op::Rebase("origin/dev".into());
        for check in [Check::Shared(pushed(200)), Check::RebaseInstead(advice(12)), Check::Unknown("x".into())] {
            let ctx = egui::Context::default();
            theme::apply(&ctx);
            let mut size = egui::Vec2::ZERO;
            // The smallest window the app allows.
            let screen = Rect::from_min_size(egui::Pos2::ZERO, vec2(1000.0, 600.0));
            let input = egui::RawInput { screen_rect: Some(screen), ..Default::default() };
            for _ in 0..3 {
                ctx.run_ui(input.clone(), |ui| {
                    let r = ui.scope(|ui| {
                        ui.set_width(520.0);
                        assert!(question(ui, &op, &check, true, &mut Avatars::new(), &mut Vec::new()));
                    });
                    size = r.response.rect.size();
                })
                .drop_without_applying_deltas();
            }
            assert!(size.x <= 521.0 && size.y < 580.0, "{check:?}: {size:?}");
        }
    }
}
