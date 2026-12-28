# CLAUDE.md

This file provides guidance to Claude Code (claude.ai/code) when working with code in this repository.

uredo is a free (GPL-3.0-or-later) graphical Git client in Rust, inspired by SourceTree. Single binary crate, egui UI.

## Commands

```sh
cargo run -- /path/to/repo                  # open a repository directly (no arg = welcome screen)
cargo test                                   # all tests
cargo test first_parent_chain_stays_in_its_lane   # a single test, by name substring
cargo fmt --check                            # CI checks
cargo clippy --all-targets -- -D warnings    # CI treats any warning as an error
cargo deny check licenses                    # dependency license allow-list (deny.toml)
```

`git::cli::tests::write_operations_round_trip` runs the real `git` binary in a temp repo; it needs `git` installed and a global `user.name`/`user.email` (CI sets them).

## Architecture

**Read / write split — keep it for every new feature.**
- `src/git/repo.rs` reads through libgit2 (`git2`): `Repo::snapshot()` loads everything the UI shows (branches, tags, stashes, remotes, up to `LOG_LIMIT` commits, working-copy status) in one go. Diffs are rendered into `FileDiff` lines.
- `src/git/cli.rs` performs **all** mutations by spawning the `git` binary, so hooks, signing, LFS and credential helpers work. An `Op` maps to one or more git invocations (`Op::commands`); a single `Worker` thread runs them sequentially with `GIT_TERMINAL_PROMPT=0`, `GIT_EDITOR=true` and no stdin (except commit/tag messages fed through stdin). Never mutate a repository through git2.

**Frame flow (`src/app.rs`).** UI code never mutates app state directly: views in `src/ui/` push `Action`s into a `Vec`, and `UredoApp::apply` executes them at the end of the frame. `Action::Git(op)` goes to the worker; each `OpResult` is matched back to its `RepoTab` by `workdir`, which then calls `RepoTab::refresh()`. Failures open `Dialog::Error` with git's output. Clone/Init carry `open_after` to open the new repo when done.

**Background refresh.** Each `RepoTab` has a `Loader` thread (`src/loader.rs`) with its own `Repo`: `refresh()` only requests a snapshot and its graph, and `RepoTab::update` swaps them in a few frames later. Anything that needs the new state after an operation must therefore wait for `update` (see `list_tags`). `RepoTab.loaded` is false, and `snap` empty, until the first load is over. `RepoWatcher` (`src/git/watch.rs`) reports file changes; `UredoApp::poll_tabs` refreshes the active tab only, and never while a menu is open or an operation runs. On Linux each non-ignored directory is watched separately; macOS and Windows watch the whole tree and filter events. Since the snapshot may lag behind, use `Repo::tip` before deciding that a branch can be deleted.

**Views.** `RepoTab.view` switches between `ui::status` (working copy + commit box) and `ui::history` (commit table + details). Views nest `egui::Panel`s inside the central panel; side/bottom panels must be shown before the remaining content. `ui::dialogs::Dialog` is an enum of modal dialogs; `show` returns `false` when it should close. Destructive ops go through `Dialog::confirm`.

**Partial staging (`src/git/patch.rs`, `src/ui/diff.rs`).** `patch::build` turns the selected lines of a `FileDiff` into a patch for `Op::ApplyPatch` (`git apply`). It works on `DiffLine::raw`, never on the displayed `text`. The unselected lines are handled differently when the patch is applied in reverse (unstage, discard): always pass `PatchTarget::reverse()`. `FileDiff::patch` is `None` when parts of a file must not be staged: conflicts, submodules, files with a `filter` attribute (the diff shows their raw content, e.g. git-crypt secrets).

**Branch flow (`src/git/flow.rs`, `src/git/forge.rs`, `src/ui/flow.rs`).** Settings live in the repository configuration (`gitflow.*`, `uredo.*`) and are part of the `Snapshot`. The specs in `flow.rs` build the git commands of each way to finish a branch (local merge, pull request, clean-up) as pure, unit-tested functions. They delete with `-D`, so callers must have merged the branch or checked `Repo::contains_changes`, which also recognizes squash merges.

**Commit graph (`src/graph.rs`).** Pure function `layout(&[CommitInfo]) -> Vec<GraphRow>` over topologically sorted commits. Lanes never move sideways; a merge whose first parent is awaited by a lane further right pulls it left so first-parent chains stay straight. Unit tested — add a test for any change.

