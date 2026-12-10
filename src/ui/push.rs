//! The Push dialog: which local branches go to which remote branches.

use eframe::egui::{self, RichText, Ui};
use git2::Oid;
use rust_i18n::t;

use super::dialogs::{Choice, buttons, valid_ref_name};
use crate::app::Action;
use crate::git::{Op, PushBranch, PushSpec, Repo, Snapshot};

pub struct PushDialog {
    remotes: Vec<String>,
    remote: String,
    rows: Vec<Row>,
    tags: bool,
    force: bool,
}

struct Row {
    local: String,
    target: Option<Oid>,
    /// `(remote, branch)` the local branch tracks.
    upstream: Option<(String, String)>,
    push: bool,
    remote_branch: String,
    /// The remote branch was typed by hand: keep it when the remote changes.
    edited: bool,
    track: bool,
    /// Comparison with the remote branch, cached with the `(remote, branch)`
    /// it was computed for.
    state: Option<((String, String), RowState)>,
}

#[derive(Clone, Copy)]
enum RowState {
    /// The branch is unborn: nothing to compare.
    Unknown,
    /// The remote branch does not exist yet.
    New,
    Compared {
        ahead: usize,
        behind: usize,
    },
}

/// Remote proposed by default: the one of the upstream, else `origin`, else the first.
pub fn default_remote(remotes: &[String], upstream_remote: Option<&str>) -> Option<String> {
    upstream_remote
        .filter(|u| remotes.iter().any(|r| r == u))
        .or_else(|| remotes.iter().find(|r| *r == "origin").map(String::as_str))
        .or_else(|| remotes.first().map(String::as_str))
        .map(str::to_owned)
}

/// Remote branch proposed for `local`: its upstream if it lives on `remote`,
/// else the same name.
pub fn default_remote_branch(
    local: &str,
    upstream: Option<&(String, String)>,
    remote: &str,
) -> String {
    match upstream {
        Some((r, b)) if r == remote => b.clone(),
        _ => local.to_owned(),
    }
}

/// Push of the current branch to its default destination, as the dialog
/// would propose it. `None` when detached or without any remote.
pub fn current_branch_spec(snap: &Snapshot, force: bool) -> Option<PushSpec> {
    let branch = snap.local_branches.iter().find(|b| b.is_head)?;
    let upstream = branch.upstream_ref.as_ref();
    let remote = default_remote(&snap.remotes, upstream.map(|u| u.0.as_str()))?;
    Some(PushSpec {
        branches: vec![PushBranch {
            local: branch.name.clone(),
            remote_branch: default_remote_branch(&branch.name, upstream, &remote),
            track: upstream.is_none(),
        }],
        remote,
        tags: false,
        force,
    })
}

impl PushDialog {
    /// `selected`: the branch checked by default (usually the current one).
    pub fn new(snap: &Snapshot, selected: Option<&str>) -> Self {
        let upstream_remote = snap
            .local_branches
            .iter()
            .find(|b| Some(b.name.as_str()) == selected)
            .and_then(|b| b.upstream_ref.as_ref())
            .map(|u| u.0.as_str());
        let remote = default_remote(&snap.remotes, upstream_remote).unwrap_or_default();
        let rows = snap
            .local_branches
            .iter()
            .map(|b| Row {
                local: b.name.clone(),
                target: b.target,
                push: Some(b.name.as_str()) == selected,
                remote_branch: default_remote_branch(&b.name, b.upstream_ref.as_ref(), &remote),
                edited: false,
                track: b.upstream_ref.is_none(),
                upstream: b.upstream_ref.clone(),
                state: None,
            })
            .collect();
        Self {
            remotes: snap.remotes.clone(),
            remote,
            rows,
            tags: false,
            force: false,
        }
    }

    fn spec(&self) -> PushSpec {
        PushSpec {
            remote: self.remote.clone(),
            branches: self
                .rows
                .iter()
                .filter(|r| r.push)
                .map(|r| PushBranch {
                    local: r.local.clone(),
                    remote_branch: r.remote_branch.trim().to_owned(),
                    track: r.track,
                })
                .collect(),
            tags: self.tags,
            force: self.force,
        }
    }

    fn valid(&self) -> bool {
        !self.remote.is_empty()
            && (self.tags || self.rows.iter().any(|r| r.push))
            && self
                .rows
                .iter()
                .filter(|r| r.push)
                .all(|r| valid_ref_name(r.remote_branch.trim()))
    }

    fn set_remote(&mut self, remote: String) {
        for row in self.rows.iter_mut().filter(|r| !r.edited) {
            row.remote_branch = default_remote_branch(&row.local, row.upstream.as_ref(), &remote);
        }
        self.remote = remote;
    }
}

impl Row {
    fn state(&mut self, repo: &Repo, remote: &str) -> RowState {
        let key = (remote.to_owned(), self.remote_branch.trim().to_owned());
        if let Some((k, state)) = &self.state
            && *k == key
        {
            return *state;
        }
        let state = match self.target {
            None => RowState::Unknown,
            Some(oid) => match repo.compare_with_remote(oid, &key.0, &key.1) {
                None => RowState::New,
                Some((ahead, behind)) => RowState::Compared { ahead, behind },
            },
        };
        self.state = Some((key, state));
        state
    }
}

