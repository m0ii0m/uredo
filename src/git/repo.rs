//! Read-only access to a repository through libgit2.
//!
//! Everything that *modifies* the repository goes through the `git` binary
//! (see [`super::cli`]) so that hooks, filters (LFS), signing and credential
//! helpers behave exactly like on the command line.

use std::collections::HashMap;
use std::ops::Range;
use std::path::{Path, PathBuf};

use anyhow::{Context as _, Result};
use git2::{
    AttrCheckFlags, AttrValue, BranchType, Delta, Diff, DiffDelta, DiffFindOptions, DiffOptions,
    FileMode, Oid, Repository, RepositoryState, Sort, Status, StatusOptions,
};
use rust_i18n::t;

use super::flow::{FlowConfig, base_key};

/// Maximum number of commits loaded in the history view.
pub const LOG_LIMIT: usize = 5_000;
/// Diffs larger than this many lines are truncated.
const DIFF_LINE_LIMIT: usize = 10_000;

pub struct Repo {
    inner: Repository,
    workdir: PathBuf,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RefKind {
    Head,
    LocalBranch,
    RemoteBranch,
    Tag,
}

#[derive(Clone, Debug)]
pub struct RefLabel {
    pub name: String,
    pub kind: RefKind,
    /// True for the branch HEAD currently points to.
    pub is_current: bool,
}

#[derive(Clone, Debug)]
pub struct CommitInfo {
    pub id: Oid,
    pub parents: Vec<Oid>,
    pub summary: String,
    pub message: String,
    pub author: String,
    pub email: String,
    pub time: i64,
    pub refs: Vec<RefLabel>,
}

impl CommitInfo {
    pub fn short_id(&self) -> String {
        self.id.to_string()[..8].to_owned()
    }
}

#[derive(Clone, Debug)]
pub struct BranchInfo {
    pub name: String,
    pub is_head: bool,
    pub upstream: Option<String>,
    /// Remote and branch name (without `refs/heads/`) of the upstream, read
    /// from `branch.<name>.remote` / `.merge`. Local branches only.
    pub upstream_ref: Option<(String, String)>,
    pub ahead: usize,
    pub behind: usize,
    pub target: Option<Oid>,
    /// Branch it was started from, if recorded. Local branches only.
    pub base: Option<String>,
}

#[derive(Clone, Debug, Default)]
pub struct StashInfo {
    pub index: usize,
    pub message: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FileState {
    Added,
    Modified,
    Deleted,
    Renamed,
    Typechange,
    Untracked,
    Conflicted,
}

impl FileState {
    pub fn letter(self) -> &'static str {
        match self {
            FileState::Added => "A",
            FileState::Modified => "M",
            FileState::Deleted => "D",
            FileState::Renamed => "R",
            FileState::Typechange => "T",
            FileState::Untracked => "?",
            FileState::Conflicted => "!",
        }
    }