**Tabs (`src/tabs.rs`, `src/ui/tabs.rs`).** `UredoApp::tabs` is in no particular order; `TabBar` holds the displayed order and the folders, keyed by `workdir`. Open and close tabs through `try_open_repo` / `close_tab`, which keep both in sync; any other change is a pure, unit-tested `TabsOp`.

**Persistence.** eframe stores `Persisted` (recent repos, open tabs, tab order and folders, active tab) under key `"uredo"` in `~/.local/share/uredo/app.ron`, alongside egui's own UI state.

## Library version gotchas

- **egui/eframe 0.38**: `eframe::App::ui(&mut self, ui: &mut egui::Ui, …)` (not `update`), unified `egui::Panel::left/right/top/bottom(..).show(ui, ..)`, `CentralPanel::default_margins()`, `egui::Modal`. `Id::new` is deprecated (`Id::unique` / `IdSalt`). Check the sources in `~/.cargo/registry` rather than relying on older egui APIs.
- **git2 0.22** (default features off, no OpenSSL): string getters return `Result<&str>`, or `Result<Option<&str>>` when the value may be missing; prefer the `*_bytes()` variants with lossy UTF-8 conversion. Statuses and working-copy diffs rewrite stale index entries by default: always set `update_index(false)`, reads must not touch the repository.

## Conventions

- Repository content is in English: code, comments, README, CHANGELOG, `CLAUDE.md`, workflows, commit messages and pull requests. Only the French UI strings in `locales/fr.yml` are in French.
- **UI strings are never hard-coded**: use `rust_i18n::t!("section.key", arg = value)` and add the key to **both** `locales/en.yml` and `locales/fr.yml` (`%{arg}` placeholders). Icons and pure formatting stay in code (`format!("✏ {}", t!(…))`). Tests in `src/i18n.rs` check that both files have the same keys and that every `t!` key used in `src/` exists. `i18n!` is invoked in `main.rs` (crate root), and `Language` (`System`/`English`/`French`, resolved with `sys-locale`) is persisted in `Persisted`.
- Every new dependency must pass `cargo deny check licenses`; `epaint_default_fonts` has a scoped font-license exception in `deny.toml`.
- Record user-visible changes under `## [Unreleased]` in `CHANGELOG.md`.
- A local `PLAN.md` (git-ignored, not in the repository) may hold the maintainer's roadmap, in French, with checkboxes: when it exists, tick items as they are completed.

## Git workflow

- `main` is protected: no direct push. Every change goes through a `<type>/<short-topic>` branch and a pull request, merged with **squash only**; the squashed commit takes the PR title and description.
- PR titles and commits follow [Conventional Commits](https://www.conventionalcommits.org/): `<type>(<scope>)!: <description>`, types `feat`, `fix`, `perf`, `refactor`, `style`, `test`, `docs`, `build`, `ci`, `chore`, `revert`; description in English, imperative, lowercase, no final period, 72 characters max for the whole line. The `pr-title` job of `ci.yml` rejects any other title.
- `.github/workflows/ci.yml` runs every PR check (fmt, clippy, tests, `cargo deny check licenses`) and ends with the `CI ok` job, the only required status check. The only other workflow is `release.yml`. The PR title check is the shared `pr-title.yml` workflow of `m0ii0m/.github`: never copy it here.
- Workflows start with `permissions: {}` and grant the minimum per job. Every action and reusable workflow is pinned by full commit SHA followed by `# vX.Y.Z`; Dependabot (`.github/dependabot.yml`, `cargo` and `github-actions`) keeps them up to date.
- **Releases**: in a `chore(release): vX.Y.Z` PR, bump `Cargo.toml` (and `Cargo.lock`) and rename the changelog section to `## [X.Y.Z] - YYYY-MM-DD` with a new empty `## [Unreleased]` above it. Once it is merged, tag the merge commit on `main` with `vX.Y.Z` and push the tag; `release.yml` checks the tag against `Cargo.toml`, builds Linux/Windows/macOS and takes the release notes from that changelog section.

## Checking the UI visually

There is no headless renderer: to see a change, run the app and take a screenshot of its window. Launch it with an isolated config so the real settings are untouched (`XDG_DATA_HOME=/tmp/… ./target/debug/uredo <repo> &`), find its window (class `uredo`) with the desktop's own tools (window list, geometry) and capture that region with a screenshot tool. Stop it with `kill $(pgrep -x uredo)`: `pkill -f uredo` also matches and kills the invoking shell.
