<p align="center">
  <img src="logo/icons/256x256.png" width="128" height="128" alt="GitCachalot logo">
</p>

<h1 align="center">GitCachalot</h1>

<p align="center">
  <strong>The free, open-source GitKraken alternative that keeps work and personal accounts apart.</strong><br>
  Commit graph, interactive rebase, merge conflict resolution and per-profile GitHub and Bitbucket Cloud accounts — in a small native app written in Rust, no Electron.
</p>


<p align="center">
  <a href="https://github.com/emrekesler/GitCachalot/releases/latest"><img src="https://img.shields.io/github/v/release/emrekesler/GitCachalot?label=download" alt="Latest release"></a>
  <a href="https://github.com/emrekesler/GitCachalot/actions/workflows/ci.yml"><img src="https://github.com/emrekesler/GitCachalot/actions/workflows/ci.yml/badge.svg" alt="CI"></a>
  <a href="https://github.com/emrekesler/GitCachalot/actions/workflows/release.yml"><img src="https://github.com/emrekesler/GitCachalot/actions/workflows/release.yml/badge.svg" alt="Release build"></a>
  <img src="https://img.shields.io/badge/platform-Windows%20%7C%20macOS%20%7C%20Linux-blue" alt="Windows, macOS and Linux">
  <img src="https://img.shields.io/badge/built%20with-Rust-orange" alt="Built with Rust">
  <a href="#license"><img src="https://img.shields.io/badge/license-MIT%20OR%20Apache--2.0-green" alt="License: MIT OR Apache-2.0"></a>
</p>

GitCachalot is a desktop Git client for developers who juggle many repositories and more than one identity. It starts instantly, stays responsive on large histories, and keeps work and personal accounts strictly apart. Every feature is free, on private repositories too.

Coming from GitKraken? GitCachalot can import your open tabs, recent repositories and git identity.

