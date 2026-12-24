//! Branch flow: prefixes and base branches of feature, fix, hotfix and
//! release branches, and what finishing one of them runs. The settings use
//! the `gitflow.*` keys of git-flow and SourceTree.

use super::forge::Forge;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BranchKind {
    Feature,
    Fix,
    Hotfix,
    Release,
}

impl BranchKind {
    pub const ALL: [BranchKind; 4] = [
        BranchKind::Feature,
        BranchKind::Fix,
        BranchKind::Hotfix,
        BranchKind::Release,
    ];

    /// Configuration key and default value of the prefix.
    fn prefix_key(self) -> (&'static str, &'static str) {
        match self {
            BranchKind::Feature => ("gitflow.prefix.feature", "feature/"),
            BranchKind::Fix => ("gitflow.prefix.bugfix", "fix/"),
            BranchKind::Hotfix => ("gitflow.prefix.hotfix", "hotfix/"),
            BranchKind::Release => ("gitflow.prefix.release", "release/"),
        }
    }
}

/// How the user last finished a branch in this repository.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FinishMode {
    Merge,
    PullRequest,
}

const MAIN_KEY: &str = "gitflow.branch.master";
const DEVELOP_KEY: &str = "gitflow.branch.develop";
const VERSION_TAG_KEY: &str = "gitflow.prefix.versiontag";
const FINISH_KEY: &str = "uredo.finish";
const FORGE_KEY: &str = "uredo.forge";

/// Branch flow settings of a repository.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct FlowConfig {
    pub main: String,
    /// Where features start and end; same as `main` without a develop branch.
    pub develop: String,
    /// Prefixes, in the order of [`BranchKind::ALL`].
    pub prefixes: [String; 4],
    pub version_tag: String,
    pub finish: Option<FinishMode>,
    /// Hosting service, when it cannot be guessed from the URL.
    pub forge: Option<Forge>,
}

impl FlowConfig {
    /// `get` reads the git configuration, `branches` are the local branches.
    pub fn load(get: impl Fn(&str) -> Option<String>, branches: &[&str]) -> Self {
        let branch = |key: &str| get(key).filter(|b| !b.is_empty());
        let existing = |names: &[&str]| {
            names
                .iter()
                .find(|n| branches.contains(n))
                .map(|n| n.to_string())
        };
        let main = branch(MAIN_KEY)
            .or_else(|| existing(&["main", "master"]))
            .unwrap_or_else(|| "main".into());
        let develop = branch(DEVELOP_KEY)
            .or_else(|| existing(&["develop"]))
            .unwrap_or_else(|| main.clone());
        Self {
            main,
            develop,
            prefixes: BranchKind::ALL.map(|k| {
                let (key, default) = k.prefix_key();
                get(key).unwrap_or_else(|| default.into())
            }),
            version_tag: get(VERSION_TAG_KEY).unwrap_or_else(|| "v".into()),
            finish: match get(FINISH_KEY).as_deref() {
                Some("merge") => Some(FinishMode::Merge),
                Some("pr") => Some(FinishMode::PullRequest),
                _ => None,
            },
            forge: get(FORGE_KEY).and_then(|f| Forge::from_key(&f)),
        }
    }

    /// Configuration keys and values edited in the settings dialog.
    pub fn entries(&self) -> Vec<(String, String)> {
        let mut out = vec![
            (MAIN_KEY.to_owned(), self.main.clone()),
            (DEVELOP_KEY.to_owned(), self.develop.clone()),
        ];
        for (kind, prefix) in BranchKind::ALL.iter().zip(&self.prefixes) {
            out.push((kind.prefix_key().0.to_owned(), prefix.clone()));
        }
        out.push((VERSION_TAG_KEY.to_owned(), self.version_tag.clone()));
        let forge = self.forge.map_or("auto", Forge::key);
        out.push((FORGE_KEY.to_owned(), forge.to_owned()));
        out
    }

    pub fn prefix(&self, kind: BranchKind) -> &str {
        &self.prefixes[kind as usize]
    }

    /// `feature/login` from `login`. A prefix already typed is not repeated.
    pub fn full_name(&self, kind: Option<BranchKind>, name: &str) -> String {
        match kind.map(|k| self.prefix(k)) {
            Some(prefix) if !name.starts_with(prefix) => format!("{prefix}{name}"),
            _ => name.to_owned(),
        }
    }

    /// Kind of a branch and its name without the prefix.
    pub fn parse<'a>(&self, branch: &'a str) -> Option<(BranchKind, &'a str)> {
        BranchKind::ALL
            .into_iter()
            .filter(|k| !self.prefix(*k).is_empty())
            .filter_map(|k| Some((k, branch.strip_prefix(self.prefix(k))?)))
            .filter(|(_, name)| !name.is_empty())
            .min_by_key(|(_, name)| name.len())
    }

    /// The branch new branches of this kind start from.
    pub fn default_base(&self, kind: Option<BranchKind>) -> &str {
        match kind {
            Some(BranchKind::Hotfix) => &self.main,
            _ => &self.develop,
        }
    }

    /// The branches a finished branch goes to. Releases and hotfixes reach
    /// both long-lived branches, the others go back to `base`.
    pub fn targets(&self, kind: Option<BranchKind>, base: &str) -> Vec<String> {
        match kind {
            Some(BranchKind::Hotfix | BranchKind::Release) => {
                let mut targets = vec![self.main.clone()];
                if self.develop != self.main {
                    targets.push(self.develop.clone());
                }
                targets
            }
            _ => vec![base.to_owned()],
        }
    }

    /// Whether this is one of the long-lived branches, never finished.
    pub fn is_long_lived(&self, branch: &str) -> bool {
        branch == self.main || branch == self.develop
    }
}