    fn from_delta(d: Delta) -> Self {
        match d {
            Delta::Added | Delta::Copied => FileState::Added,
            Delta::Deleted => FileState::Deleted,
            Delta::Renamed => FileState::Renamed,
            Delta::Typechange => FileState::Typechange,
            Delta::Untracked => FileState::Untracked,
            Delta::Conflicted => FileState::Conflicted,
            _ => FileState::Modified,
        }
    }
}

#[derive(Clone, Debug)]
pub struct FileEntry {
    pub path: String,
    pub old_path: Option<String>,
    pub state: FileState,
}

#[derive(Clone, Debug, Default)]
pub struct WorkdirStatus {
    pub staged: Vec<FileEntry>,
    pub unstaged: Vec<FileEntry>,
}

impl WorkdirStatus {
    pub fn is_clean(&self) -> bool {
        self.staged.is_empty() && self.unstaged.is_empty()
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LineKind {
    Hunk,
    Context,
    Added,
    Removed,
    Info,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DiffLine {
    pub kind: LineKind,
    pub old_no: Option<u32>,
    pub new_no: Option<u32>,
    /// What is displayed: lossy, without tabs nor end of line.
    pub text: String,
    /// The exact bytes of the line, with its end of line if it has one. Only
    /// filled when [`FileDiff::patch`] is.
    pub raw: Vec<u8>,
}

/// Position of a hunk, in the files and in [`FileDiff::lines`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Hunk {
    pub old_start: u32,
    pub new_start: u32,
    /// Its lines, without the header just before them.
    pub lines: Range<usize>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PatchKind {
    Modified,
    /// The file does not exist on the old side; mode of the new one.
    Added(u32),
    /// The file does not exist on the new side; mode of the old one.
    Deleted(u32),
}

/// What it takes to turn a part of a diff into a patch (see [`super::patch`]).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PatchInfo {
    pub path: String,
    pub kind: PatchKind,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct FileDiff {
    pub lines: Vec<DiffLine>,
    pub hunks: Vec<Hunk>,
    pub binary: bool,
    /// The last hunk is incomplete, and others may be missing.
    pub truncated: bool,
    /// `None` if hunks and lines cannot be staged separately.
    pub patch: Option<PatchInfo>,
}

/// A multi-step operation left in progress (usually because of conflicts).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Ongoing {
    Merge,
    Rebase,
    CherryPick,
    Revert,
    Other,
}

impl Ongoing {
    fn from_state(state: RepositoryState) -> Option<Self> {
        use RepositoryState as S;
        Some(match state {
            S::Clean => return None,
            S::Merge => Ongoing::Merge,
            S::Rebase | S::RebaseInteractive | S::RebaseMerge => Ongoing::Rebase,
            S::CherryPick | S::CherryPickSequence => Ongoing::CherryPick,
            S::Revert | S::RevertSequence => Ongoing::Revert,
            _ => Ongoing::Other,
        })
    }

    pub fn label(self) -> String {
        match self {
            Ongoing::Merge => t!("ongoing.merge"),
            Ongoing::Rebase => t!("ongoing.rebase"),
            Ongoing::CherryPick => t!("ongoing.cherry_pick"),
            Ongoing::Revert => t!("ongoing.revert"),
            Ongoing::Other => t!("ongoing.other"),
        }
        .into_owned()
    }

    /// The git sub-command able to `--abort` / `--continue` this operation.
    pub fn command(self) -> Option<&'static str> {
        match self {
            Ongoing::Merge => Some("merge"),
            Ongoing::Rebase => Some("rebase"),
            Ongoing::CherryPick => Some("cherry-pick"),
            Ongoing::Revert => Some("revert"),
            Ongoing::Other => None,
        }
    }
}

/// Everything about a repository the UI needs, loaded in one go.
#[derive(Default)]
pub struct Snapshot {
    pub head: Option<String>,
    pub head_oid: Option<Oid>,
    pub ongoing: Option<Ongoing>,
    /// Prepared commit message (MERGE_MSG), e.g. after a conflicted merge.
    pub pending_message: Option<String>,
    pub local_branches: Vec<BranchInfo>,
    pub remote_branches: Vec<BranchInfo>,
    pub tags: Vec<(String, Oid)>,
    pub stashes: Vec<StashInfo>,
    pub remotes: Vec<String>,
    /// URL of each remote.
    pub remote_urls: HashMap<String, String>,
    pub flow: FlowConfig,
    pub commits: Vec<CommitInfo>,
    pub status: WorkdirStatus,
}

impl Repo {
    pub fn open(path: &Path) -> Result<Self> {
        let inner = Repository::discover(path)
            .with_context(|| t!("error.not_a_repo", path = path.display()))?;
        let workdir = inner
            .workdir()
            .with_context(|| t!("error.bare_repo"))?
            .to_path_buf();
        Ok(Self { inner, workdir })
    }

    pub fn workdir(&self) -> &Path {
        &self.workdir
    }

    pub fn name(&self) -> String {
        self.workdir
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| self.workdir.display().to_string())
    }

