# uredo

A free and open source graphical Git client written in Rust.
Licensed under GPL-3.0-or-later.

## Features

- **History** with a branch graph, labels (local branches, remote branches, tags), commit details and per-file diffs
- **Working copy**: stage / unstage files (one by one or all at once), discard changes, staged and unstaged diffs
- **Commit**: message box, amend the last commit, push right after committing, `Ctrl+Enter`
- **Branches**: create, checkout (double-click), merge, rebase, delete, track remote branches
- **Commits** (right-click): checkout, create a branch or tag here, cherry-pick, revert, reset soft / mixed / hard, copy SHA
- **Remotes**: fetch, pull, push (sets the upstream when needed), force push with `--force-with-lease`
- **Stashes**: create, apply, pop, drop
- Conflicted merge / rebase / cherry-pick: abort or continue from the status bar
- Clone or create a repository, several repositories in tabs, recent repositories
- Automatic refresh when the window regains focus, `F5`, `Ctrl+O`

The user interface is currently in French.

## Architecture

| Module | Role |
|---|---|
| `src/git/repo.rs` | Reads the repository through **libgit2** (`git2`): log, status, branches, diffs |
| `src/git/cli.rs` | Runs write operations with the **`git`** binary on a dedicated thread |
| `src/graph.rs` | Computes the lanes of the commit graph (unit tested) |
| `src/app.rs` | Application state, tabs, actions, persistence |
| `src/ui/` | **egui** views: toolbar, sidebar, history, working copy, diff, dialogs |

Every change to a repository goes through `git` itself, so hooks, GPG/SSH signing, Git LFS,
credential helpers and your `~/.gitconfig` behave exactly as they do on the command line.

## Build and run

Requirements: stable Rust, a C compiler (for libgit2) and `git` in your `PATH`.

```sh
cargo run --release                    # welcome screen
cargo run --release -- ~/path/to/repo  # open a repository directly
cargo test
```

## License

GPL-3.0-or-later, see [LICENSE](LICENSE). Dependency licenses are checked by `cargo-deny` in CI.
