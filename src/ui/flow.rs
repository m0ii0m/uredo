//! Branch flow: the menu and dialogs to create a branch, finish it (local
//! merge, pull request or clean-up) and edit the prefixes.

use std::collections::HashMap;

use eframe::egui::{self, Button, RichText, Ui};
use git2::Oid;
use rust_i18n::t;

use super::dialogs::{Autofocus as _, Choice, buttons, valid_ref_name};
use super::push::{default_remote, default_remote_branch};
use crate::app::{Action, RepoTab};
use crate::git::flow::{CleanUpSpec, Deletion, FinishSpec, PullRequestSpec, Target};
use crate::git::{
    BranchInfo, BranchKind, FileState, FinishMode, FlowConfig, Forge, Op, Repo, Snapshot, forge,
};
use crate::ui::Dialog;

fn kind_name(kind: Option<BranchKind>) -> String {
    match kind {
        Some(BranchKind::Feature) => t!("flow.feature"),
        Some(BranchKind::Fix) => t!("flow.fix"),
        Some(BranchKind::Hotfix) => t!("flow.hotfix"),
        Some(BranchKind::Release) => t!("flow.release"),
        None => t!("flow.other"),
    }
    .into_owned()
}

/// Entries of the Flow button and of the Repository menu.
pub fn menu(ui: &mut Ui, tab: &RepoTab, actions: &mut Vec<Action>) {
    for (kind, label) in [
        (BranchKind::Feature, t!("flow.new_feature")),
        (BranchKind::Fix, t!("flow.new_fix")),
        (BranchKind::Hotfix, t!("flow.new_hotfix")),
        (BranchKind::Release, t!("flow.new_release")),
    ] {
        if ui.button(label).clicked() {
            let dialog = NewBranch::new(&tab.snap, None, Some(kind), "");
            actions.push(Action::Dialog(Dialog::NewBranch(dialog)));
        }
    }
    if let Some(b) = tab.current_branch()
        && !tab.snap.flow.is_long_lived(&b.name)
    {
        ui.separator();
        finish_item(ui, tab, b, actions);
    }
    ui.separator();
    if ui.button(t!("flow.settings")).clicked() {
        let dialog = FlowSettings {
            flow: tab.snap.flow.clone(),
        };
        actions.push(Action::Dialog(Dialog::FlowSettings(dialog)));
    }
}

/// "Finish <branch>…"
pub fn finish_item(ui: &mut Ui, tab: &RepoTab, b: &BranchInfo, actions: &mut Vec<Action>) {
    let item = Button::new(t!("flow.finish_named", name = b.name));
    if ui.add_enabled(b.target.is_some(), item).clicked() {
        let dialog = FinishDialog::new(&tab.repo, &tab.snap, b);
        actions.push(Action::Dialog(Dialog::Finish(Box::new(dialog))));
    }
}

pub struct NewBranch {
    flow: FlowConfig,
    kind: Option<BranchKind>,
    name: String,
    /// Start point imposed by the menu used: a branch or a commit id.
    at: Option<String>,
    /// Start point picked in the dialog; `None` means HEAD.
    start: Option<String>,
    branches: Vec<String>,
    checkout: bool,
}

impl NewBranch {
    pub fn new(snap: &Snapshot, at: Option<String>, kind: Option<BranchKind>, name: &str) -> Self {
        let mut dialog = Self {
            flow: snap.flow.clone(),
            kind: None,
            name: name.to_owned(),
            at,
            start: None,
            branches: snap
                .local_branches
                .iter()
                .filter(|b| b.target.is_some())
                .map(|b| b.name.clone())
                .collect(),
            checkout: true,
        };
        dialog.set_kind(kind);
        dialog
    }

    /// New branch in a folder of the branch list: `feature` picks the
    /// matching kind, any other folder is typed for the user.
    pub fn in_folder(snap: &Snapshot, folder: &str) -> Self {
        let prefix = format!("{folder}/");
        let kind = BranchKind::ALL
            .into_iter()
            .find(|k| snap.flow.prefix(*k) == prefix);
        let name = if kind.is_some() { "" } else { &prefix };
        Self::new(snap, None, kind, name)
    }