    pub fn snapshot(&mut self) -> Result<Snapshot> {
        let (head, head_oid) = self.head();
        let local_branches = self.branches(BranchType::Local)?;
        let remote_branches = self.branches(BranchType::Remote)?;
        let tags = self.tags()?;
        let stashes = self.stashes()?;
        let remotes: Vec<String> = self
            .inner
            .remotes()?
            .iter()
            .filter_map(|r| r.ok().flatten().map(str::to_owned))
            .collect();
        let remote_urls = remotes
            .iter()
            .filter_map(|name| {
                let remote = self.inner.find_remote(name).ok()?;
                Some((name.clone(), lossy(remote.url_bytes())))
            })
            .collect();
        let config = self.inner.config()?.snapshot()?;
        let names: Vec<&str> = local_branches.iter().map(|b| b.name.as_str()).collect();
        let flow = FlowConfig::load(|key| config.get_string(key).ok(), &names);
        let refs = self.ref_labels(&head, &local_branches, &remote_branches, &tags);
        let commits = self.log(&refs, LOG_LIMIT)?;
        let status = self.status()?;
        Ok(Snapshot {
            head,
            head_oid,
            ongoing: Ongoing::from_state(self.inner.state()),
            pending_message: self.inner.message().ok(),
            local_branches,
            remote_branches,
            tags,
            stashes,
            remotes,
            remote_urls,
            flow,
            commits,
            status,
        })
    }

    /// Short name of the current branch (or `None` when detached / unborn) and its target.
    fn head(&self) -> (Option<String>, Option<Oid>) {
        match self.inner.head() {
            Ok(h) => {
                let name = h
                    .is_branch()
                    .then(|| h.shorthand().unwrap_or("").to_owned());
                (name, h.target())
            }
            Err(_) => {
                // Unborn branch: read the symbolic target of HEAD.
                let name = self
                    .inner
                    .find_reference("HEAD")
                    .ok()
                    .and_then(|r| r.symbolic_target().ok().flatten().map(str::to_owned))
                    .map(|t| t.trim_start_matches("refs/heads/").to_owned());
                (name, None)
            }
        }
    }

    fn branches(&self, kind: BranchType) -> Result<Vec<BranchInfo>> {
        let mut out = Vec::new();
        let config = self.inner.config()?.snapshot()?;
        for b in self.inner.branches(Some(kind))? {
            let (branch, _) = b?;
            let Some(name) = branch.name()?.map(str::to_owned) else {
                continue;
            };
            if kind == BranchType::Remote && name.ends_with("/HEAD") {
                continue;
            }
            let target = branch.get().target();
            let upstream = branch.upstream().ok();
            let (mut ahead, mut behind) = (0, 0);
            if let (Some(local), Some(up)) =
                (target, upstream.as_ref().and_then(|u| u.get().target()))
                && let Ok((a, b)) = self.inner.graph_ahead_behind(local, up)
            {
                (ahead, behind) = (a, b);
            }
            let upstream_ref = if kind == BranchType::Local {
                self.upstream_ref(&format!("refs/heads/{name}"))
            } else {
                None
            };
            let base = (kind == BranchType::Local)
                .then(|| config.get_string(&base_key(&name)).ok())
                .flatten();
            out.push(BranchInfo {
                base,
                is_head: branch.is_head(),
                upstream_ref,
                upstream: upstream.and_then(|u| u.name().ok().flatten().map(str::to_owned)),
                name,
                ahead,
                behind,
                target,
            });
        }
        out.sort_by_key(|a| a.name.to_lowercase());
        Ok(out)
    }

    /// `(remote, branch)` configured as the upstream of a local branch.
    fn upstream_ref(&self, refname: &str) -> Option<(String, String)> {
        let remote = self.inner.branch_upstream_remote(refname).ok()?;
        let merge = self.inner.branch_upstream_merge(refname).ok()?;
        let remote = lossy(&remote);
        let merge = lossy(&merge);
        let branch = merge.strip_prefix("refs/heads/")?;
        // "." means a local upstream, not a remote one.
        (remote != ".").then(|| (remote, branch.to_owned()))
    }

