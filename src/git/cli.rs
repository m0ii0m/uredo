//! Write operations, executed with the `git` binary on a background thread.

use std::collections::HashSet;
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::thread;

use rust_i18n::t;

use super::flow::{CleanUpSpec, FinishSpec, PullRequestSpec, base_key};
use super::repo::Ongoing;

/// A write operation requested by the UI.
#[derive(Clone, Debug)]
pub enum Op {
    Stage(Vec<String>),
    StageAll,
    Unstage {
        paths: Vec<String>,
        unborn: bool,
    },
    UnstageAll {
        unborn: bool,
    },
    Discard(Vec<String>),
    /// Stages, unstages or discards a part of a file (see [`super::patch`]).
    ApplyPatch {
        patch: Vec<u8>,
        target: PatchTarget,
    },
    DeleteUntracked(Vec<String>),
    Commit {
        message: String,
        amend: bool,
        /// Push once committed.
        push: Option<PushSpec>,
    },
    Checkout(String),
    CheckoutRemote(String),
    CheckoutCommit(String),
    CreateBranch {
        name: String,
        at: Option<String>,
        checkout: bool,
        /// Branch to go back to once finished, remembered in the configuration.
        base: Option<String>,
    },
    /// Merge a branch into its base and clean up.
    FinishBranch(FinishSpec),
    /// Delete a branch whose pull request is merged.
    CleanUpBranch(CleanUpSpec),
    /// Push a branch, then open the page creating its pull request.
    CreatePullRequest(PullRequestSpec),
    /// Set keys of the repository configuration.
    SetConfig(Vec<(String, String)>),
    DeleteBranch {
        name: String,
        force: bool,
        /// `(remote, branch)` to delete on the server too.
        upstream: Option<(String, String)>,
    },
    /// Deletes a branch on the server, and its remote-tracking branch.
    DeleteRemoteBranch {
        remote: String,
        branch: String,
    },
    CreateTag {
        name: String,
        at: String,
        message: Option<String>,
        /// Remote to push the new tag to.
        push: Option<String>,
    },
    PushTag {
        remote: String,
        name: String,
    },
    DeleteTag {
        name: String,
        /// Remote to delete the tag from too.
        remote: Option<String>,
    },
    /// Reads the tags of a remote, without ever asking a question.
    ListRemoteTags {
        remote: String,
    },
    Merge(String),
    Rebase(String),
    CherryPick(String),
    Revert(String),
    Reset {
        target: String,
        mode: ResetMode,
    },
    StashPush {
        message: String,
        include_untracked: bool,
    },
    StashApply(usize),
    StashPop(usize),
    StashDrop(usize),
    Fetch,
    Pull,
    Push(PushSpec),
    Abort(Ongoing),
    Continue(Ongoing),
    Clone {
        url: String,
        dest: PathBuf,
    },
    Init(PathBuf),
    /// Contacts the default remote, to check the SSH settings.
    TestConnection,
}

/// What to do with a patch made from the diff of a working-copy file.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PatchTarget {
    Stage,
    Unstage,
    /// Undo it in the working copy.
    Discard,
}

impl PatchTarget {
    /// Whether the patch is applied backwards.
    pub fn reverse(self) -> bool {
        self != PatchTarget::Stage
    }
}

/// What a push sends, and where.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PushSpec {
    pub remote: String,
    pub branches: Vec<PushBranch>,
    /// Also push all tags (`--tags`).
    pub tags: bool,
    /// `--force-with-lease`.
    pub force: bool,
}

/// A local branch pushed to a branch of the remote.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PushBranch {
    pub local: String,
    pub remote_branch: String,
    /// Make `remote_branch` the upstream of `local` (`-u`).
    pub track: bool,
}

impl PushSpec {
    /// `main → origin/main, dev → origin/develop`.
    pub fn summary(&self) -> String {
        let mut parts: Vec<String> = self
            .branches
            .iter()
            .map(|b| format!("{} → {}/{}", b.local, self.remote, b.remote_branch))
            .collect();
        if self.tags {
            parts.push(t!("op.push_tags", remote = self.remote).into_owned());
        }
        parts.join(", ")
    }

    /// One `git push` per group of branches: those to track (`-u`), then the
    /// others. `--tags` goes with the first command.
    fn commands(&self) -> Vec<Vec<String>> {
        let (tracked, untracked): (Vec<&PushBranch>, Vec<&PushBranch>) =
            self.branches.iter().partition(|b| b.track);
        let mut cmds = Vec::new();
        for (group, track) in [(tracked, true), (untracked, false)] {
            let tags = self.tags && cmds.is_empty();
            if group.is_empty() && !tags {
                continue;
            }
            let mut args = vec!["push".to_owned()];
            if self.force {
                args.push("--force-with-lease".into());
            }
            if tags {
                args.push("--tags".into());
            }
            if track && !group.is_empty() {
                args.push("-u".into());
            }
            args.push(self.remote.clone());
            args.extend(
                group
                    .iter()
                    .map(|b| format!("refs/heads/{}:refs/heads/{}", b.local, b.remote_branch)),
            );
            cmds.push(args);
        }
        cmds
    }
}

/// The tags known to exist on a remote.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RemoteTags {
    pub remote: String,
    pub names: HashSet<String>,
}

