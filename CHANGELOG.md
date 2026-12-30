# Changelog

All notable changes to uredo are documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.1.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [Unreleased]

### Fixed

- Fetch, pull and push no longer hang forever when the system keyring is locked and does not answer:
  after 15 seconds, the passphrase is asked in a window. Saving or forgetting a passphrase then shows
  an error, and opening the settings no longer freezes uredo

## [0.9.0] - 2026-12-28

### Added

- **Tab folders**: drag the repository tabs to reorder them, and group them into folders (right-click
  a tab, or drop it on a folder). Click a folder to collapse it: only the current tab stays visible.
  The order and the folders are kept between sessions
- Repository tabs continue on a new row when the window is too narrow

### Changed

- Long lines of a diff are wrapped instead of scrolling horizontally
- Hunk headers are a little taller, and their text no longer goes under the buttons: hover it to
  read a long one entirely

### Fixed

- The commit history no longer shows through the commit details when they are enlarged a lot
- Shrinking a panel below the width of its contents no longer leaves an empty area next to it
- The commit table always fills the width of the window: the description takes the space left by the
  other columns. Double-click the edge of a column to restore the default widths

## [0.8.0] - 2026-12-27

### Added

- **Partial staging**: stage, unstage or discard a single hunk with the buttons of its header, or
  only some lines: click them in the diff (`Shift` for a range, `Ctrl` to add or remove one). Also
  works on new and deleted files

### Fixed

- "No newline at end of file" no longer overlaps the neighboring lines of a diff

## [0.7.0] - 2026-12-26

### Added

- **Automatic refresh**: changes made outside uredo (editor, terminal, other tools) show up right
  away. Ignored folders such as `target/` are not watched

### Changed

- Repositories are read in the background: the window no longer freezes while opening or refreshing
  a large one. The previous state stays visible meanwhile, with an indicator in the status bar

### Fixed

- Deleting or cleaning up a branch checks its current commits, even if it moved since the last
  refresh
- Fetch, pull and push no longer fail with `ssh_askpass: exec(… (deleted))` when uredo was updated
  while it was running

## [0.6.0] - 2026-12-24

### Added

- **Branch flow**: the Flow button and the Repository menu start a feature, fix, hotfix or release
  branch with its prefix, from the right branch
- **Finish a branch**: create a pull request (pushes the branch and opens the page of GitHub,
  GitLab, Gitea / Forgejo or Bitbucket), or merge it locally with optional update, tag, push and
  deletion. Releases and hotfixes are merged into both the main and development branches
- Once a pull request is merged, even squashed, finishing the branch again cleans it up: switch to
  the base branch, update it, delete the branch locally and on the server
- Branch flow settings per repository, compatible with git-flow and SourceTree (`gitflow.*`)

### Changed

- Local and remote branches are grouped into folders (`feature/`, `fix/`…), with a menu to create
  a branch in a folder

## [0.5.0] - 2026-12-23

### Added

- **Tags**: push a tag from its right-click menu (sidebar and history labels) or right after
  creating it, push all tags and create a tag on the current commit from the TAGS section menu,
  and delete a tag on the remote along with the local one
- Tags not pushed yet are shown in italics with an arrow; this is checked after each fetch or push
- **Remote branches**: delete a branch on the server from its right-click menu, or its upstream
  when deleting a local branch

### Fixed

- Branches of a remote whose name contains a slash are listed under that remote

## [0.4.0] - 2026-12-10

### Added

- **Push dialog**: the Push button now shows every local branch with a checkbox, the remote to
  push to, the remote branch name (editable, defaults to the upstream), whether to track it, and
  its state (commits ahead, new branch, or a warning when the push will be rejected). Options to
  push all tags and to force with `--force-with-lease`

### Changed

- Pushing no longer assumes `origin`: "Push immediately" after a commit and force push go to the
  current branch's upstream remote (else `origin`, else the first remote)
- The status bar says what is being pushed and where (`main → origin/main`)

## [0.3.1] - 2026-12-09

### Fixed

- The window no longer stops responding while a file or folder picker is open (opening or
  creating a repository, clone destination, SSH key)

## [0.3.0] - 2026-12-09

### Added

- **File > Settings…** with an SSH section: pick the private key to use, save its passphrase in
  the system keyring, forget it, and test the connection to the current repository's remote
- Passphrases, passwords and unknown host keys asked by ssh or git are shown in a small window,
  with an option to remember the key passphrase in the system keyring

### Fixed

- Fetch, pull and push no longer hang forever when an SSH key needs a passphrase and no agent
  holds it: git runs without a terminal, so a missing answer fails right away with git's message

## [0.2.0] - 2026-12-08

### Added

- English user interface, now the default; French is used when the system language is French
- **View > Language** menu to pick the interface language, remembered between sessions

### Changed

- Commit dates are formatted according to the interface language (`YYYY-MM-DD` in English)

## [0.1.1] - 2026-12-08

### Changed

- CI and release workflows use GitHub Actions that run on Node.js 24

## [0.1.0] - 2026-12-08

### Added

- History view with a branch graph, branch / remote / tag labels, commit details and per-file diffs
- Working copy view: stage and unstage files, discard changes, staged and unstaged diffs
- Commit box with amend, push after commit and `Ctrl+Enter`
- Branches: create, checkout, merge, rebase, delete, track remote branches
- Commit actions: checkout, branch or tag here, cherry-pick, revert, reset soft / mixed / hard
- Fetch, pull, push (with upstream creation) and force push with lease
- Stashes: create, apply, pop, drop
- Abort or continue a conflicted merge, rebase, cherry-pick or revert
- Clone and create repositories, repository tabs, recent repositories
- Version shown on the welcome screen and in Help > About