    /// Commits of `local` missing from `<remote>/<branch>` and the other way
    /// round, from the remote-tracking branch. `None` when the remote branch
    /// is not known locally (i.e. it would be created by a push).
    pub fn compare_with_remote(
        &self,
        local: Oid,
        remote: &str,
        branch: &str,
    ) -> Option<(usize, usize)> {
        let theirs = self
            .inner
            .refname_to_id(&format!("refs/remotes/{remote}/{branch}"))
            .ok()?;
        self.inner.graph_ahead_behind(local, theirs).ok()
    }

    /// Commit a reference points to right now. The snapshot may be older: do
    /// not rely on it to decide whether a branch can be deleted.
    pub fn tip(&self, refname: &str) -> Option<Oid> {
        self.inner.refname_to_id(refname).ok()
    }

    /// Whether HEAD contains every commit of a local branch and of its
    /// upstream, i.e. deleting both loses nothing.
    pub fn merged_into_head(&self, branch: &BranchInfo) -> bool {
        let Some(head) = self.head().1 else {
            return false;
        };
        let upstream = branch
            .upstream
            .as_ref()
            .and_then(|name| self.tip(&format!("refs/remotes/{name}")));
        self.tip(&format!("refs/heads/{}", branch.name))
            .or(branch.target)
            .into_iter()
            .chain(upstream)
            .all(|tip| tip == head || self.inner.graph_descendant_of(head, tip).unwrap_or(false))
    }

    /// Whether `base` already has all the changes of `tip`: merging it would
    /// change nothing. Unlike the history, this also recognizes squash and
    /// rebase merges. The merge is computed in memory only.
    pub fn contains_changes(&self, base: Oid, tip: Oid) -> bool {
        if base == tip || self.inner.graph_descendant_of(base, tip).unwrap_or(false) {
            return true;
        }
        let unchanged = || -> Result<bool, git2::Error> {
            let base = self.inner.find_commit(base)?;
            let tip = self.inner.find_commit(tip)?;
            let merged = self.inner.merge_commits(&base, &tip, None)?;
            if merged.has_conflicts() {
                return Ok(false);
            }
            let tree = base.tree()?;
            let diff = self
                .inner
                .diff_tree_to_index(Some(&tree), Some(&merged), None)?;
            Ok(diff.deltas().len() == 0)
        };
        unchanged().unwrap_or(false)
    }

    fn tags(&self) -> Result<Vec<(String, Oid)>> {
        let mut out = Vec::new();
        for name in self
            .inner
            .tag_names(None)?
            .iter()
            .filter_map(|r| r.ok().flatten())
        {
            if let Ok(r) = self.inner.find_reference(&format!("refs/tags/{name}"))
                && let Ok(c) = r.peel_to_commit()
            {
                out.push((name.to_owned(), c.id()));
            }
        }
        out.sort_by(|a, b| a.0.cmp(&b.0));
        Ok(out)
    }

    fn stashes(&mut self) -> Result<Vec<StashInfo>> {
        let mut out = Vec::new();
        self.inner.stash_foreach(|index, message, _| {
            out.push(StashInfo {
                index,
                message: message.to_owned(),
            });
            true
        })?;
        Ok(out)
    }

    fn ref_labels(
        &self,
        head: &Option<String>,
        local: &[BranchInfo],
        remote: &[BranchInfo],
        tags: &[(String, Oid)],
    ) -> HashMap<Oid, Vec<RefLabel>> {
        let mut map: HashMap<Oid, Vec<RefLabel>> = HashMap::new();
        if head.is_none()
            && let Ok(Some(oid)) = self.inner.head().map(|h| h.target())
        {
            map.entry(oid).or_default().push(RefLabel {
                name: "HEAD".into(),
                kind: RefKind::Head,
                is_current: true,
            });
        }
        for (list, kind) in [
            (local, RefKind::LocalBranch),
            (remote, RefKind::RemoteBranch),
        ] {
            for b in list {
                if let Some(t) = b.target {
                    map.entry(t).or_default().push(RefLabel {
                        name: b.name.clone(),
                        kind: kind.clone(),
                        is_current: b.is_head,
                    });
                }
            }
        }
        for (name, oid) in tags {
            map.entry(*oid).or_default().push(RefLabel {
                name: name.clone(),
                kind: RefKind::Tag,
                is_current: false,
            });
        }
        map
    }