impl RemoteTags {
    /// Reads the output of `git ls-remote --tags --refs`, skipping any
    /// other line (server banners…).
    pub fn parse(remote: String, output: &str) -> Self {
        let names = output
            .lines()
            .filter_map(|l| l.split_once('\t')?.1.strip_prefix("refs/tags/"))
            .map(str::to_owned)
            .collect();
        Self { remote, names }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ResetMode {
    Soft,
    Mixed,
    Hard,
}

impl ResetMode {
    fn flag(self) -> &'static str {
        match self {
            ResetMode::Soft => "--soft",
            ResetMode::Mixed => "--mixed",
            ResetMode::Hard => "--hard",
        }
    }
}

impl Op {
    /// Human readable label, shown while the operation runs.
    pub fn label(&self) -> String {
        match self {
            Op::Stage(_) | Op::StageAll => t!("op.stage"),
            Op::Unstage { .. } | Op::UnstageAll { .. } => t!("op.unstage"),
            Op::Discard(_) | Op::DeleteUntracked(_) => t!("op.discard"),
            Op::ApplyPatch { target, .. } => match target {
                PatchTarget::Stage => t!("op.stage"),
                PatchTarget::Unstage => t!("op.unstage"),
                PatchTarget::Discard => t!("op.discard"),
            },
            Op::Commit { .. } => t!("op.commit"),
            Op::Checkout(b) | Op::CheckoutRemote(b) => t!("op.checkout", name = b),
            Op::CheckoutCommit(c) => t!("op.checkout", name = short(c)),
            Op::CreateBranch { name, .. } => t!("op.create_branch", name = name),
            Op::FinishBranch(s) => t!("op.finish_branch", name = s.branch),
            Op::CleanUpBranch(s) => t!("op.clean_up_branch", name = s.delete.branch),
            Op::CreatePullRequest(s) => t!("op.create_pull_request", name = s.branch),
            Op::SetConfig(_) => t!("op.set_config"),
            Op::DeleteBranch { name, .. } => t!("op.delete_branch", name = name),
            Op::CreateTag { name, .. } => t!("op.create_tag", name = name),
            Op::DeleteRemoteBranch { remote, branch } => {
                t!("op.delete_branch", name = format!("{remote}/{branch}"))
            }
            Op::PushTag { remote, name } => t!("op.push_tag", name = name, remote = remote),
            Op::DeleteTag { name, .. } => t!("op.delete_tag", name = name),
            Op::ListRemoteTags { remote } => t!("op.list_remote_tags", remote = remote),
            Op::Merge(b) => t!("op.merge", name = b),
            Op::Rebase(b) => t!("op.rebase", name = b),
            Op::CherryPick(c) => t!("op.cherry_pick", name = short(c)),
            Op::Revert(c) => t!("op.revert", name = short(c)),
            Op::Reset { target, .. } => t!("op.reset", name = short(target)),
            Op::StashPush { .. } => t!("op.stash"),
            Op::StashApply(_) | Op::StashPop(_) => t!("op.stash_apply"),
            Op::StashDrop(_) => t!("op.stash_drop"),
            Op::Fetch => t!("op.fetch"),
            Op::Pull => t!("op.pull"),
            Op::Push(spec) => t!("op.push", what = spec.summary()),
            Op::Abort(_) => t!("op.abort"),
            Op::Continue(_) => t!("op.continue"),
            Op::Clone { url, .. } => t!("op.clone", url = url),
            Op::Init(p) => t!("op.init", path = p.display()),
            Op::TestConnection => t!("op.test_connection"),
        }
        .into_owned()
    }