    fn set_kind(&mut self, kind: Option<BranchKind>) {
        self.kind = kind;
        let base = self.flow.default_base(kind);
        self.start =
            (kind.is_some() && self.branches.iter().any(|b| b == base)).then(|| base.to_owned());
    }

    fn op(&self) -> Op {
        let start = self.at.clone().or_else(|| self.start.clone());
        // Started from a commit: finished into the usual branch.
        let base = self.kind.map(|_| {
            start
                .clone()
                .filter(|s| self.branches.contains(s))
                .unwrap_or_else(|| self.flow.default_base(self.kind).to_owned())
        });
        Op::CreateBranch {
            name: self.flow.full_name(self.kind, self.name.trim()),
            at: start,
            checkout: self.checkout,
            base,
        }
    }
}

pub(super) fn show_new_branch(ui: &mut Ui, d: &mut NewBranch, actions: &mut Vec<Action>) -> Choice {
    ui.heading(t!("dialog.new_branch"));
    ui.add_space(6.0);
    egui::Grid::new("new-branch")
        .num_columns(2)
        .spacing([10.0, 6.0])
        .show(ui, |ui| {
            ui.label(t!("flow.kind"));
            let mut kind = d.kind;
            egui::ComboBox::from_id_salt("branch-kind")
                .selected_text(kind_name(kind))
                .show_ui(ui, |ui| {
                    for k in BranchKind::ALL.into_iter().map(Some).chain([None]) {
                        ui.selectable_value(&mut kind, k, kind_name(k));
                    }
                });
            if kind != d.kind {
                d.set_kind(kind);
            }
            ui.end_row();

            ui.label(t!("flow.start"));
            if let Some(at) = &d.at {
                ui.label(at.chars().take(40).collect::<String>());
            } else {
                let head = t!("flow.head");
                egui::ComboBox::from_id_salt("branch-start")
                    .selected_text(d.start.as_deref().unwrap_or(&head))
                    .show_ui(ui, |ui| {
                        ui.selectable_value(&mut d.start, None, &*head);
                        for b in &d.branches {
                            ui.selectable_value(&mut d.start, Some(b.clone()), b.as_str());
                        }
                    });
            }
            ui.end_row();
        });
    ui.add_space(4.0);
    ui.add(
        egui::TextEdit::singleline(&mut d.name)
            .hint_text(t!("dialog.branch_hint"))
            .desired_width(f32::INFINITY),
    )
    .autofocus();
    let typed = d.name.trim();
    let full = d.flow.full_name(d.kind, typed);
    let valid = !typed.is_empty() && valid_ref_name(&full);
    let taken = d.branches.contains(&full);
    if taken {
        ui.colored_label(ui.visuals().error_fg_color, t!("flow.exists", name = full));
    } else if valid || typed.is_empty() {
        ui.label(RichText::new(format!("⎇ {full}")).monospace().weak());
    } else {
        ui.colored_label(ui.visuals().error_fg_color, t!("push.invalid_name"));
    }
    ui.checkbox(&mut d.checkout, t!("dialog.switch_to_branch"));
    let choice = buttons(ui, &t!("common.create"), valid && !taken, true);
    if choice == Choice::Ok {
        actions.push(Action::Git(d.op()));
    }
    choice
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Mode {
    Merge,
    PullRequest,
    CleanUp,
}

pub struct FinishDialog {
    branch: BranchInfo,
    kind: Option<BranchKind>,
    /// Branch it goes back to, when there is a choice.
    base: String,
    mode: Mode,
    /// All its changes are already in the branches it goes to.
    contained: bool,
    /// Same, for the branches of the server.
    contained_on_server: bool,
    no_ff: bool,
    update: bool,
    push: bool,
    delete: bool,
    delete_remote: bool,
    tag: bool,
    tag_name: String,

    flow: FlowConfig,
    local: Vec<BranchInfo>,
    remote_branches: Vec<BranchInfo>,
    remotes: Vec<String>,
    remote_urls: HashMap<String, String>,
    tags: Vec<String>,
    dirty: bool,
    ongoing: bool,
}

impl FinishDialog {
    fn new(repo: &Repo, snap: &Snapshot, branch: &BranchInfo) -> Self {
        let flow = snap.flow.clone();
        let parsed = flow.parse(&branch.name);
        let kind = parsed.map(|(k, _)| k);
        let base = branch
            .base
            .clone()
            .filter(|b| *b != branch.name && snap.local_branches.iter().any(|l| l.name == *b))
            .unwrap_or_else(|| flow.default_base(kind).to_owned());
        let tags: Vec<String> = snap.tags.iter().map(|(name, _)| name.clone()).collect();
        let versioned = matches!(kind, Some(BranchKind::Hotfix | BranchKind::Release));
        let tag_name = match parsed {
            Some((_, name)) if versioned => format!("{}{name}", flow.version_tag),
            _ => String::new(),
        };
        // Untracked files do not get in the way.
        let status = &snap.status;
        let dirty = !status.staged.is_empty()
            || status
                .unstaged
                .iter()
                .any(|f| f.state != FileState::Untracked);
        let mut dialog = Self {
            branch: branch.clone(),
            kind,
            base,
            mode: Mode::Merge,
            contained: false,
            contained_on_server: false,
            no_ff: true,
            update: true,
            push: false,
            delete: true,
            delete_remote: true,
            tag: versioned && !tags.contains(&tag_name),
            tag_name,
            flow,
            local: snap.local_branches.clone(),
            remote_branches: snap.remote_branches.clone(),
            remotes: snap.remotes.clone(),
            remote_urls: snap.remote_urls.clone(),
            tags,
            dirty,
            ongoing: snap.ongoing.is_some(),
        };
        dialog.base_changed(repo);
        dialog
    }

    fn targets(&self) -> Vec<String> {
        self.flow.targets(self.kind, &self.base)
    }

    fn local(&self, name: &str) -> Option<&BranchInfo> {
        self.local.iter().find(|b| b.name == name)
    }

    fn remote_tip(&self, name: &str) -> Option<Oid> {
        let b = self.remote_branches.iter().find(|b| b.name == name)?;
        b.target
    }

    /// Chooses the mode: clean up if there is nothing left to merge, else
    /// what was done last time, else a pull request where possible.
    fn base_changed(&mut self, repo: &Repo) {
        // Commits made since the snapshot must not be lost.
        let local = repo
            .tip(&format!("refs/heads/{}", self.branch.name))
            .or(self.branch.target);
        let upstream = self.branch.upstream.as_deref().and_then(|u| {
            repo.tip(&format!("refs/remotes/{u}"))
                .or_else(|| self.remote_tip(u))
        });
        let tips: Vec<Oid> = local.into_iter().chain(upstream).collect();
        let has_all = |base: Option<Oid>| {
            base.is_some_and(|base| tips.iter().all(|tip| repo.contains_changes(base, *tip)))
        };
        let (mut contained, mut on_server) = (true, true);
        for target in self.targets() {
            let local = self.local(&target);
            let upstream = local.and_then(|b| b.upstream.as_deref());
            let pushed = has_all(upstream.and_then(|u| self.remote_tip(u)));
            on_server &= pushed;
            contained &= pushed || has_all(local.and_then(|b| b.target));
        }
        self.contained = contained;
        self.contained_on_server = on_server;
        let pull_request = self.pull_request().is_some();
        self.mode = match self.flow.finish {
            _ if self.contained => Mode::CleanUp,
            Some(FinishMode::Merge) => Mode::Merge,
            _ if pull_request => Mode::PullRequest,
            _ => Mode::Merge,
        };
    }

    /// `(remote, branch)` of the finished branch, if it is on a server.
    fn published(&self) -> Option<(String, String)> {
        let on_server = self.branch.upstream.is_some();
        self.branch.upstream_ref.clone().filter(|_| on_server)
    }

    fn pull_request(&self) -> Option<PullRequestSpec> {
        let upstream = self.branch.upstream_ref.as_ref();
        let remote = default_remote(&self.remotes, upstream.map(|u| u.0.as_str()))?;
        let remote_branch = default_remote_branch(&self.branch.name, upstream, &remote);
        let target = self.targets().swap_remove(0);
        let target_upstream = self.local(&target).and_then(|b| b.upstream_ref.as_ref());
        let base = default_remote_branch(&target, target_upstream, &remote);
        let url = self.remote_urls.get(&remote)?;
        let url = forge::pull_request_url(url, self.flow.forge, &base, &remote_branch)?;
        Some(PullRequestSpec {
            branch: self.branch.name.clone(),
            remote,
            remote_branch,
            url,
        })
    }

    fn target(&self, name: &str) -> Target {
        let local = self.local(name);
        let upstream = local.and_then(|b| b.upstream_ref.as_ref());
        let remote = default_remote(&self.remotes, upstream.map(|u| u.0.as_str()));
        Target {
            name: name.to_owned(),
            update: self.update && local.is_some_and(|b| b.upstream.is_some()),
            push: remote.filter(|_| self.push).map(|remote| {
                let branch = default_remote_branch(name, upstream, &remote);
                (remote, branch)
            }),
        }
    }

    fn deletion(&self, remote: bool) -> Deletion {
        Deletion {
            branch: self.branch.name.clone(),
            remote: self.published().filter(|_| remote),
            has_base: self.branch.base.is_some(),
        }
    }

    fn valid(&self) -> bool {
        let tag = self.tag_name.trim();
        match self.mode {
            Mode::PullRequest => self.pull_request().is_some(),
            _ if self.dirty || self.ongoing => false,
            Mode::CleanUp => true,
            Mode::Merge => {
                !self.tag
                    || (!self.tags.iter().any(|t| t == tag)
                        && !tag.is_empty()
                        && git2::Reference::is_valid_name(&format!("refs/tags/{tag}")))
            }
        }
    }

    fn op(&self) -> Option<Op> {
        let targets = self.targets();
        Some(match self.mode {
            Mode::PullRequest => Op::CreatePullRequest(self.pull_request()?),
            Mode::CleanUp => Op::CleanUpBranch(CleanUpSpec {
                base: Target {
                    push: None,
                    ..self.target(targets.last()?)
                },
                delete: self.deletion(self.contained_on_server && self.delete_remote),
            }),
            Mode::Merge => Op::FinishBranch(FinishSpec {
                branch: self.branch.name.clone(),
                targets: targets.iter().map(|t| self.target(t)).collect(),
                no_ff: self.no_ff,
                tag: self.tag.then(|| self.tag_name.trim().to_owned()),
                // Without a push, the server would lose the commits.
                delete: self
                    .delete
                    .then(|| self.deletion(self.push && self.delete_remote)),
            }),
        })
    }
}

pub(super) fn show_finish(
    ui: &mut Ui,
    d: &mut FinishDialog,
    repo: Option<&Repo>,
    actions: &mut Vec<Action>,
) -> Choice {
    ui.heading(t!("flow.finish_title", name = d.branch.name));
    ui.add_space(6.0);

    let targets = d.targets();
    ui.horizontal(|ui| {
        ui.label(t!("flow.into"));
        if matches!(d.kind, Some(BranchKind::Hotfix | BranchKind::Release)) {
            ui.strong(targets.join(" + "));
            return;
        }
        let mut base = d.base.clone();
        egui::ComboBox::from_id_salt("finish-base")
            .selected_text(base.as_str())
            .show_ui(ui, |ui| {
                for b in d.local.iter().filter(|b| b.name != d.branch.name) {
                    ui.selectable_value(&mut base, b.name.clone(), b.name.as_str());
                }
            });
        if base != d.base {
            d.base = base;
            if let Some(repo) = repo {
                d.base_changed(repo);
            }
        }
    });
    let targets = d.targets().join(" + ");
    ui.add_space(4.0);

    if d.contained {
        ui.radio_value(&mut d.mode, Mode::CleanUp, t!("flow.mode_clean_up"));
    }
    let pull_request = d.pull_request();
    ui.add_enabled_ui(pull_request.is_some(), |ui| {
        ui.radio_value(&mut d.mode, Mode::PullRequest, t!("flow.mode_pull_request"))
            .on_disabled_hover_text(t!("flow.no_pull_request"));
    });
    ui.radio_value(&mut d.mode, Mode::Merge, t!("flow.mode_merge"));
    ui.separator();

    let published = d.published().map(|(remote, b)| format!("{remote}/{b}"));
    match d.mode {
        Mode::PullRequest => {
            if let Some(pr) = &pull_request {
                let (from, to) = (&pr.branch, &pr.remote_branch);
                let line = format!("{from} → {}/{to}", pr.remote);
                ui.label(RichText::new(line).monospace());
            }
            ui.label(t!("flow.pull_request_help"));
            ui.weak(t!("flow.pull_request_after"));
        }
        Mode::CleanUp => {
            ui.label(t!(
                "flow.clean_up_help",
                name = d.branch.name,
                base = targets
            ));
            if let Some(name) = &published {
                delete_remote_box(ui, &mut d.delete_remote, d.contained_on_server, name);
            }
        }
        Mode::Merge => {
            let targets = d.targets();
            let tracked = |t: &String| d.local(t).is_some_and(|b| b.upstream.is_some());
            let can_update = targets.iter().any(tracked);
            let targets = targets.join(" + ");
            ui.checkbox(&mut d.no_ff, t!("flow.no_ff"));
            if can_update {
                ui.checkbox(&mut d.update, t!("flow.update", base = targets));
            }
            if !d.tag_name.is_empty() || d.tag {
                ui.horizontal(|ui| {
                    ui.checkbox(&mut d.tag, t!("flow.tag"));
                    ui.add_enabled(
                        d.tag,
                        egui::TextEdit::singleline(&mut d.tag_name).desired_width(140.0),
                    );
                    if d.tag && d.tags.iter().any(|t| t == d.tag_name.trim()) {
                        ui.colored_label(ui.visuals().error_fg_color, t!("flow.tag_exists"));
                    }
                });
            }
            if !d.remotes.is_empty() {
                ui.checkbox(&mut d.push, t!("flow.push", base = targets));
            }
            ui.checkbox(&mut d.delete, t!("flow.delete", name = d.branch.name));
            if let Some(name) = &published {
                delete_remote_box(ui, &mut d.delete_remote, d.delete && d.push, name);
            }
        }
    }
    if d.mode != Mode::PullRequest && (d.dirty || d.ongoing) {
        let text = if d.ongoing {
            t!("flow.ongoing")
        } else {
            t!("flow.dirty")
        };
        ui.colored_label(ui.visuals().warn_fg_color, text);
    }

    let ok = match d.mode {
        Mode::PullRequest => t!("flow.create_pull_request"),
        Mode::CleanUp => t!("flow.clean_up"),
        Mode::Merge => t!("flow.finish"),
    };
    let choice = buttons(ui, &ok, d.valid(), false);
    if choice == Choice::Ok
        && let Some(op) = d.op()
    {
        actions.push(Action::Git(op));
    }
    choice
}

/// `safe`: the server keeps the commits in another branch. Otherwise the box
/// is disabled, and shown unchecked since it has no effect.
fn delete_remote_box(ui: &mut Ui, delete: &mut bool, safe: bool, name: &str) {
    let mut checked = *delete && safe;
    let r = ui
        .add_enabled(
            safe,
            egui::Checkbox::new(&mut checked, t!("dialog.also_delete", name = name)),
        )
        .on_disabled_hover_text(t!("flow.delete_remote_needs_push"));
    if r.changed() {
        *delete = checked;
    }
}

/// Prefixes and long-lived branches of the repository.
pub struct FlowSettings {
    flow: FlowConfig,
}

pub(super) fn show_settings(
    ui: &mut Ui,
    d: &mut FlowSettings,
    actions: &mut Vec<Action>,
) -> Choice {
    ui.heading(t!("flow.settings_title"));
    ui.add_space(6.0);
    let error = ui.visuals().error_fg_color;
    let flow = &mut d.flow;
    let mut valid = true;
    egui::Grid::new("flow-settings")
        .num_columns(2)
        .spacing([10.0, 6.0])
        .show(ui, |ui| {
            let mut field = |ui: &mut Ui, label: String, value: &mut String, ok: bool| {
                ui.label(label);
                let mut edit = egui::TextEdit::singleline(value).desired_width(200.0);
                if !ok {
                    edit = edit.text_color(error);
                    valid = false;
                }
                ui.add(edit);
                ui.end_row();
            };
            let ok = valid_ref_name(&flow.main);
            field(ui, t!("flow.main_branch").into(), &mut flow.main, ok);
            let ok = valid_ref_name(&flow.develop);
            field(ui, t!("flow.develop_branch").into(), &mut flow.develop, ok);
            for (kind, prefix) in BranchKind::ALL.into_iter().zip(&mut flow.prefixes) {
                let ok = valid_ref_name(&format!("{prefix}x"));
                let label = t!("flow.prefix", kind = kind_name(Some(kind)));
                field(ui, label.into(), prefix, ok);
            }
            let ok = valid_ref_name(&format!("{}1", flow.version_tag));
            let label = t!("flow.version_tag");
            field(ui, label.into(), &mut flow.version_tag, ok);

            ui.label(t!("flow.forge"));
            let auto = t!("flow.forge_auto");
            egui::ComboBox::from_id_salt("flow-forge")
                .selected_text(flow.forge.map_or(&*auto, |f| f.name()))
                .show_ui(ui, |ui| {
                    ui.selectable_value(&mut flow.forge, None, &*auto);
                    for f in Forge::ALL {
                        ui.selectable_value(&mut flow.forge, Some(f), f.name());
                    }
                });
            ui.end_row();
        });
    ui.add_space(4.0);
    ui.weak(t!("flow.settings_help"));
    let choice = buttons(ui, &t!("common.save"), valid, true);
    if choice == Choice::Ok {
        actions.push(Action::Git(Op::SetConfig(flow.entries())));
    }
    choice
}

#[cfg(test)]
mod tests {
    use super::*;

    fn snapshot() -> Snapshot {
        let branch = |name: &str| BranchInfo {
            name: name.into(),
            is_head: false,
            upstream: None,
            upstream_ref: None,
            ahead: 0,
            behind: 0,
            target: Some(Oid::ZERO_SHA1),
            base: None,
        };
        Snapshot {
            local_branches: vec![branch("develop"), branch("main"), branch("topic")],
            flow: FlowConfig::load(|_| None, &["develop", "main"]),
            ..Default::default()
        }
    }

    fn created(d: &NewBranch) -> (String, Option<String>, Option<String>) {
        match d.op() {
            Op::CreateBranch { name, at, base, .. } => (name, at, base),
            op => panic!("{op:?}"),
        }
    }

    #[test]
    fn new_branches_remember_their_base() {
        let snap = snapshot();
        let some = |s: &str| Some(s.to_owned());
        let d = NewBranch::new(&snap, None, Some(BranchKind::Hotfix), "x");
        let main = some("main");
        assert_eq!(created(&d), ("hotfix/x".into(), main.clone(), main));
        // From another branch, then from a commit.
        let d = NewBranch::new(&snap, some("topic"), Some(BranchKind::Feature), "x");
        let topic = some("topic");
        assert_eq!(created(&d), ("feature/x".into(), topic.clone(), topic));
        let d = NewBranch::new(&snap, some("1234"), Some(BranchKind::Fix), "x");
        assert_eq!(created(&d), ("fix/x".into(), some("1234"), some("develop")));
        let d = NewBranch::new(&snap, None, None, "x");
        assert_eq!(created(&d), ("x".into(), None, None));
    }

    #[test]
    fn folders_pick_the_kind() {
        let snap = snapshot();
        let d = NewBranch::in_folder(&snap, "feature");
        assert_eq!((d.kind, d.name.as_str()), (Some(BranchKind::Feature), ""));
        let d = NewBranch::in_folder(&snap, "docs");
        assert_eq!((d.kind, d.name.as_str()), (None, "docs/"));
    }
}