    fn log(&self, refs: &HashMap<Oid, Vec<RefLabel>>, limit: usize) -> Result<Vec<CommitInfo>> {
        let mut walk = self.inner.revwalk()?;
        walk.set_sorting(Sort::TOPOLOGICAL | Sort::TIME)?;
        // HEAD may be unborn: ignore the error.
        let _ = walk.push_head();
        for oid in refs.keys() {
            let _ = walk.push(*oid);
        }
        let mut out = Vec::new();
        for oid in walk.take(limit) {
            let oid = oid?;
            let c = self.inner.find_commit(oid)?;
            let author = c.author();
            out.push(CommitInfo {
                id: oid,
                parents: c.parent_ids().collect(),
                summary: lossy(c.summary_bytes().unwrap_or_default()),
                message: lossy(c.message_bytes()),
                author: lossy(author.name_bytes()),
                email: lossy(author.email_bytes()),
                time: c.time().seconds(),
                refs: refs.get(&oid).cloned().unwrap_or_default(),
            });
        }
        Ok(out)
    }

    pub fn status(&self) -> Result<WorkdirStatus> {
        let mut opts = StatusOptions::new();
        opts.include_untracked(true)
            .recurse_untracked_dirs(true)
            .renames_head_to_index(true)
            .include_ignored(false);
        let mut st = WorkdirStatus::default();
        for e in self.inner.statuses(Some(&mut opts))?.iter() {
            let s = e.status();
            let path = e.path().unwrap_or("").to_owned();
            if s.contains(Status::CONFLICTED) {
                st.unstaged.push(FileEntry {
                    path,
                    old_path: None,
                    state: FileState::Conflicted,
                });
                continue;
            }
            let index_state = if s.contains(Status::INDEX_NEW) {
                Some(FileState::Added)
            } else if s.contains(Status::INDEX_MODIFIED) {
                Some(FileState::Modified)
            } else if s.contains(Status::INDEX_DELETED) {
                Some(FileState::Deleted)
            } else if s.contains(Status::INDEX_RENAMED) {
                Some(FileState::Renamed)
            } else if s.contains(Status::INDEX_TYPECHANGE) {
                Some(FileState::Typechange)
            } else {
                None
            };
            if let Some(state) = index_state {
                let old_path = e
                    .head_to_index()
                    .and_then(|d| {
                        d.old_file()
                            .path()
                            .map(|p| p.to_string_lossy().into_owned())
                    })
                    .filter(|p| *p != path);
                st.staged.push(FileEntry {
                    path: path.clone(),
                    old_path,
                    state,
                });
            }
            let wt_state = if s.contains(Status::WT_NEW) {
                Some(FileState::Untracked)
            } else if s.contains(Status::WT_MODIFIED) {
                Some(FileState::Modified)
            } else if s.contains(Status::WT_DELETED) {
                Some(FileState::Deleted)
            } else if s.contains(Status::WT_RENAMED) {
                Some(FileState::Renamed)
            } else if s.contains(Status::WT_TYPECHANGE) {
                Some(FileState::Typechange)
            } else {
                None
            };
            if let Some(state) = wt_state {
                st.unstaged.push(FileEntry {
                    path,
                    old_path: None,
                    state,
                });
            }
        }
        Ok(st)
    }