    /// The git invocations implementing this operation, run in sequence.
    /// The optional bytes are fed to stdin.
    fn commands(&self) -> Vec<(Vec<String>, Option<Vec<u8>>)> {
        fn c(args: &[&str]) -> Vec<String> {
            args.iter().map(|s| s.to_string()).collect()
        }
        fn with_paths(args: &[&str], paths: &[String]) -> Vec<String> {
            let mut v = c(args);
            v.push("--".into());
            v.extend(paths.iter().cloned());
            v
        }
        // Full ref names: a tag and a branch may share the same name.
        fn push_tag(remote: &str, name: &str) -> Vec<String> {
            c(&["push", remote, &format!("refs/tags/{name}")])
        }
        fn delete_remote_ref(remote: &str, refname: &str) -> Vec<String> {
            c(&["push", remote, "--delete", refname])
        }
        let one = |args: Vec<String>| vec![(args, None)];
        let all = |cmds: Vec<Vec<String>>| cmds.into_iter().map(|a| (a, None)).collect();
        match self {
            Op::Stage(paths) => one(with_paths(&["add", "-A"], paths)),
            Op::StageAll => one(c(&["add", "-A"])),
            Op::Unstage {
                paths,
                unborn: false,
            } => one(with_paths(&["reset", "-q"], paths)),
            Op::Unstage {
                paths,
                unborn: true,
            } => one(with_paths(&["rm", "--cached", "-r", "-q"], paths)),
            Op::UnstageAll { unborn: false } => one(c(&["reset", "-q"])),
            Op::UnstageAll { unborn: true } => one(c(&["rm", "--cached", "-r", "-q", "."])),
            Op::Discard(paths) => one(with_paths(&["checkout"], paths)),
            Op::ApplyPatch { patch, target } => {
                // The patch must be applied as is, whatever `apply.whitespace` says.
                let mut args = c(&["apply", "--whitespace=nowarn"]);
                if *target != PatchTarget::Discard {
                    args.push("--cached".into());
                }
                if target.reverse() {
                    args.push("--reverse".into());
                }
                args.push("-".into());
                vec![(args, Some(patch.clone()))]
            }
            Op::DeleteUntracked(paths) => one(with_paths(&["clean", "-f", "-d"], paths)),
            Op::Commit {
                message,
                amend,
                push,
            } => {
                let mut args = c(&["commit", "-F", "-"]);
                if *amend {
                    args.push("--amend".into());
                }
                let mut cmds = vec![(args, Some(message.clone().into_bytes()))];
                if let Some(spec) = push {
                    cmds.extend(spec.commands().into_iter().map(|a| (a, None)));
                }
                cmds
            }
            Op::Checkout(b) => one(c(&["switch", b])),
            Op::CheckoutRemote(r) => one(c(&["switch", "--track", r])),
            Op::CheckoutCommit(id) => one(c(&["switch", "--detach", id])),
            Op::CreateBranch {
                name,
                at,
                checkout,
                base,
            } => {
                let mut args = if *checkout {
                    c(&["switch", "-c", name])
                } else {
                    c(&["branch", name])
                };
                if let Some(at) = at {
                    args.push(at.clone());
                }
                let mut cmds = one(args);
                if let Some(base) = base {
                    cmds.push((c(&["config", &base_key(name), base]), None));
                }
                cmds
            }
            Op::FinishBranch(spec) => all(spec.commands()),
            Op::CleanUpBranch(spec) => all(spec.commands()),
            Op::CreatePullRequest(spec) => all(spec.commands()),
            Op::SetConfig(entries) => {
                all(entries.iter().map(|(k, v)| c(&["config", k, v])).collect())
            }
            Op::DeleteBranch {
                name,
                force,
                upstream,
            } => {
                // Local first: git may refuse, and the server must then keep its branch.
                let mut cmds = one(c(&["branch", if *force { "-D" } else { "-d" }, name]));
                if let Some((remote, branch)) = upstream {
                    let refname = format!("refs/heads/{branch}");
                    cmds.push((delete_remote_ref(remote, &refname), None));
                }
                cmds
            }
            Op::DeleteRemoteBranch { remote, branch } => {
                one(delete_remote_ref(remote, &format!("refs/heads/{branch}")))
            }
            Op::CreateTag {
                name,
                at,
                message,
                push,
            } => {
                let mut cmds = match message {
                    Some(m) => vec![(
                        c(&["tag", "-a", name, at, "-F", "-"]),
                        Some(m.clone().into_bytes()),
                    )],
                    None => one(c(&["tag", name, at])),
                };
                if let Some(remote) = push {
                    cmds.push((push_tag(remote, name), None));
                }
                cmds
            }
            Op::PushTag { remote, name } => one(push_tag(remote, name)),
            Op::DeleteTag { name, remote } => {
                // Server first: if it cannot be reached, the local tag is
                // still there to try again.
                let mut cmds = Vec::new();
                if let Some(remote) = remote {
                    let refname = format!("refs/tags/{name}");
                    cmds.push((delete_remote_ref(remote, &refname), None));
                }
                cmds.push((c(&["tag", "-d", name]), None));
                cmds
            }
            Op::ListRemoteTags { remote } => one(c(&["ls-remote", "--tags", "--refs", remote])),
            Op::Merge(b) => one(c(&["merge", "--no-edit", b])),
            Op::Rebase(b) => one(c(&["rebase", b])),
            Op::CherryPick(id) => one(c(&["cherry-pick", id])),
            Op::Revert(id) => one(c(&["revert", "--no-edit", id])),
            Op::Reset { target, mode } => one(c(&["reset", mode.flag(), target])),
            Op::StashPush {
                message,
                include_untracked,
            } => {
                let mut args = c(&["stash", "push"]);
                if *include_untracked {
                    args.push("--include-untracked".into());
                }
                if !message.is_empty() {
                    args.extend(["-m".into(), message.clone()]);
                }
                one(args)
            }
            Op::StashApply(i) => one(c(&["stash", "apply", &format!("stash@{{{i}}}")])),
            Op::StashPop(i) => one(c(&["stash", "pop", &format!("stash@{{{i}}}")])),
            Op::StashDrop(i) => one(c(&["stash", "drop", &format!("stash@{{{i}}}")])),
            Op::Fetch => one(c(&["fetch", "--all", "--prune", "--tags"])),
            Op::Pull => one(c(&["pull", "--no-edit"])),
            Op::Push(spec) => all(spec.commands()),
            Op::Abort(o) => one(c(&[o.command().unwrap_or("merge"), "--abort"])),
            Op::Continue(o) => one(c(&[o.command().unwrap_or("merge"), "--continue"])),
            Op::Clone { url, dest } => one(vec![
                "clone".into(),
                "--".into(),
                url.clone(),
                dest.to_string_lossy().into_owned(),
            ]),
            Op::Init(path) => one(vec!["init".into(), path.to_string_lossy().into_owned()]),
            Op::TestConnection => one(c(&["ls-remote", "--heads"])),
        }
    }

    /// Whether the tags of the remote are worth reading again afterwards.
    fn syncs_tags(&self) -> bool {
        if let Op::FinishBranch(spec) = self {
            return spec.pushes_tag();
        }
        matches!(
            self,
            Op::Fetch
                | Op::Push(_)
                | Op::PushTag { .. }
                | Op::CreateTag { push: Some(_), .. }
                | Op::DeleteTag {
                    remote: Some(_),
                    ..
                }
        )
    }
}

fn short(id: &str) -> &str {
    &id[..id.len().min(8)]
}

#[derive(Debug)]
pub struct OpResult {
    /// Repository the operation ran in.
    pub workdir: PathBuf,
    /// Repository to open once the operation succeeded (clone / init).
    pub open_after: Option<PathBuf>,
    pub label: String,
    pub success: bool,
    /// Combined stdout/stderr of the git commands.
    pub output: String,
    /// Lets the UI clear the commit message only once the commit succeeded.
    pub was_commit: bool,
    /// The diff on screen is out of date: a part of it was applied.
    pub was_patch: bool,
    /// Result of `Op::TestConnection`, shown in the settings dialog.
    pub was_test: bool,
    /// The operation contacted a remote in a way that may change its tags.
    pub syncs_tags: bool,
    /// Remote whose tags are listed in `output` (`Op::ListRemoteTags`).
    pub tags_of: Option<String>,
    /// Web page to open once the operation succeeded.
    pub open_url: Option<String>,
}

struct Job {
    workdir: PathBuf,
    op: Op,
    /// Private key forced with `GIT_SSH_COMMAND`.
    ssh_key: Option<PathBuf>,
}

/// Background thread executing git operations one after the other.
pub struct Worker {
    jobs: Sender<Job>,
    results: Receiver<OpResult>,
    pending: usize,
    ssh_key: Option<PathBuf>,
}

impl Worker {
    pub fn new(ctx: eframe::egui::Context) -> Self {
        let (jobs_tx, jobs_rx) = channel::<Job>();
        let (res_tx, res_rx) = channel();
        thread::Builder::new()
            .name("git-worker".into())
            .spawn(move || {
                for job in jobs_rx {
                    let res = run(&job);
                    if res_tx.send(res).is_err() {
                        break;
                    }
                    ctx.request_repaint();
                }
            })
            .expect("failed to spawn git worker thread");
        Self {
            jobs: jobs_tx,
            results: res_rx,
            pending: 0,
            ssh_key: None,
        }
    }