**[Why GitCachalot?](https://gitcachalot.emrekesler.com.tr/#name)** A cachalot is a sperm whale. The giant squid, one possible inspiration for the legend of the Kraken, is on its menu. That’s the little joke behind the whale in our logo.

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/screenshots/graph-dark.png">
  <img src="docs/screenshots/graph-light.png" alt="GitCachalot commit graph showing feature branches merging into main, release tags and the files changed in the selected commit">
</picture>

<details>
<summary>Compare the same history in the classic graph</summary>

![Classic graph with author initials on each branch and merge lines across the history](docs/screenshots/graph-classic.png)

</details>

## Review a change

Open a file from the selected commit to compare both versions side by side. Here, the search API adds a country filter and updates its cache key to keep results separate.

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/screenshots/diff-dark.png">
  <img src="docs/screenshots/diff-light.png" alt="Split diff of query.ts showing changes to the country filter, result limit and cache key alongside the commit details">
</picture>

*Screenshots use Atlas API, a fictional repository with a sample commit history.*

## Features

- **Commit graph** — colored lanes, branch and tag labels, avatars, virtualized rendering for long histories.
- **Branches** — checkout, create, rename, choose the upstream, delete (single, a whole folder, or on the remote), clean up merged and orphaned ones together, drag a branch onto another to merge or rebase.
- **Switch branches from the keyboard** — `Ctrl+B` (`⌘B` on macOS) or a click on the branch name in the toolbar: type a part of a name and press Enter. The branches you used last come first.
- **Pull or push another branch** — fast-forward or push a branch from its menu without leaving the one you are on.
- **Update all branches** — fetch and fast-forward every other local branch that fell behind, in one go; the ones that diverged are left alone and named.
- **Back to the remote's version** — someone rewrote a branch and force pushed? Reset yours to the remote branch from its menu; first you see which commits leave it, and uncommitted changes are kept.
- **Push up to a commit** — push the finished commits of your branch and keep the later ones to yourself, from the commit menu.
- **Clone** — choose a repository from your GitHub or Bitbucket account, or type any address; watch the progress in percent, and cancel at any time without anything half-finished staying behind.
- **Worktrees** — open a branch in its own folder and tab without leaving the one you are on, and remove it when you are done.
- **Your own sidebar order** — drag a section header (LOCAL, REMOTE, TAGS…) to where you want it; the order is remembered.
- **Focus** — show the history of just one or a few branches in the graph.
- **Hardware acceleration** — the graphics card built into the processor draws the window if there is one; choose another card or turn it off in the settings (Windows and Linux; a Mac always uses its own). If a card is gone or crashes at the start, the processor takes over.
- **Auto stash** — uncommitted changes that would block a checkout or pull are stashed and put back for you.
- **Compare branches** — see the commits and files a branch adds since it split from another one, like a pull request, before you push or merge.
- **Compare with your current files** — see everything that changed since a commit or a tag, including what you haven't committed yet.
- **Tags** — create lightweight or annotated tags, read who made a tag, when and with what message, push them and delete them, locally and on the remote.
- **Remotes** — add, edit, rename, fetch and remove remotes from the sidebar.
- **Arrow keys** — `↑` and `↓` move through the commits, or through the changed files while a diff is open; hold `Shift` to select several commits.
- **Commit search** — `Ctrl+F` (`⌘F` on macOS) finds commits by message, author, SHA, branch or tag and jumps between the matches.
- **Where is this commit?** — see which branches and tags already have a commit, and the first release it was in, from the commit menu.
- **One author's commits** — click the AUTHOR heading of the graph and pick someone: their commits stay bright and the others fade.
- **Search in changes** — find the commits that added or removed a text, such as a function name, and open the file at that spot; it starts when you pause typing.
- **Behind reminder** — a branch that fell five or more commits behind the one it came from shows that beside its name, and once a day you are asked to bring it up to date: with a rebase, or with a merge or fast-forward where that suits the branch better. Merging the main branch into your own asks whether you would rather rebase, and before a rebase rewrites a branch others work on, you see who they are and what they should do.
- **Merge preview** — see which files would conflict, and which uncommitted changes are in the way, before you merge a branch.
- **Interactive rebase** — reorder, pick, reword, edit, squash, fixup and drop commits visually.
- **Squash merge** — bring a branch in as one new commit; its commits are listed in the message and their authors stay credited.
- **Merge conflict resolution** — side-by-side ours / theirs view with line numbers, per-conflict choices and an editable result; conflicted files are grouped at the top of the changes panel.
- **Resolve a conflict again** — took the wrong side? Bring back a conflict you already resolved, without aborting the merge or rebase.
- **Co-authors** — credit the people you worked with: pick them from the repository's authors and they are added to the commit message.
- **Commit from the keyboard** — `Ctrl+Enter` (`⌘Enter` on macOS) commits while you are writing the message.
- **Reuse a commit message** — pick one of your recent messages below the commit box, even one that an undo or an amend took out of the history.
- **Commit message drafts** — close the tab, switch the profile or quit halfway through a commit message; it is there again when you open the repository.
- **Partial staging** — stage, unstage or discard single hunks or selected lines.
- **Stop tracking** — committed a config file or a build folder by mistake? Take it out of git and add it to `.gitignore`; it stays on your disk.
- **Fix an earlier commit** — add the staged changes to an older commit from its menu; your files stay as they are.
- **Move commits to a new branch** — committed on `main` by mistake? Move your latest commits to a new branch from the commit menu; your files stay as they are.
- **Drop commits** — take one or several commits out of your branch from the commit menu; the later ones are applied again without them.
- **Revert a merge** — undo a merged branch with a new commit; see what each side would lose and choose which one stays.
- **Revert several commits** — select them in the graph and revert them all from the menu; if one conflicts, resolve or skip it and go on with the rest.
- **Commit hooks** — when a hook refuses a commit, read what it wrote and commit without the hooks if you need to.
- **Change the author** — committed with the wrong profile? Give one or several commits the right name and email; your files stay as they are.
- **Restore a file** — bring back a single file as it was in any commit, or just before it.
- **Discard all changes** — from the WIP row or the changes panel, with an optional backup in the stash list.
- **Patch files** — save one or several commits as a patch, and see what is in a patch or diff file before you apply it.
- **Ignore files** — add an untracked file, its extension or its folder to `.gitignore` from the file menu.
- **Filter changed files** — type part of a name to find a file among many changes, and stage or unstage just the ones shown.
- **Select several files** — pick changed files with `Ctrl` (`⌘` on macOS) or `Shift` and stage, unstage or discard them together.
- **Stage by folder** — stage, unstage or discard everything in a folder from the file tree.
- **Diff viewer** — split and inline views, syntax highlighting, full-file view, an ignore-whitespace toggle, blame and file history.
- **Blame, step by step** — point at a line to read why it was changed, click to go to that commit, or see the blame as it was before it, also through a rename.
- **Image diff** — see the old and the new version of a changed PNG, JPEG, BMP or ICO file, with their dimensions and file sizes.
- **Find in a diff** — `Ctrl+F` (`⌘F` on macOS) in an open diff or blame marks every match and jumps between them.
- **Copy from a diff** — drag over the code and press `Ctrl+C` (`⌘C` on macOS); side by side, only the version you started on is copied, without line numbers or +/− signs.
- **Undo / redo** for commits, checkouts, merges, rebases and branch deletions.
- **Find lost commits** — list commits left behind by a reset, an amend or a deleted branch, see what they changed and bring them back with a new branch.
- **Stash a single file** — move one file’s changes to a stash from the file menu and leave the rest in place.
- **Stash only what is staged** — set the staged changes aside and keep working on the rest, from the WIP row or the **Staged Files** header.
- **Branch from a stash** — a stash that no longer fits your branch gets a new one, at the commit it was made on.
- **Rename a stash** — give a stash a name you’ll recognize; it keeps its place in the list.
- **Profiles** — separate work and personal profiles, each with its own open tabs, commit identity, SSH key, GitHub account and Bitbucket Cloud account.
- **GitHub and Bitbucket Cloud** — list open pull requests, see badges on branches, create pull requests, and open a commit’s page or copy its link. Tokens live in the OS keychain.
- **Check out a pull request** — get an open pull request as a local branch from its menu, also one that comes from a fork, and Pull its later commits.
- **Workspaces** — point at a folder and every repository inside it is listed on the start page.
- **Auto fetch** — the open repository is fetched in the background; choose how often, or turn it off, in Settings. If a remote can't be fetched, the sidebar says why and how old its branches are.
- **Live updates** — the working tree is watched; changes show up without refreshing.
- **Import from GitKraken** — bring over open tabs, recent repositories and git identity.
- **Automatic updates** — new versions are downloaded, signature-checked and installed from inside the app.
- **Translations** — English and Turkish; easy to add more.
- **Themes** — five built in (Studio Light, Studio Dark, Night Sea, Dark, Light), plus your own themes as simple TOML files.

## Install

Download the file for your system from the [latest release](https://github.com/emrekesler/GitCachalot/releases/latest). `git` must be installed and on your `PATH`.

| System | File | How to install |
|---|---|---|
| Windows | `gitcachalot_<version>_x64-setup.exe` | Run it. The installer isn't code-signed yet, so if SmartScreen warns, choose **More info → Run anyway**. |
| macOS (Apple Silicon) | `.dmg` | Open it and drag GitCachalot to Applications. The app isn't notarized yet: if macOS blocks it, right-click the app → **Open**; if it says the app is damaged, run `xattr -cr /Applications/GitCachalot.app`. |
| Debian / Ubuntu | `.deb` | `sudo apt install ./gitcachalot_<version>_amd64.deb` (installs `git` too). |
| Other Linux | `.tar.gz` | `tar -xzf gitcachalot_<version>_x86_64-linux.tar.gz` and run `./gitcachalot`. |

### Updates

GitCachalot checks for a new version at startup (or from **Settings → General → Check for updates**). On Windows and macOS, click the update button in the bottom-right corner: the update is downloaded, its signature is verified and it is installed, then the app restarts. On Linux the button opens the download page.

### GitHub and Bitbucket Cloud

In **Settings → Integrations**, select a profile and choose **Sign in with GitHub** or **Sign in with Bitbucket**. Approve access in your default browser on the same computer, then return to GitCachalot. You can switch from a manual token without disconnecting first. The new login replaces the previous credential only after account verification.

Browser sign-in uses the [GitCachalot OAuth service](services/oauth/README.md) for token exchange and renewal. It processes tokens in memory. GitCachalot keeps the access and refresh tokens in the OS credential store and contacts the provider directly for repository operations. **Disconnect** removes the local credential. To revoke the application's access, also revoke its authorization in your provider's settings.

For a direct connection without the OAuth service, expand **Use a GitHub personal access token** or **Use a Bitbucket API token**.

#### Manual Bitbucket setup

1. Create a [scoped Atlassian API token](https://id.atlassian.com/manage-profile/security/api-tokens) for Bitbucket. Select `read:user:bitbucket` for account verification. For private repositories and PRs, add `read:repository:bitbucket` and `read:pullrequest:bitbucket`. Add `read:workspace:bitbucket` to choose the repository to clone from a list. Add `write:repository:bitbucket` for HTTPS pushes and `write:pullrequest:bitbucket` to create PRs.
2. In **Settings → Integrations → Bitbucket Cloud → Use a Bitbucket API token**, enter your Atlassian account email and API token. Choose **Connect to Bitbucket**.
3. Open or clone a repository using its HTTPS or SSH URL. SSH uses your existing key. Keep tokens out of clone URLs.
4. Open **Pull Requests** in the sidebar or right-click a pushed local branch to create a PR. The list shows up to 100 open PRs from `origin` or the first remote when there is no `origin`.

## Build from source

Requirements:

- Rust (stable) and `git`
- Windows: Visual Studio Build Tools with the C++ workload
- macOS: Xcode Command Line Tools (`xcode-select --install`)
- Linux (Debian/Ubuntu): `sudo apt install build-essential pkg-config libxcb-render0-dev libxcb-shape0-dev libxcb-xfixes0-dev libxkbcommon-dev`; tokens are stored through the Secret Service (GNOME Keyring or KWallet)

```sh
cargo run --release -p gitcachalot
```

The workspace has three crates: `crates/app` (the egui user interface), `crates/git` (git operations: libgit2 for reading, the git CLI for writing) and `crates/graph` (commit graph layout).

## Translations

English is the base language: strings are written in English in the code and used as translation keys. The language is asked on the first start (English is preselected) and can be changed in **Settings → General**.

- Translations live in `locales/<code>.toml` as `"English text" = "translation"`. Keep `{name}` placeholders as they are.
- To add a language, add `locales/<code>.toml` and one line to `Lang` in `crates/app/src/i18n.rs`.
- `cargo test` lists any strings missing from the Turkish file.

## Themes

Pick a theme in **Settings → General**. **Themes folder** opens the folder for your own themes (`<config>/GitCachalot/themes`, e.g. `%APPDATA%\GitCachalot\themes` on Windows); each `<name>.toml` there shows up as a theme called `<name>`.

A theme starts from `base` (`dark` or `light`, default `dark`) and overrides only the colors it lists, as `"#rrggbb"`:

```toml
base = "dark"

[colors]
accent = "#f15a19"
incoming = "#f2ca33"   # commits to pull (↓ next to a branch)
outgoing = "#4fc3f7"   # commits to push (↑)
lanes = ["#15a0bf", "#0669f7", "#8e00c2"]   # graph columns; repeats if shorter than 10
```

All keys: `bg`, `panel`, `panel_hi`, `toolbar`, `toolbar_hi`, `toolbar_hover`, `header`, `input`, `border`, `row_selected`, `row_hover`, `checked_out`, `warning_bg`, `text`, `text_dim`, `text_disabled`, `text_strong`, `selected_text`, `accent`, `green`, `red`, `orange`, `yellow`, `add_bg`, `del_bg`, `incoming`, `outgoing`, `lanes`. The defaults are `DARK` and `LIGHT` in `crates/app/src/theme.rs`.

## Releasing

1. Bump `version` under `[workspace.package]` in `Cargo.toml` and commit.
2. Push a matching tag: `git tag v0.2.0 && git push origin v0.2.0`
3. GitHub Actions (`.github/workflows/release.yml`) builds the Windows, macOS and Linux packages, signs them and attaches them to the release together with `latest.json`, which installed apps use to update themselves. The release notes list the commit subjects since the previous tag, so write them for users.

Signing needs two repository secrets: `UPDATER_PRIVATE_KEY` and `UPDATER_PRIVATE_KEY_PASSWORD`. Create a key pair with `cargo packager signer generate --path updater.key --password <password>`, store the private key and password as those secrets, and put the public key (`updater.key.pub`) in `PUBKEY` in `crates/app/src/update.rs`. Never commit the private key.

To package locally: `cargo install cargo-packager --locked`, then `cargo packager --release -p gitcachalot` (output in `dist/`).

## Roadmap

See [ROADMAP.md](ROADMAP.md).

## Contributing

Issues and pull requests are welcome; see [CONTRIBUTING.md](CONTRIBUTING.md). Every pull request is built and tested on Windows, macOS and Linux.

## License

Licensed under either of

- Apache License, Version 2.0 ([LICENSE-APACHE](LICENSE-APACHE) or <https://www.apache.org/licenses/LICENSE-2.0>)
- MIT license ([LICENSE-MIT](LICENSE-MIT) or <https://opensource.org/licenses/MIT>)

at your option.

Unless you explicitly state otherwise, any contribution intentionally submitted for inclusion in the work by you, as defined in the Apache-2.0 license, shall be dual licensed as above, without any additional terms or conditions.