/// Key remembering where a branch started, as git-flow does.
pub fn base_key(branch: &str) -> String {
    format!("gitflow.branch.{branch}.base")
}

fn args(list: &[&str]) -> Vec<String> {
    list.iter().map(|s| s.to_string()).collect()
}

/// A branch receiving the finished one.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Target {
    pub name: String,
    /// Pull it (fast-forward only) before merging.
    pub update: bool,
    /// `(remote, branch)` to push it to afterwards.
    pub push: Option<(String, String)>,
}

/// Merges a branch locally, then cleans up.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FinishSpec {
    pub branch: String,
    pub targets: Vec<Target>,
    pub no_ff: bool,
    /// Tag created on the first target.
    pub tag: Option<String>,
    pub delete: Option<Deletion>,
}

/// Deletes a branch whose changes are known to be in its base.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Deletion {
    pub branch: String,
    /// `(remote, branch)` to delete on the server too.
    pub remote: Option<(String, String)>,
    /// The base branch is recorded in the configuration.
    pub has_base: bool,
}

/// Deletes a branch once its pull request is merged.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CleanUpSpec {
    pub base: Target,
    pub delete: Deletion,
}

/// Pushes a branch, then opens the page creating its pull request.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PullRequestSpec {
    pub branch: String,
    pub remote: String,
    pub remote_branch: String,
    pub url: String,
}

impl Target {
    fn switch(&self) -> Vec<Vec<String>> {
        let mut cmds = vec![args(&["switch", &self.name])];
        if self.update {
            cmds.push(args(&["pull", "--ff-only"]));
        }
        cmds
    }
}

impl Deletion {
    /// `-D`: after a squash merge git cannot see that the branch is merged,
    /// and `-d` also refuses a merged branch with unpushed commits. Callers
    /// have merged the branch or checked its content.
    fn commands(&self) -> Vec<Vec<String>> {
        let mut cmds = vec![args(&["branch", "-D", &self.branch])];
        if self.has_base {
            let section = format!("gitflow.branch.{}", self.branch);
            cmds.push(args(&["config", "--remove-section", &section]));
        }
        if let Some((remote, branch)) = &self.remote {
            let refname = format!("refs/heads/{branch}");
            cmds.push(args(&["push", remote, "--delete", &refname]));
        }
        cmds
    }
}

impl FinishSpec {
    /// Nothing is deleted unless every merge and push succeeded. After a
    /// conflict, the whole sequence can be run again: merges already done
    /// are no-ops.
    pub fn commands(&self) -> Vec<Vec<String>> {
        let mut cmds = vec![args(&["config", FINISH_KEY, "merge"])];
        for (i, target) in self.targets.iter().enumerate() {
            cmds.extend(target.switch());
            let ff = if self.no_ff { "--no-ff" } else { "--ff" };
            cmds.push(args(&["merge", ff, "--no-edit", &self.branch]));
            if let (0, Some(tag)) = (i, &self.tag) {
                cmds.push(args(&["tag", "-a", tag, "-m", tag]));
            }
        }
        for (i, target) in self.targets.iter().enumerate() {
            if let Some((remote, branch)) = &target.push {
                let mut push = args(&["push", remote]);
                push.push(format!("refs/heads/{}:refs/heads/{branch}", target.name));
                if let (0, Some(tag)) = (i, &self.tag) {
                    push.push(format!("refs/tags/{tag}"));
                }
                cmds.push(push);
            }
        }
        if let Some(delete) = &self.delete {
            cmds.extend(delete.commands());
        }
        cmds
    }

    pub fn pushes_tag(&self) -> bool {
        self.tag.is_some() && self.targets.first().is_some_and(|t| t.push.is_some())
    }
}

impl CleanUpSpec {
    pub fn commands(&self) -> Vec<Vec<String>> {
        let mut cmds = self.base.switch();
        cmds.extend(self.delete.commands());
        cmds
    }
}

