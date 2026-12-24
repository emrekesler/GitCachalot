# Contributing to GitCachalot

Thanks for helping! Bug reports, ideas, translations and code are all welcome.

## Reporting a bug or asking for a feature

Open an [issue](https://github.com/emrekesler/GitCachalot/issues). For a bug, include your operating system, the GitCachalot version (bottom right of the window) and the steps to reproduce it. Leave out tokens, private repository names and anything else you don't want public.

## Making a change

1. For anything bigger than a small fix, open an issue first so we can agree on the approach before you spend time on it.
2. Fork the repository and create a branch from `master`.
3. Build and run it (see [Build from source](README.md#build-from-source) for the requirements):

   ```sh
   cargo run -p gitcachalot
   ```

4. Before opening the pull request, make sure these pass. CI runs the same checks on Windows, macOS and Linux:

   ```sh
   cargo clippy --workspace --all-targets -- -D warnings
   cargo test --workspace
   ```

5. Open a pull request against `master` that says what changed and why. For visible changes, a screenshot helps a lot.

## Guidelines

- Keep a pull request to one topic and as small as it can be.
- Add a test for new logic: parsing, git operations, anything that could break silently. Tests that need a repository create a temporary one (see `crates/git/src/ops.rs`).
- For anything the user sees or clicks, add a UI test in `crates/app/src/ui_tests`. They run the whole app without a window (`cargo test ui_tests`), find buttons by their text and check the result in a temporary repository. GitHub and Bitbucket are played by a local stand-in server, so no account or network is needed. Give whatever you draw by hand, and buttons that show only an icon, a name with `rows::name`; screen readers use it too.
- Reach the settings folder, keychain, browser, file pickers and online services through `system.rs`, never directly: tests replace it, so that they don't touch your own settings or accounts.
- Every text shown in the app goes through `t("…")` or `tf!("…")` in English, with its Turkish translation in `locales/tr.toml`. `cargo test` lists any missing ones. If you don't speak Turkish, leave a note in the pull request and it will be translated.
- Colors come from the active theme (`theme::c()`), never hard-coded, so that both the dark and the light theme work.
- Comments in the existing code are in Turkish; English comments are fine in new code.
- Write commit messages in English, with a short summary line.

## Translations

To add a language, see [Translations](README.md#translations) in the README.

## License

GitCachalot is dual-licensed under [MIT](LICENSE-MIT) or [Apache-2.0](LICENSE-APACHE). Unless you say otherwise, any contribution you submit is licensed under the same terms, without any additional conditions.
