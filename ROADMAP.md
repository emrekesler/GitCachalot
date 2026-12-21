# Roadmap

## Done

- Commit graph with virtualized rendering, avatars, branch and tag labels
- Staging, commits, amend, stash, push / force push, pull with autostash
- Merge, rebase, interactive rebase (pick, reword, edit, squash, fixup, drop)
- Merge conflict resolution view
- Partial staging by hunk or line, discard with confirmation
- Drag and drop branches to merge or rebase
- Undo / redo based on ref snapshots
- Diff viewer: syntax highlighting, split / inline, file view, blame, file history
- Profiles with separate identities, SSH keys and GitHub accounts
- GitHub and Bitbucket Cloud pull requests: list, badges, create
- Start page with recent repositories and workspaces
- File watching for live updates
- Settings screen, persistent UI state and window geometry
- Translations (English, Turkish)
- Installers for Windows, macOS and Linux built by GitHub Actions
- Signed automatic updates on Windows and macOS (Linux: update notification)

## Next

- [ ] Large repositories: incremental graph and reading through `gix` (11k commits load in ~250 ms, 87k in ~730 ms today)
- [ ] Verify the Linux UI on a desktop and the macOS build on a Mac
- [ ] AppImage package (would also enable automatic updates on Linux)
- [ ] Code signing: Windows via SignPath Foundation (free for OSI-licensed projects) or an OV certificate; macOS notarization (Apple Developer Program)
- [ ] Visual polish pass