impl PullRequestSpec {
    pub fn commands(&self) -> Vec<Vec<String>> {
        let refspec = format!(
            "refs/heads/{}:refs/heads/{}",
            self.branch, self.remote_branch
        );
        vec![
            args(&["config", FINISH_KEY, "pr"]),
            args(&["push", "-u", &self.remote, &refspec]),
        ]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn config(entries: &[(&str, &str)], branches: &[&str]) -> FlowConfig {
        let get = |key: &str| {
            let entry = entries.iter().find(|(k, _)| *k == key);
            entry.map(|(_, v)| v.to_string())
        };
        FlowConfig::load(get, branches)
    }

    #[test]
    fn default_branches_depend_on_existing_ones() {
        let c = config(&[], &["main", "develop"]);
        assert_eq!((c.main.as_str(), c.develop.as_str()), ("main", "develop"));
        let c = config(&[], &["master", "topic"]);
        assert_eq!((c.main.as_str(), c.develop.as_str()), ("master", "master"));
        let c = config(&[("gitflow.branch.develop", "next")], &["main", "develop"]);
        assert_eq!(c.develop, "next");
    }

    #[test]
    fn names_get_the_prefix_of_their_kind() {
        let c = config(&[("gitflow.prefix.feature", "feat/")], &["main"]);
        let name = |kind, name| c.full_name(kind, name);
        assert_eq!(name(Some(BranchKind::Feature), "login"), "feat/login");
        assert_eq!(name(Some(BranchKind::Feature), "feat/login"), "feat/login");
        assert_eq!(name(Some(BranchKind::Fix), "crash"), "fix/crash");
        assert_eq!(name(None, "topic"), "topic");
    }

    #[test]
    fn kinds_come_from_the_longest_prefix() {
        let c = config(
            &[
                ("gitflow.prefix.bugfix", "feature/fix/"),
                ("gitflow.prefix.hotfix", ""),
            ],
            &["main"],
        );
        assert_eq!(c.parse("feature/x"), Some((BranchKind::Feature, "x")));
        assert_eq!(c.parse("feature/fix/x"), Some((BranchKind::Fix, "x")));
        assert_eq!(c.parse("release/1.2"), Some((BranchKind::Release, "1.2")));
        assert_eq!(c.parse("feature/"), None);
        assert_eq!(c.parse("topic"), None);
    }

    #[test]
    fn bases_and_targets() {
        let c = config(&[], &["main", "develop"]);
        assert_eq!(c.default_base(Some(BranchKind::Hotfix)), "main");
        assert_eq!(c.default_base(Some(BranchKind::Release)), "develop");
        assert_eq!(c.default_base(None), "develop");
        let targets = |kind| c.targets(kind, "base");
        assert_eq!(targets(Some(BranchKind::Hotfix)), ["main", "develop"]);
        assert_eq!(targets(Some(BranchKind::Feature)), ["base"]);
        let c = config(&[], &["main"]);
        assert_eq!(c.targets(Some(BranchKind::Release), "main"), ["main"]);
    }

    #[test]
    fn settings_round_trip() {
        let mut c = config(&[], &["main"]);
        c.prefixes[0] = "feat/".into();
        c.version_tag = String::new();
        c.forge = Some(Forge::Gitea);
        let entries = c.entries();
        let get = |key: &str| {
            let entry = entries.iter().find(|(k, _)| k == key);
            entry.map(|(_, v)| v.clone())
        };
        assert_eq!(FlowConfig::load(get, &[]), c);
    }

    fn target(name: &str, update: bool, push: bool) -> Target {
        Target {
            name: name.into(),
            update,
            push: push.then(|| ("origin".into(), name.into())),
        }
    }

    fn joined(cmds: Vec<Vec<String>>) -> Vec<String> {
        cmds.into_iter().map(|c| c.join(" ")).collect()
    }

    #[test]
    fn finish_feature_commands() {
        let mut spec = FinishSpec {
            branch: "feature/x".into(),
            targets: vec![target("develop", false, false)],
            no_ff: true,
            tag: None,
            delete: None,
        };
        assert_eq!(
            joined(spec.commands()),
            [
                "config uredo.finish merge",
                "switch develop",
                "merge --no-ff --no-edit feature/x",
            ]
        );
        spec.no_ff = false;
        spec.targets = vec![target("develop", true, true)];
        spec.delete = Some(Deletion {
            branch: "feature/x".into(),
            remote: Some(("origin".into(), "feature/x".into())),
            has_base: true,
        });
        assert_eq!(
            joined(spec.commands()),
            [
                "config uredo.finish merge",
                "switch develop",
                "pull --ff-only",
                "merge --ff --no-edit feature/x",
                "push origin refs/heads/develop:refs/heads/develop",
                "branch -D feature/x",
                "config --remove-section gitflow.branch.feature/x",
                "push origin --delete refs/heads/feature/x",
            ]
        );
    }

    #[test]
    fn finish_release_commands() {
        let spec = FinishSpec {
            branch: "release/1.2".into(),
            targets: vec![target("main", false, true), target("develop", false, true)],
            no_ff: true,
            tag: Some("v1.2".into()),
            delete: None,
        };
        assert!(spec.pushes_tag());
        assert_eq!(
            joined(spec.commands())[1..],
            [
                "switch main",
                "merge --no-ff --no-edit release/1.2",
                "tag -a v1.2 -m v1.2",
                "switch develop",
                "merge --no-ff --no-edit release/1.2",
                "push origin refs/heads/main:refs/heads/main refs/tags/v1.2",
                "push origin refs/heads/develop:refs/heads/develop",
            ]
        );
    }
}