    /// Diff of a single working-copy file, either staged (HEAD → index) or
    /// unstaged (index → working tree).
    pub fn workdir_diff(&self, path: &str, staged: bool) -> Result<FileDiff> {
        let mut opts = DiffOptions::new();
        opts.pathspec(path)
            .disable_pathspec_match(true)
            .include_untracked(true)
            .recurse_untracked_dirs(true)
            .show_untracked_content(true);
        let diff = if staged {
            let head_tree = self.inner.head().ok().and_then(|h| h.peel_to_tree().ok());
            self.inner
                .diff_tree_to_index(head_tree.as_ref(), None, Some(&mut opts))?
        } else {
            self.inner.diff_index_to_workdir(None, Some(&mut opts))?
        };
        // A file replaced by a link (or the opposite) has two deltas.
        let patch = match diff.get_delta(0) {
            Some(delta) if diff.deltas().len() == 1 && (staged || !self.is_filtered(path)) => {
                patch_kind(&delta).map(|kind| PatchInfo {
                    path: path.to_owned(),
                    kind,
                })
            }
            _ => None,
        };
        Ok(render_diff(&diff, 0, patch))
    }

    /// Whether git converts the file with something libgit2 does not run
    /// (LFS, git-crypt…). The diff then shows the raw file, which must not be
    /// staged as is.
    fn is_filtered(&self, path: &str) -> bool {
        ["filter", "working-tree-encoding"].iter().any(|name| {
            let value =
                self.inner
                    .get_attr_bytes(Path::new(path), name, AttrCheckFlags::FILE_THEN_INDEX);
            matches!(
                value.map(AttrValue::from_bytes),
                Ok(AttrValue::Bytes(_) | AttrValue::String(_))
            )
        })
    }

    /// Files changed by a commit (compared with its first parent) and their diffs.
    pub fn commit_changes(&self, id: Oid) -> Result<Vec<(FileEntry, FileDiff)>> {
        let commit = self.inner.find_commit(id)?;
        let tree = commit.tree()?;
        let parent_tree = commit.parent(0).ok().and_then(|p| p.tree().ok());
        let mut diff = self
            .inner
            .diff_tree_to_tree(parent_tree.as_ref(), Some(&tree), None)?;
        diff.find_similar(Some(DiffFindOptions::new().renames(true)))?;
        let mut out = Vec::new();
        for (i, delta) in diff.deltas().enumerate() {
            let path = delta
                .new_file()
                .path()
                .or_else(|| delta.old_file().path())
                .map(|p| p.to_string_lossy().into_owned())
                .unwrap_or_default();
            let old_path = delta
                .old_file()
                .path()
                .map(|p| p.to_string_lossy().into_owned())
                .filter(|p| *p != path);
            out.push((
                FileEntry {
                    path,
                    old_path,
                    state: FileState::from_delta(delta.status()),
                },
                render_diff(&diff, i, None),
            ));
        }
        Ok(out)
    }
}

/// Splits `<remote>/<branch>`. Remote names may contain slashes: the longest
/// matching one wins. `None` if the remote is not configured.
pub fn split_remote_branch<'a>(name: &'a str, remotes: &[String]) -> Option<(&'a str, &'a str)> {
    remotes
        .iter()
        .filter_map(|r| {
            let branch = name.strip_prefix(r.as_str())?.strip_prefix('/')?;
            Some((&name[..r.len()], branch))
        })
        .max_by_key(|(remote, _)| remote.len())
}

fn lossy(b: &[u8]) -> String {
    String::from_utf8_lossy(b).into_owned()
}

/// `None` if a part of this change cannot be applied on its own: conflicts,
/// submodules…
fn patch_kind(delta: &DiffDelta<'_>) -> Option<PatchKind> {
    let mode = |file: git2::DiffFile<'_>| match file.mode() {
        FileMode::Unreadable | FileMode::Tree | FileMode::Commit => None,
        mode => Some(u32::from(mode)),
    };
    match delta.status() {
        Delta::Modified => mode(delta.old_file())
            .and(mode(delta.new_file()))
            .map(|_| PatchKind::Modified),
        Delta::Added | Delta::Untracked => mode(delta.new_file()).map(PatchKind::Added),
        Delta::Deleted => mode(delta.old_file()).map(PatchKind::Deleted),
        _ => None,
    }
}