pub(super) fn show(
    ui: &mut Ui,
    d: &mut PushDialog,
    repo: Option<&Repo>,
    actions: &mut Vec<Action>,
) -> Choice {
    ui.heading(t!("push.title"));
    ui.add_space(6.0);

    ui.horizontal(|ui| {
        ui.label(t!("push.remote"));
        let mut remote = d.remote.clone();
        egui::ComboBox::from_id_salt("push-remote")
            .selected_text(remote.as_str())
            .show_ui(ui, |ui| {
                for r in &d.remotes {
                    ui.selectable_value(&mut remote, r.clone(), r.as_str());
                }
            });
        if remote != d.remote {
            d.set_remote(remote);
        }
    });
    ui.add_space(6.0);

    let error = ui.visuals().error_fg_color;
    let warn = ui.visuals().warn_fg_color;
    egui::ScrollArea::vertical()
        .max_height(260.0)
        .auto_shrink([false, true])
        .show(ui, |ui| {
            egui::Grid::new("push-branches")
                .num_columns(6)
                .striped(true)
                .spacing([10.0, 4.0])
                .show(ui, |ui| {
                    let mut all = !d.rows.is_empty() && d.rows.iter().all(|r| r.push);
                    if ui
                        .checkbox(&mut all, "")
                        .on_hover_text(t!("push.check_all"))
                        .changed()
                    {
                        d.rows.iter_mut().for_each(|r| r.push = all);
                    }
                    ui.strong(t!("push.local_branch"));
                    ui.label("");
                    ui.strong(t!("push.remote_branch"));
                    ui.strong(t!("push.track"))
                        .on_hover_text(t!("push.track_hint"));
                    ui.strong(t!("push.state"));
                    ui.end_row();

                    let force = d.force;
                    for row in &mut d.rows {
                        ui.checkbox(&mut row.push, "");
                        ui.label(row.local.as_str());
                        ui.label("→");
                        let valid = valid_ref_name(row.remote_branch.trim());
                        let mut edit =
                            egui::TextEdit::singleline(&mut row.remote_branch).desired_width(200.0);
                        if !valid {
                            edit = edit.text_color(error);
                        }
                        if ui.add(edit).changed() {
                            row.edited = true;
                        }
                        ui.checkbox(&mut row.track, "");
                        if !valid {
                            ui.colored_label(error, t!("push.invalid_name"));
                        } else if let Some(repo) = repo {
                            match row.state(repo, &d.remote) {
                                RowState::Unknown => {
                                    ui.weak("—");
                                }
                                RowState::New => {
                                    ui.label(t!("push.new_branch"));
                                }
                                RowState::Compared {
                                    ahead: 0,
                                    behind: 0,
                                } => {
                                    ui.weak(t!("push.up_to_date"));
                                }
                                RowState::Compared { ahead, behind: 0 } => {
                                    ui.label(format!("↑{ahead}"));
                                }
                                RowState::Compared { ahead, behind } => {
                                    let arrows = if ahead > 0 {
                                        format!("↑{ahead} ↓{behind}")
                                    } else {
                                        format!("↓{behind}")
                                    };
                                    if force {
                                        ui.colored_label(
                                            error,
                                            t!("push.overwritten", arrows = arrows),
                                        );
                                    } else {
                                        ui.colored_label(
                                            warn,
                                            t!("push.rejected", arrows = arrows),
                                        );
                                    }
                                }
                            }
                        } else {
                            ui.label("");
                        }
                        ui.end_row();
                    }
                });
        });

    ui.add_space(6.0);
    let spec = d.spec();
    if spec.branches.is_empty() && !spec.tags {
        ui.weak(t!("push.nothing"));
    }
    for b in &spec.branches {
        let mut line = format!("{} → {}/{}", b.local, spec.remote, b.remote_branch);
        if b.track {
            line.push_str(&format!("  ({})", t!("push.tracking")));
        }
        ui.label(RichText::new(line).monospace());
    }
    if spec.tags {
        ui.label(RichText::new(t!("op.push_tags", remote = spec.remote)).monospace());
    }

    ui.add_space(6.0);
    ui.checkbox(&mut d.tags, t!("push.all_tags"));
    ui.checkbox(&mut d.force, t!("push.force"));
    if d.force {
        ui.colored_label(error, t!("push.force_warning"));
    }

    let choice = buttons(ui, &t!("common.push"), d.valid(), true);
    if choice == Choice::Ok {
        actions.push(Action::Git(Op::Push(d.spec())));
    }
    choice
}

#[cfg(test)]
mod tests {
    use super::*;

    fn remotes(names: &[&str]) -> Vec<String> {
        names.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn default_remote_prefers_upstream_then_origin() {
        let r = remotes(&["backup", "origin", "upstream"]);
        assert_eq!(
            default_remote(&r, Some("upstream")).as_deref(),
            Some("upstream")
        );
        assert_eq!(default_remote(&r, None).as_deref(), Some("origin"));
        // An upstream on a remote that no longer exists is ignored.
        assert_eq!(default_remote(&r, Some("gone")).as_deref(), Some("origin"));
        let r = remotes(&["backup", "github"]);
        assert_eq!(default_remote(&r, None).as_deref(), Some("backup"));
        assert_eq!(default_remote(&[], Some("origin")), None);
    }

    #[test]
    fn default_remote_branch_follows_upstream_on_same_remote() {
        let up = ("origin".to_owned(), "develop".to_owned());
        assert_eq!(default_remote_branch("dev", Some(&up), "origin"), "develop");
        assert_eq!(default_remote_branch("dev", Some(&up), "backup"), "dev");
        assert_eq!(default_remote_branch("dev", None, "origin"), "dev");
    }
}
