# Changelog

All notable changes to uredo are documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.1.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [Unreleased]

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