/// Renders the patch of delta `idx` of `diff` into displayable lines.
fn render_diff(diff: &Diff<'_>, idx: usize, info: Option<PatchInfo>) -> FileDiff {
    let mut out = FileDiff::default();
    let Ok(Some(patch)) = git2::Patch::from_diff(diff, idx) else {
        if diff
            .deltas()
            .nth(idx)
            .is_some_and(|d| d.flags().is_binary())
        {
            out.binary = true;
        }
        return out;
    };
    if patch.delta().flags().is_binary() {
        out.binary = true;
        return out;
    }
    'hunks: for h in 0..patch.num_hunks() {
        let Ok((hunk, n)) = patch.hunk(h) else {
            continue;
        };
        out.lines.push(DiffLine {
            kind: LineKind::Hunk,
            old_no: None,
            new_no: None,
            text: String::from_utf8_lossy(hunk.header()).trim_end().to_owned(),
            raw: Vec::new(),
        });
        let start = out.lines.len();
        out.hunks.push(Hunk {
            old_start: hunk.old_start(),
            new_start: hunk.new_start(),
            lines: start..start,
        });
        for l in 0..n {
            if out.lines.len() >= DIFF_LINE_LIMIT {
                out.truncated = true;
                break 'hunks;
            }
            let Ok(line) = patch.line_in_hunk(h, l) else {
                continue;
            };
            let kind = match line.origin() {
                '+' => LineKind::Added,
                '-' => LineKind::Removed,
                ' ' => LineKind::Context,
                _ => LineKind::Info,
            };
            let mut text = String::from_utf8_lossy(line.content())
                .trim_end_matches(['\n', '\r'])
                .replace('\t', "    ");
            if kind == LineKind::Info {
                // "\n\\ No newline at end of file"
                text = text.trim_start().to_owned();
            }
            out.lines.push(DiffLine {
                kind,
                old_no: line.old_lineno(),
                new_no: line.new_lineno(),
                text,
                raw: match info {
                    Some(_) => line.content().to_vec(),
                    None => Vec::new(),
                },
            });
            if let Some(hunk) = out.hunks.last_mut() {
                hunk.lines.end = out.lines.len();
            }
        }
    }
    out.patch = info;
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn commits_newer_than_the_snapshot_are_not_merged() {
        let dir = std::env::temp_dir().join(format!("uredo-repo-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let git = Repository::init(&dir).unwrap();
        let author = git2::Signature::now("Test", "t@example.org").unwrap();
        let tree = git.treebuilder(None).unwrap().write().unwrap();
        let tree = git.find_tree(tree).unwrap();
        let commit = |refname: &str, parents: &[&git2::Commit<'_>]| {
            git.commit(Some(refname), &author, &author, "x", &tree, parents)
                .unwrap()
        };
        let first = git.find_commit(commit("HEAD", &[])).unwrap();
        git.branch("topic", &first, false).unwrap();

        let mut repo = Repo::open(&dir).unwrap();
        let snap = repo.snapshot().unwrap();
        let topic = snap.local_branches.iter().find(|b| b.name == "topic");
        let topic = topic.unwrap();
        assert!(repo.merged_into_head(topic));
        commit("refs/heads/topic", &[&first]);
        assert!(!repo.merged_into_head(topic));

        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn splits_remote_branches_on_the_longest_remote() {
        let remotes = ["origin", "a", "a/b"].map(String::from);
        let split = |name| split_remote_branch(name, &remotes);
        assert_eq!(split("origin/main"), Some(("origin", "main")));
        assert_eq!(split("origin/feat/x"), Some(("origin", "feat/x")));
        assert_eq!(split("a/b/main"), Some(("a/b", "main")));
        assert_eq!(split("a/main"), Some(("a", "main")));
        assert_eq!(split("original/main"), None);
        assert_eq!(split("gone/main"), None);
    }
}