    /// Private key used by the next operations (`None`: ssh's own choice).
    pub fn set_ssh_key(&mut self, key: Option<PathBuf>) {
        self.ssh_key = key;
    }

    pub fn submit(&mut self, workdir: PathBuf, op: Op) {
        self.pending += 1;
        let _ = self.jobs.send(Job {
            workdir,
            op,
            ssh_key: self.ssh_key.clone(),
        });
    }

    pub fn is_busy(&self) -> bool {
        self.pending > 0
    }

    pub fn poll(&mut self) -> Vec<OpResult> {
        let results: Vec<_> = self.results.try_iter().collect();
        self.pending -= results.len();
        results
    }
}

fn run(job: &Job) -> OpResult {
    let mut output = String::new();
    let mut success = true;
    // Runs on its own after a fetch or a push: it must not open a window.
    let quiet = matches!(job.op, Op::ListRemoteTags { .. });
    for (args, stdin) in job.op.commands() {
        match run_git(
            &job.workdir,
            &args,
            stdin.as_deref(),
            job.ssh_key.as_deref(),
            quiet,
        ) {
            Ok((ok, out)) => {
                output.push_str(&out);
                if !ok {
                    success = false;
                    break;
                }
            }
            Err(e) => {
                output.push_str(&t!("error.spawn_git", error = e));
                output.push('\n');
                success = false;
                break;
            }
        }
    }
    OpResult {
        workdir: job.workdir.clone(),
        open_after: match &job.op {
            Op::Clone { dest, .. } | Op::Init(dest) => Some(dest.clone()),
            _ => None,
        },
        label: job.op.label(),
        success,
        output: output.trim().to_owned(),
        was_commit: matches!(job.op, Op::Commit { .. }),
        was_patch: matches!(job.op, Op::ApplyPatch { .. }),
        was_test: matches!(job.op, Op::TestConnection),
        syncs_tags: job.op.syncs_tags(),
        tags_of: match &job.op {
            Op::ListRemoteTags { remote } => Some(remote.clone()),
            _ => None,
        },
        open_url: match &job.op {
            Op::CreatePullRequest(spec) => Some(spec.url.clone()),
            _ => None,
        },
    }
}

fn run_git(
    workdir: &Path,
    args: &[String],
    stdin: Option<&[u8]>,
    ssh_key: Option<&Path>,
    quiet: bool,
) -> std::io::Result<(bool, String)> {
    static RUNS: AtomicUsize = AtomicUsize::new(0);
    let state_dir = std::env::temp_dir().join(format!(
        "uredo-askpass-{}-{}",
        std::process::id(),
        RUNS.fetch_add(1, Ordering::Relaxed)
    ));
    let mut cmd = Command::new("git");
    crate::ssh::configure(&mut cmd, ssh_key, &state_dir, quiet);
    let result = spawn_git(cmd, workdir, args, stdin);
    let _ = std::fs::remove_dir_all(&state_dir);
    result
}

fn spawn_git(
    mut cmd: Command,
    workdir: &Path,
    args: &[String],
    stdin: Option<&[u8]>,
) -> std::io::Result<(bool, String)> {
    let mut child = cmd
        .args(args)
        .current_dir(workdir)
        // Never block on a terminal prompt: questions go to askpass.
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("GIT_EDITOR", "true")
        .stdin(if stdin.is_some() {
            Stdio::piped()
        } else {
            Stdio::null()
        })
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()?;
    if let Some(input) = stdin
        && let Some(mut pipe) = child.stdin.take()
    {
        pipe.write_all(input)?;
    }
    let out = child.wait_with_output()?;
    let mut text = String::from_utf8_lossy(&out.stdout).into_owned();
    text.push_str(&String::from_utf8_lossy(&out.stderr));
    Ok((out.status.success(), text))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::git::{LineKind, Repo, patch};

    fn exec(dir: &Path, op: Op) {
        let res = run(&Job {
            workdir: dir.to_path_buf(),
            op,
            ssh_key: None,
        });
        assert!(res.success, "{}: {}", res.label, res.output);
    }

    #[test]
    fn write_operations_round_trip() {
        let dir = std::env::temp_dir().join(format!("uredo-cli-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        exec(&dir, Op::Init(dir.clone()));
        for (k, v) in [("user.name", "Test"), ("user.email", "t@example.org")] {
            let args = ["config", k, v].map(String::from);
            assert!(run_git(&dir, &args, None, None, false).unwrap().0);
        }

        std::fs::write(dir.join("a.txt"), "one\n").unwrap();
        exec(&dir, Op::Stage(vec!["a.txt".into()]));
        let mut repo = Repo::open(&dir).unwrap();
        assert_eq!(repo.status().unwrap().staged.len(), 1);

        exec(
            &dir,
            Op::Commit {
                message: "premier\n".into(),
                amend: false,
                push: None,
            },
        );
        exec(
            &dir,
            Op::Commit {
                message: "premier (modifié)\n".into(),
                amend: true,
                push: None,
            },
        );
        let snap = repo.snapshot().unwrap();
        assert_eq!(snap.commits.len(), 1);
        assert_eq!(snap.commits[0].summary, "premier (modifié)");

        exec(
            &dir,
            Op::CreateBranch {
                name: "feature".into(),
                at: None,
                checkout: true,
                base: None,
            },
        );
        assert_eq!(repo.snapshot().unwrap().head.as_deref(), Some("feature"));

        std::fs::write(dir.join("a.txt"), "two\n").unwrap();
        exec(
            &dir,
            Op::StashPush {
                message: "wip".into(),
                include_untracked: false,
            },
        );
        let snap = repo.snapshot().unwrap();
        assert!(snap.status.is_clean());
        assert_eq!(snap.stashes.len(), 1);

        exec(&dir, Op::StashPop(0));
        assert_eq!(repo.status().unwrap().unstaged.len(), 1);
        exec(&dir, Op::Discard(vec!["a.txt".into()]));
        assert!(repo.status().unwrap().is_clean());

        let _ = std::fs::remove_dir_all(&dir);
    }

    fn branch(local: &str, remote_branch: &str, track: bool) -> PushBranch {
        PushBranch {
            local: local.into(),
            remote_branch: remote_branch.into(),
            track,
        }
    }

    fn spec(branches: Vec<PushBranch>, tags: bool, force: bool) -> PushSpec {
        PushSpec {
            remote: "origin".into(),
            branches,
            tags,
            force,
        }
    }

    fn args(cmds: Vec<Vec<String>>) -> Vec<String> {
        cmds.into_iter().map(|c| c.join(" ")).collect()
    }

    #[test]
    fn push_commands_group_tracked_branches() {
        let s = spec(
            vec![
                branch("main", "main", true),
                branch("dev", "develop", false),
                branch("fix", "fix", true),
            ],
            false,
            false,
        );
        assert_eq!(
            args(s.commands()),
            [
                "push -u origin refs/heads/main:refs/heads/main refs/heads/fix:refs/heads/fix",
                "push origin refs/heads/dev:refs/heads/develop",
            ]
        );
        let s = spec(vec![branch("dev", "develop", false)], false, false);
        assert_eq!(
            args(s.commands()),
            ["push origin refs/heads/dev:refs/heads/develop"]
        );
    }

    #[test]
    fn push_commands_options() {
        let s = spec(
            vec![branch("main", "main", true), branch("dev", "dev", false)],
            true,
            true,
        );
        assert_eq!(
            args(s.commands()),
            [
                "push --force-with-lease --tags -u origin refs/heads/main:refs/heads/main",
                "push --force-with-lease origin refs/heads/dev:refs/heads/dev",
            ]
        );
        // Tags alone.
        assert_eq!(
            args(spec(vec![], true, false).commands()),
            ["push --tags origin"]
        );
        assert!(spec(vec![], false, false).commands().is_empty());
    }

    #[test]
    fn commit_then_push() {
        let op = Op::Commit {
            message: "m\n".into(),
            amend: false,
            push: Some(spec(vec![branch("main", "main", true)], false, false)),
        };
        let cmds: Vec<String> = op
            .commands()
            .into_iter()
            .map(|(a, _)| a.join(" "))
            .collect();
        assert_eq!(
            cmds,
            [
                "commit -F -",
                "push -u origin refs/heads/main:refs/heads/main"
            ]
        );
    }

    fn git(dir: &Path, args: &[&str]) -> String {
        let args: Vec<String> = args.iter().map(|s| s.to_string()).collect();
        let (ok, out) = run_git(dir, &args, None, None, false).unwrap();
        assert!(ok, "git {}: {out}", args.join(" "));
        out
    }

    #[test]
    fn push_to_a_bare_repository() {
        let root = std::env::temp_dir().join(format!("uredo-push-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let (bare, dir) = (root.join("server.git"), root.join("work"));
        std::fs::create_dir_all(&dir).unwrap();
        git(&root, &["init", "-q", "--bare", "server.git"]);
        git(&dir, &["init", "-q", "-b", "main"]);
        git(&dir, &["config", "user.name", "Test"]);
        git(&dir, &["config", "user.email", "t@example.org"]);
        git(&dir, &["remote", "add", "origin", &bare.to_string_lossy()]);
        std::fs::write(dir.join("a.txt"), "one\n").unwrap();
        exec(&dir, Op::StageAll);
        exec(
            &dir,
            Op::Commit {
                message: "first\n".into(),
                amend: false,
                push: None,
            },
        );
        git(&dir, &["branch", "feature"]);
        git(&dir, &["tag", "v1"]);

        exec(
            &dir,
            Op::Push(spec(
                vec![
                    branch("main", "main", true),
                    branch("feature", "renamed", false),
                ],
                true,
                false,
            )),
        );
        let heads = git(&dir, &["ls-remote", "--heads", "origin"]);
        assert!(heads.contains("refs/heads/main"), "{heads}");
        assert!(heads.contains("refs/heads/renamed"), "{heads}");
        assert!(!heads.contains("refs/heads/feature"), "{heads}");
        assert!(git(&dir, &["ls-remote", "--tags", "origin"]).contains("refs/tags/v1"));
        assert_eq!(
            git(&dir, &["config", "branch.main.merge"]).trim(),
            "refs/heads/main"
        );
        let (ok, _) = run_git(
            &dir,
            &["config".into(), "branch.feature.merge".into()],
            None,
            None,
            false,
        )
        .unwrap();
        assert!(!ok, "feature must not track anything");

        // The snapshot sees the upstream, and the comparison the new commit.
        std::fs::write(dir.join("a.txt"), "two\n").unwrap();
        exec(&dir, Op::StageAll);
        exec(
            &dir,
            Op::Commit {
                message: "second\n".into(),
                amend: false,
                push: None,
            },
        );
        let mut repo = Repo::open(&dir).unwrap();
        let snap = repo.snapshot().unwrap();
        let main = snap
            .local_branches
            .iter()
            .find(|b| b.name == "main")
            .unwrap();
        assert_eq!(
            main.upstream_ref,
            Some(("origin".to_owned(), "main".to_owned()))
        );
        let head = main.target.unwrap();
        assert_eq!(
            repo.compare_with_remote(head, "origin", "main"),
            Some((1, 0))
        );
        assert_eq!(repo.compare_with_remote(head, "origin", "nope"), None);

        let _ = std::fs::remove_dir_all(&root);
    }

    /// A bare "server" and a work tree with one commit on `main`, pushed.
    fn cloned_repository(name: &str) -> (PathBuf, PathBuf) {
        let root = std::env::temp_dir().join(format!("uredo-{name}-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let dir = root.join("work");
        std::fs::create_dir_all(&dir).unwrap();
        git(&root, &["init", "-q", "--bare", "-b", "main", "server.git"]);
        git(&dir, &["init", "-q", "-b", "main"]);
        git(&dir, &["config", "user.name", "Test"]);
        git(&dir, &["config", "user.email", "t@example.org"]);
        let bare = root.join("server.git");
        git(&dir, &["remote", "add", "origin", &bare.to_string_lossy()]);
        commit_file(&dir, "one");
        git(&dir, &["push", "-q", "-u", "origin", "main"]);
        (root, dir)
    }

    fn commit_file(dir: &Path, name: &str) {
        std::fs::write(dir.join(name), name).unwrap();
        git(dir, &["add", "-A"]);
        git(dir, &["commit", "-q", "-m", name]);
    }

    fn remote_tags(dir: &Path) -> Vec<String> {
        let res = run(&Job {
            workdir: dir.to_path_buf(),
            op: Op::ListRemoteTags {
                remote: "origin".into(),
            },
            ssh_key: None,
        });
        assert!(res.success, "{}", res.output);
        let tags = RemoteTags::parse(res.tags_of.unwrap(), &res.output);
        let mut names: Vec<String> = tags.names.into_iter().collect();
        names.sort();
        names
    }

    #[test]
    fn tags_are_pushed_and_deleted_on_the_remote() {
        let (root, dir) = cloned_repository("tags");
        let create = |name: &str, message: Option<&str>, push: bool| Op::CreateTag {
            name: name.into(),
            at: "HEAD".into(),
            message: message.map(str::to_owned),
            push: push.then(|| "origin".to_owned()),
        };
        // A branch with the same name must not get in the way.
        git(&dir, &["branch", "v1"]);
        exec(&dir, create("v1", None, false));
        assert!(remote_tags(&dir).is_empty());
        exec(&dir, create("v2", Some("annotated"), true));
        assert_eq!(remote_tags(&dir), ["v2"]);
        exec(
            &dir,
            Op::PushTag {
                remote: "origin".into(),
                name: "v1".into(),
            },
        );
        assert_eq!(remote_tags(&dir), ["v1", "v2"]);
        assert!(!git(&dir, &["ls-remote", "--heads", "origin"]).contains("v1"));

        exec(
            &dir,
            Op::DeleteTag {
                name: "v1".into(),
                remote: Some("origin".into()),
            },
        );
        exec(
            &dir,
            Op::DeleteTag {
                name: "v2".into(),
                remote: None,
            },
        );
        assert_eq!(remote_tags(&dir), ["v2"]);
        assert!(git(&dir, &["tag"]).is_empty());

        // An unreachable server leaves the local tag alone.
        exec(&dir, create("v3", None, false));
        git(&dir, &["remote", "set-url", "origin", "/nonexistent.git"]);
        let res = run(&Job {
            workdir: dir.clone(),
            op: Op::DeleteTag {
                name: "v3".into(),
                remote: Some("origin".into()),
            },
            ssh_key: None,
        });
        assert!(!res.success);
        assert_eq!(git(&dir, &["tag"]).trim(), "v3");

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn branches_are_deleted_on_the_remote() {
        let (root, dir) = cloned_repository("branches");
        for name in ["alone", "both", "unmerged"] {
            git(&dir, &["switch", "-q", "-c", name, "main"]);
            if name == "unmerged" {
                commit_file(&dir, "two");
            }
            git(&dir, &["push", "-q", "-u", "origin", name]);
        }
        git(&dir, &["switch", "-q", "main"]);
        // Same name as a branch: only the branch must go.
        git(&dir, &["tag", "alone"]);
        git(&dir, &["push", "-q", "origin", "refs/tags/alone"]);

        let mut repo = Repo::open(&dir).unwrap();
        let snap = repo.snapshot().unwrap();
        let merged = |name: &str| {
            let b = snap.local_branches.iter().find(|b| b.name == name);
            repo.merged_into_head(b.unwrap())
        };
        assert!(merged("both"));
        assert!(!merged("unmerged"));

        exec(
            &dir,
            Op::DeleteRemoteBranch {
                remote: "origin".into(),
                branch: "alone".into(),
            },
        );
        exec(
            &dir,
            Op::DeleteBranch {
                name: "both".into(),
                force: false,
                upstream: Some(("origin".into(), "both".into())),
            },
        );
        let heads = git(&dir, &["ls-remote", "--heads", "origin"]);
        assert!(!heads.contains("alone"), "{heads}");
        assert!(!heads.contains("both"), "{heads}");
        assert!(heads.contains("refs/heads/unmerged"), "{heads}");
        assert_eq!(remote_tags(&dir), ["alone"]);

        let snap = repo.snapshot().unwrap();
        let names = |l: &[crate::git::BranchInfo]| -> Vec<String> {
            l.iter().map(|b| b.name.clone()).collect()
        };
        assert_eq!(names(&snap.local_branches), ["alone", "main", "unmerged"]);
        assert_eq!(
            names(&snap.remote_branches),
            ["origin/main", "origin/unmerged"]
        );

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn remote_tags_skip_other_lines() {
        let out = "Welcome to the server\n\
                   1111\trefs/tags/v1.0\n\
                   2222\trefs/tags/release/2\n\
                   3333\trefs/heads/main\n";
        let tags = RemoteTags::parse("origin".into(), out);
        assert_eq!(tags.remote, "origin");
        assert_eq!(
            tags.names,
            ["v1.0", "release/2"]
                .map(String::from)
                .into_iter()
                .collect()
        );
    }

    use crate::git::flow::{Deletion, Target};

    fn target(name: &str, update: bool, push: bool) -> Target {
        Target {
            name: name.into(),
            update,
            push: push.then(|| ("origin".into(), name.into())),
        }
    }

    fn deletion(branch: &str, remote: bool) -> Deletion {
        Deletion {
            branch: branch.into(),
            remote: remote.then(|| ("origin".into(), branch.into())),
            has_base: true,
        }
    }

    fn start(dir: &Path, name: &str, base: &str) {
        exec(
            dir,
            Op::CreateBranch {
                name: name.into(),
                at: Some(base.into()),
                checkout: true,
                base: Some(base.into()),
            },
        );
    }

    #[test]
    fn features_are_merged_into_their_base() {
        let (root, dir) = cloned_repository("finish");
        git(&dir, &["switch", "-q", "-c", "develop"]);
        git(&dir, &["push", "-q", "-u", "origin", "develop"]);
        start(&dir, "feature/x", "develop");
        commit_file(&dir, "two");
        git(&dir, &["push", "-q", "-u", "origin", "feature/x"]);
        // Not pushed: `git branch -d` would refuse this branch.
        commit_file(&dir, "three");

        let mut repo = Repo::open(&dir).unwrap();
        let snap = repo.snapshot().unwrap();
        assert_eq!(snap.flow.develop, "develop");
        let x = |s: &crate::git::Snapshot| {
            let b = s.local_branches.iter().find(|b| b.name == "feature/x");
            b.cloned()
        };
        assert_eq!(x(&snap).unwrap().base.as_deref(), Some("develop"));

        let finish = Op::FinishBranch(FinishSpec {
            branch: "feature/x".into(),
            targets: vec![target("develop", true, true)],
            no_ff: true,
            tag: None,
            delete: Some(deletion("feature/x", true)),
        });
        exec(&dir, finish);
        let snap = repo.snapshot().unwrap();
        assert_eq!(snap.head.as_deref(), Some("develop"));
        assert_eq!(snap.commits[0].parents.len(), 2);
        assert!(x(&snap).is_none());
        let heads = git(&dir, &["ls-remote", "--heads", "origin"]);
        assert!(!heads.contains("feature/x"), "{heads}");
        assert!(heads.contains(&snap.head_oid.unwrap().to_string()));
        let config = git(&dir, &["config", "--list", "--local"]);
        assert!(!config.contains("gitflow.branch.feature/x"), "{config}");

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_conflict_keeps_the_branch() {
        let (root, dir) = cloned_repository("conflict");
        start(&dir, "feature/x", "main");
        std::fs::write(dir.join("one"), "theirs").unwrap();
        git(&dir, &["commit", "-q", "-am", "theirs"]);
        git(&dir, &["switch", "-q", "main"]);
        std::fs::write(dir.join("one"), "ours").unwrap();
        git(&dir, &["commit", "-q", "-am", "ours"]);
        let res = run(&Job {
            workdir: dir.clone(),
            op: Op::FinishBranch(FinishSpec {
                branch: "feature/x".into(),
                targets: vec![target("main", false, false)],
                no_ff: true,
                tag: None,
                delete: Some(deletion("feature/x", false)),
            }),
            ssh_key: None,
        });
        assert!(!res.success);
        let mut repo = Repo::open(&dir).unwrap();
        let snap = repo.snapshot().unwrap();
        assert_eq!(snap.ongoing, Some(Ongoing::Merge));
        assert!(snap.local_branches.iter().any(|b| b.name == "feature/x"));

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn squashed_pull_requests_are_recognized_and_cleaned_up() {
        let (root, dir) = cloned_repository("squash");
        start(&dir, "feature/x", "main");
        commit_file(&dir, "two");
        commit_file(&dir, "three");
        exec(
            &dir,
            Op::CreatePullRequest(PullRequestSpec {
                branch: "feature/x".into(),
                remote: "origin".into(),
                remote_branch: "feature/x".into(),
                url: String::new(),
            }),
        );
        let mut repo = Repo::open(&dir).unwrap();
        let merged = |repo: &mut Repo| {
            let snap = repo.snapshot().unwrap();
            let tip = |list: &[crate::git::BranchInfo], name: &str| {
                list.iter().find(|b| b.name == name).unwrap().target
            };
            let base = tip(&snap.remote_branches, "origin/main").unwrap();
            let x = tip(&snap.local_branches, "feature/x").unwrap();
            repo.contains_changes(base, x)
        };
        assert!(!merged(&mut repo));

        // What the server does, then something else lands on main.
        let other = root.join("other");
        let server = root.join("server.git");
        git(&root, &["clone", "-q", &server.to_string_lossy(), "other"]);
        git(&other, &["config", "user.name", "Test"]);
        git(&other, &["config", "user.email", "t@example.org"]);
        git(&other, &["merge", "-q", "--squash", "origin/feature/x"]);
        git(&other, &["commit", "-q", "-m", "squashed"]);
        commit_file(&other, "four");
        git(&other, &["push", "-q"]);
        exec(&dir, Op::Fetch);
        assert!(merged(&mut repo));

        exec(
            &dir,
            Op::CleanUpBranch(CleanUpSpec {
                base: target("main", true, false),
                delete: deletion("feature/x", true),
            }),
        );
        let snap = repo.snapshot().unwrap();
        assert_eq!(snap.head.as_deref(), Some("main"));
        assert_eq!(snap.commits[0].summary, "four");
        assert_eq!(snap.local_branches.len(), 1);
        assert_eq!(snap.remote_branches.len(), 1);

        let _ = std::fs::remove_dir_all(&root);
    }

    /// Applies the lines of the diff on screen that `pick` accepts, given
    /// their sign and text.
    fn apply_lines(dir: &Path, path: &str, target: PatchTarget, pick: impl Fn(&str) -> bool) {
        let repo = Repo::open(dir).unwrap();
        let diff = repo
            .workdir_diff(path, target == PatchTarget::Unstage)
            .unwrap();
        let selected = (0..diff.lines.len())
            .filter(|&i| {
                let sign = if diff.lines[i].kind == LineKind::Added {
                    '+'
                } else {
                    '-'
                };
                patch::is_selectable(&diff, i) && pick(&format!("{sign}{}", diff.lines[i].text))
            })
            .collect();
        let patch = patch::build(&diff, &selected, target.reverse()).unwrap();
        exec(dir, Op::ApplyPatch { patch, target });
    }

    fn numbers(changes: &[(usize, &str)]) -> String {
        (1..=30)
            .map(|n| match changes.iter().find(|(c, _)| *c == n) {
                Some((_, text)) => format!("{text}\n"),
                None => format!("{n}\n"),
            })
            .collect()
    }

    #[test]
    fn hunks_and_lines_are_staged_unstaged_and_discarded() {
        use PatchTarget::{Discard, Stage, Unstage};
        let (root, dir) = cloned_repository("patch");
        // Settings that change what `git apply` does by default.
        git(&dir, &["config", "apply.whitespace", "error"]);
        let path = "dossier é/a \"b\".txt";
        let file = dir.join(path);
        let index = || git(&dir, &["show", &format!(":{path}")]);
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        std::fs::write(&file, numbers(&[])).unwrap();
        git(&dir, &["add", "-A"]);
        git(&dir, &["commit", "-q", "-m", "numbers"]);

        let edited = numbers(&[(2, "two  "), (3, "three"), (25, "a\nb\nc")]);
        std::fs::write(&file, &edited).unwrap();
        // One hunk, the second one.
        let repo = Repo::open(&dir).unwrap();
        let diff = repo.workdir_diff(path, false).unwrap();
        assert_eq!(diff.hunks.len(), 2);
        let patch = patch::build(&diff, &patch::hunk_changes(&diff, 1), false).unwrap();
        let target = Stage;
        exec(&dir, Op::ApplyPatch { patch, target });
        assert_eq!(index(), numbers(&[(25, "a\nb\nc")]));
        // One replaced line out of two, with trailing spaces.
        apply_lines(&dir, path, Stage, |l| l == "-2" || l == "+two  ");
        assert_eq!(index(), numbers(&[(2, "two  "), (25, "a\nb\nc")]));
        apply_lines(&dir, path, Unstage, |l| l == "+b");
        assert_eq!(index(), numbers(&[(2, "two  "), (25, "a\nc")]));
        apply_lines(&dir, path, Unstage, |l| l == "-2" || l == "+two  ");
        assert_eq!(index(), numbers(&[(25, "a\nc")]));
        assert_eq!(std::fs::read_to_string(&file).unwrap(), edited);
        // Discarding leaves the index alone.
        apply_lines(&dir, path, Discard, |l| l == "-3" || l == "+three");
        assert_eq!(index(), numbers(&[(25, "a\nc")]));
        assert_eq!(
            std::fs::read_to_string(&file).unwrap(),
            numbers(&[(2, "two  "), (25, "a\nb\nc")])
        );

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn parts_of_new_and_deleted_files_are_staged() {
        use PatchTarget::{Discard, Stage, Unstage};
        let (root, dir) = cloned_repository("patch-new");
        let status = || git(&dir, &["status", "--porcelain"]);
        // Latin-1, CRLF, and no final end of line.
        let new = dir.join("new.txt");
        std::fs::write(&new, b"\xe9\r\nb\nc").unwrap();
        let index = |path: &str| {
            let repo = git2::Repository::open(&dir).unwrap();
            let id = repo.index().unwrap().get_path(Path::new(path), 0).unwrap();
            repo.find_blob(id.id).unwrap().content().to_vec()
        };
        apply_lines(&dir, "new.txt", Stage, |l| l != "+b");
        assert_eq!(index("new.txt"), b"\xe9\r\nc");
        assert_eq!(status(), "AM new.txt\n");
        apply_lines(&dir, "new.txt", Stage, |_| true);
        assert_eq!(index("new.txt"), b"\xe9\r\nb\nc");
        apply_lines(&dir, "new.txt", Unstage, |l| l == "+c");
        assert_eq!(index("new.txt"), b"\xe9\r\nb\n");
        apply_lines(&dir, "new.txt", Unstage, |_| true);
        assert_eq!(status(), "?? new.txt\n");
        // Added with `git add -N`.
        git(&dir, &["add", "-N", "new.txt"]);
        apply_lines(&dir, "new.txt", Stage, |l| l == "+b");
        assert_eq!(index("new.txt"), b"b\n");
        git(&dir, &["rm", "-q", "-f", "new.txt"]);

        // A line added after one without end of line.
        std::fs::write(dir.join("one"), "one\ntwo\nthree").unwrap();
        apply_lines(&dir, "one", Stage, |l| l == "+two");
        assert_eq!(index("one"), b"one\ntwo\n");
        git(&dir, &["commit", "-q", "-m", "two lines"]);

        std::fs::remove_file(dir.join("one")).unwrap();
        apply_lines(&dir, "one", Stage, |l| l == "-one");
        assert_eq!(index("one"), b"two\n");
        apply_lines(&dir, "one", Stage, |_| true);
        assert_eq!(status(), "D  one\n");
        apply_lines(&dir, "one", Unstage, |l| l == "-two");
        assert_eq!(index("one"), b"two\n");
        apply_lines(&dir, "one", Discard, |_| true);
        assert_eq!(std::fs::read(dir.join("one")).unwrap(), b"two\n");

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn filtered_files_and_conflicts_are_not_split() {
        let (root, dir) = cloned_repository("patch-filter");
        std::fs::write(dir.join(".gitattributes"), "*.key filter=git-crypt\n").unwrap();
        std::fs::write(dir.join("a.key"), "secret\n").unwrap();
        std::fs::write(dir.join("a.txt"), "text\n").unwrap();
        let repo = Repo::open(&dir).unwrap();
        assert!(repo.workdir_diff("a.key", false).unwrap().patch.is_none());
        assert!(repo.workdir_diff("a.txt", false).unwrap().patch.is_some());

        git(&dir, &["switch", "-q", "-c", "other"]);
        std::fs::write(dir.join("one"), "theirs\n").unwrap();
        git(&dir, &["commit", "-q", "-am", "theirs"]);
        git(&dir, &["switch", "-q", "main"]);
        std::fs::write(dir.join("one"), "ours\n").unwrap();
        git(&dir, &["commit", "-q", "-am", "ours"]);
        let args = ["merge", "other"].map(String::from);
        assert!(!run_git(&dir, &args, None, None, false).unwrap().0);
        assert!(repo.workdir_diff("one", false).unwrap().patch.is_none());

        let _ = std::fs::remove_dir_all(&root);
    }
}
