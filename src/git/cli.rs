//! Write operations, executed with the `git` binary on a background thread.

use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::thread;

use rust_i18n::t;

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
    },
    DeleteBranch {
        name: String,
        force: bool,
    },
    CreateTag {
        name: String,
        at: String,
        message: Option<String>,
    },
    DeleteTag(String),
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
            Op::Commit { .. } => t!("op.commit"),
            Op::Checkout(b) | Op::CheckoutRemote(b) => t!("op.checkout", name = b),
            Op::CheckoutCommit(c) => t!("op.checkout", name = short(c)),
            Op::CreateBranch { name, .. } => t!("op.create_branch", name = name),
            Op::DeleteBranch { name, .. } => t!("op.delete_branch", name = name),
            Op::CreateTag { name, .. } => t!("op.create_tag", name = name),
            Op::DeleteTag(name) => t!("op.delete_tag", name = name),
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
    /// The optional string is fed to stdin.
    fn commands(&self) -> Vec<(Vec<String>, Option<String>)> {
        fn c(args: &[&str]) -> Vec<String> {
            args.iter().map(|s| s.to_string()).collect()
        }
        fn with_paths(args: &[&str], paths: &[String]) -> Vec<String> {
            let mut v = c(args);
            v.push("--".into());
            v.extend(paths.iter().cloned());
            v
        }
        let one = |args: Vec<String>| vec![(args, None)];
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
                let mut cmds = vec![(args, Some(message.clone()))];
                if let Some(spec) = push {
                    cmds.extend(spec.commands().into_iter().map(|a| (a, None)));
                }
                cmds
            }
            Op::Checkout(b) => one(c(&["switch", b])),
            Op::CheckoutRemote(r) => one(c(&["switch", "--track", r])),
            Op::CheckoutCommit(id) => one(c(&["switch", "--detach", id])),
            Op::CreateBranch { name, at, checkout } => {
                let mut args = if *checkout {
                    c(&["switch", "-c", name])
                } else {
                    c(&["branch", name])
                };
                if let Some(at) = at {
                    args.push(at.clone());
                }
                one(args)
            }
            Op::DeleteBranch { name, force } => {
                one(c(&["branch", if *force { "-D" } else { "-d" }, name]))
            }
            Op::CreateTag { name, at, message } => match message {
                Some(m) => vec![(c(&["tag", "-a", name, at, "-F", "-"]), Some(m.clone()))],
                None => one(c(&["tag", name, at])),
            },
            Op::DeleteTag(name) => one(c(&["tag", "-d", name])),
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
            Op::Push(spec) => spec.commands().into_iter().map(|a| (a, None)).collect(),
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
    /// Result of `Op::TestConnection`, shown in the settings dialog.
    pub was_test: bool,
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
    for (args, stdin) in job.op.commands() {
        match run_git(
            &job.workdir,
            &args,
            stdin.as_deref(),
            job.ssh_key.as_deref(),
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
        was_test: matches!(job.op, Op::TestConnection),
    }
}

fn run_git(
    workdir: &Path,
    args: &[String],
    stdin: Option<&str>,
    ssh_key: Option<&Path>,
) -> std::io::Result<(bool, String)> {
    static RUNS: AtomicUsize = AtomicUsize::new(0);
    let state_dir = std::env::temp_dir().join(format!(
        "uredo-askpass-{}-{}",
        std::process::id(),
        RUNS.fetch_add(1, Ordering::Relaxed)
    ));
    let mut cmd = Command::new("git");
    crate::ssh::configure(&mut cmd, ssh_key, &state_dir);
    let result = spawn_git(cmd, workdir, args, stdin);
    let _ = std::fs::remove_dir_all(&state_dir);
    result
}

fn spawn_git(
    mut cmd: Command,
    workdir: &Path,
    args: &[String],
    stdin: Option<&str>,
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
        pipe.write_all(input.as_bytes())?;
    }
    let out = child.wait_with_output()?;
    let mut text = String::from_utf8_lossy(&out.stdout).into_owned();
    text.push_str(&String::from_utf8_lossy(&out.stderr));
    Ok((out.status.success(), text))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::git::Repo;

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
            assert!(run_git(&dir, &args, None, None).unwrap().0);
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
        let (ok, out) = run_git(dir, &args, None, None).unwrap();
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
}
