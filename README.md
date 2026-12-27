# uredo

A free and open source graphical Git client written in Rust.
Licensed under GPL-3.0-or-later.

## Features

- **History** with a branch graph, labels (local branches, remote branches, tags), commit details and per-file diffs
- **Working copy**: stage / unstage files (one by one or all at once), discard changes, staged and unstaged diffs
- **Partial staging**: stage, unstage or discard a hunk, or only the lines you click in the diff
- **Commit**: message box, amend the last commit, push right after committing, `Ctrl+Enter`
- **Branches**: create, checkout (double-click), merge, rebase, delete, track remote branches
- **Branch flow**: start feature / fix / hotfix / release branches, finish them with a pull request
  (GitHub, GitLab, Gitea / Forgejo, Bitbucket) or a local merge, then clean up; `gitflow.*` settings
- **Tags**: create, push, push all, delete locally and on the remote; tags not pushed yet stand out
- **Commits** (right-click): checkout, create a branch or tag here, cherry-pick, revert, reset soft / mixed / hard, copy SHA
- **Remotes**: fetch, pull, push dialog (choose branches, remote and remote branch names, tracking,
  tags), force push with `--force-with-lease`, delete remote branches
- **Stashes**: create, apply, pop, drop
- Conflicted merge / rebase / cherry-pick: abort or continue from the status bar
- Clone or create a repository, recent repositories
- Several repositories in tabs: drag them to reorder them, group them into collapsible folders
- Automatic refresh when files, branches or tags change, and when the window regains focus; `F5`, `Ctrl+O`
- Repositories are read in the background: large ones do not freeze the window
- English and French interface: follows the system language, or pick one in **View > Language**
- **SSH**: passphrases, passwords and unknown host keys are asked in a small window (git never
  waits on a terminal); choose a private key in **File > Settings…** and remember its passphrase
  in the system keyring (Secret Service, macOS Keychain, Windows Credential Manager)

## Architecture

| Module | Role |
|---|---|
| `src/git/repo.rs` | Reads the repository through **libgit2** (`git2`): log, status, branches, diffs |
| `src/git/cli.rs` | Runs write operations with the **`git`** binary on a dedicated thread |
| `src/git/patch.rs` | Builds the patches that stage, unstage or discard hunks and lines |
| `src/git/flow.rs`, `src/git/forge.rs` | Branch flow (prefixes, bases, finishing a branch) and pull request URLs |
| `src/loader.rs`, `src/git/watch.rs` | Background loading of a repository, and detection of its changes |
| `src/graph.rs` | Computes the lanes of the commit graph (unit tested) |
| `src/tabs.rs` | Order and folders of the repository tabs (unit tested) |
| `src/app.rs` | Application state, tabs, actions, persistence |
| `src/ui/` | **egui** views: toolbar, sidebar, history, working copy, diff, dialogs |
| `src/i18n.rs`, `locales/` | Interface language; one YAML file of translations per language (`rust-i18n`) |
| `src/ssh.rs`, `src/askpass.rs` | SSH key setting and keyring; `uredo` doubles as the askpass helper of ssh and git |

Every change to a repository goes through `git` itself, so hooks, GPG/SSH signing, Git LFS,
credential helpers and your `~/.gitconfig` behave exactly as they do on the command line.

## Build and run

Requirements: stable Rust, a C compiler (for libgit2) and `git` in your `PATH`.

```sh
cargo run --release                    # welcome screen
cargo run --release -- ~/path/to/repo  # open a repository directly
cargo test
```

## Download

Prebuilt binaries for Linux, Windows and macOS are attached to each
[GitHub release](https://github.com/m0ii0m/uredo/releases). `git` must be installed.

- **Linux**: built on the latest Ubuntu, so it needs a recent glibc.
- **macOS**: the binary is not signed. Remove the quarantine flag before the first run:
  `xattr -d com.apple.quarantine ./uredo`

## Releasing

uredo follows [Semantic Versioning](https://semver.org/). `main` only changes through pull
requests, so a release takes two steps. To publish version `X.Y.Z`:

1. On a `chore/release-vX.Y.Z` branch, set `version = "X.Y.Z"` in `Cargo.toml` and run
   `cargo build` so that `Cargo.lock` is updated. In `CHANGELOG.md`, rename `## [Unreleased]` to
   `## [X.Y.Z] - YYYY-MM-DD` and add a new empty `## [Unreleased]` section above it.
2. Open a pull request titled `chore(release): vX.Y.Z` and squash-merge it once CI passes.
3. Tag the merge commit and push the tag:
   ```sh
   git switch main && git pull
   git tag vX.Y.Z
   git push origin vX.Y.Z
   ```

The `Release` workflow then checks that the tag matches `Cargo.toml`, builds the binaries for every
platform and publishes a GitHub release whose notes come from the changelog. Tags containing a `-`
(such as `v0.2.0-beta.1`) are published as pre-releases.

## License

GPL-3.0-or-later, see [LICENSE](LICENSE). Dependency licenses are checked by `cargo-deny` in CI.
