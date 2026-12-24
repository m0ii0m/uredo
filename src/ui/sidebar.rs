use std::collections::BTreeMap;

use eframe::egui::{self, RichText, Ui};
use rust_i18n::t;

use crate::app::{Action, RepoTab, View};
use crate::git::{BranchInfo, Op, split_remote_branch};
use crate::ui::push::PushDialog;
use crate::ui::tree::{Node, Tree};
use crate::ui::{Dialog, flow, flow::NewBranch, tags};

pub fn show(ui: &mut Ui, tab: &RepoTab, actions: &mut Vec<Action>) {
    egui::ScrollArea::vertical()
        .auto_shrink([false, false])
        .show(ui, |ui| {
            section_title(ui, &t!("sidebar.workspace"));
            let n = tab.snap.status.staged.len() + tab.snap.status.unstaged.len();
            let label = if n > 0 {
                format!("✏ {} ({n})", t!("sidebar.file_status"))
            } else {
                format!("✏ {}", t!("sidebar.file_status"))
            };
            if ui
                .selectable_label(tab.view == View::Status, label)
                .clicked()
            {
                actions.push(Action::SelectView(View::Status));
            }
            if ui
                .selectable_label(
                    tab.view == View::History,
                    format!("🕘 {}", t!("sidebar.history")),
                )
                .clicked()
            {
                actions.push(Action::SelectView(View::History));
            }
            ui.add_space(8.0);

            egui::CollapsingHeader::new(RichText::new(t!("sidebar.branches")).small().strong())
                .default_open(true)
                .show(ui, |ui| {
                    let branches = tab.snap.local_branches.iter();
                    Tree::new(branches.map(|b| (b.name.as_str(), b))).show(
                        ui,
                        true,
                        &mut |ui, node| match node {
                            Node::Item(label, b) => local_branch(ui, tab, label, b, actions),
                            Node::FolderMenu(path) => {
                                if ui.button(t!("sidebar.new_branch_in_folder")).clicked() {
                                    let dialog = NewBranch::in_folder(&tab.snap, path);
                                    actions.push(Action::Dialog(Dialog::NewBranch(dialog)));
                                }
                            }
                        },
                    );
                });

            egui::CollapsingHeader::new(RichText::new(t!("sidebar.remotes")).small().strong())
                .default_open(true)
                .show(ui, |ui| remotes(ui, tab, actions));

            egui::CollapsingHeader::new(RichText::new(t!("sidebar.tags")).small().strong())
                .default_open(false)
                .show(ui, |ui| {
                    if tab.snap.tags.is_empty() {
                        ui.weak(t!("tags.none"));
                    }
                    for (name, id) in &tab.snap.tags {
                        let missing_on = tab.tag_missing_on(name);
                        let text = match missing_on {
                            Some(_) => RichText::new(format!("🏷 {name}  ↑")).italics(),
                            None => RichText::new(format!("🏷 {name}")),
                        };
                        let mut r = ui.selectable_label(tab.selected_commit == Some(*id), text);
                        if let Some(remote) = missing_on {
                            r = r.on_hover_text(t!("tags.not_pushed", remote = remote));
                        }
                        if r.clicked() {
                            actions.push(Action::SelectCommit(*id));
                        }
                        r.context_menu(|ui| tags::tag_menu(ui, &tab.snap, name, actions));
                    }
                })
                .header_response
                .context_menu(|ui| tags::section_menu(ui, &tab.snap, actions));

            egui::CollapsingHeader::new(RichText::new(t!("sidebar.stashes")).small().strong())
                .default_open(true)
                .show(ui, |ui| {
                    if tab.snap.stashes.is_empty() {
                        ui.weak(t!("sidebar.no_stashes"));
                    }
                    for s in &tab.snap.stashes {
                        let r = ui.selectable_label(false, format!("📥 {}", s.message));
                        r.context_menu(|ui| {
                            if ui.button(t!("sidebar.apply")).clicked() {
                                actions.push(Action::Git(Op::StashApply(s.index)));
                            }
                            if ui.button(t!("sidebar.pop")).clicked() {
                                actions.push(Action::Git(Op::StashPop(s.index)));
                            }
                            if ui.button(t!("common.delete_ellipsis")).clicked() {
                                actions.push(Action::Dialog(Dialog::confirm(
                                    &t!("confirm.drop_stash_title"),
                                    &t!("confirm.delete_forever", name = s.message),
                                    Op::StashDrop(s.index),
                                )));
                            }
                        });
                    }
                });
        });
}

fn section_title(ui: &mut Ui, text: &str) {
    ui.label(RichText::new(text).small().strong().weak());
}

/// `label`: name inside its folder.
fn local_branch(
    ui: &mut Ui,
    tab: &RepoTab,
    label: &str,
    b: &BranchInfo,
    actions: &mut Vec<Action>,
) {
    let mut text = format!("⎇ {label}");
    if b.ahead > 0 {
        text.push_str(&format!("  ↑{}", b.ahead));
    }
    if b.behind > 0 {
        text.push_str(&format!("  ↓{}", b.behind));
    }
    let mut rich = RichText::new(text);
    if b.is_head {
        rich = rich.strong();
    }
    let selected = b.target.is_some() && tab.selected_commit == b.target;
    let mut r = ui.selectable_label(selected, rich);
    if let Some(up) = &b.upstream {
        r = r.on_hover_text(t!("sidebar.tracks", upstream = up));
    }
    if r.double_clicked() && !b.is_head {
        actions.push(Action::Git(Op::Checkout(b.name.clone())));
    } else if r.clicked()
        && let Some(t) = b.target
    {
        actions.push(Action::SelectCommit(t));
    }
    let current = tab.snap.head.clone().unwrap_or_else(|| "HEAD".into());
    r.context_menu(|ui| {
        if !b.is_head {
            if ui.button(t!("common.checkout")).clicked() {
                actions.push(Action::Git(Op::Checkout(b.name.clone())));
            }
            if ui
                .button(t!("sidebar.merge_into", branch = b.name, current = current))
                .clicked()
            {
                actions.push(Action::Git(Op::Merge(b.name.clone())));
            }
            if ui
                .button(t!(
                    "sidebar.rebase_onto",
                    current = current,
                    branch = b.name
                ))
                .clicked()
            {
                actions.push(Action::Dialog(Dialog::confirm(
                    &t!("confirm.rebase_title"),
                    &t!("confirm.rebase_text", current = current, target = b.name),
                    Op::Rebase(b.name.clone()),
                )));
            }
        } else if b.upstream.is_some() || !tab.snap.remotes.is_empty() {
            if ui.button(t!("common.pull")).clicked() {
                actions.push(Action::Git(Op::Pull));
            }
            if ui
                .add_enabled(
                    !tab.snap.remotes.is_empty(),
                    egui::Button::new(t!("sidebar.push")),
                )
                .clicked()
            {
                actions.push(Action::Dialog(Dialog::Push(PushDialog::new(
                    &tab.snap,
                    Some(&b.name),
                ))));
            }
        }
        ui.separator();
        if ui.button(t!("sidebar.new_branch_here")).clicked() {
            actions.push(Action::Dialog(Dialog::new_branch(
                &tab.snap,
                Some(b.name.clone()),
            )));
        }
        if !tab.snap.flow.is_long_lived(&b.name) {
            flow::finish_item(ui, tab, b, actions);
        }
        if ui.button(t!("common.copy_name")).clicked() {
            ui.ctx().copy_text(b.name.clone());
        }
        if !b.is_head {
            ui.separator();
            if ui.button(t!("common.delete_ellipsis")).clicked() {
                actions.push(Action::Dialog(Dialog::delete_branch(
                    b,
                    tab.repo.merged_into_head(b),
                )));
            }
        }
    });
}

fn remotes(ui: &mut Ui, tab: &RepoTab, actions: &mut Vec<Action>) {
    if tab.snap.remotes.is_empty() {
        ui.weak(t!("sidebar.no_remotes"));
        return;
    }
    // Remote → its branches, with their name on that remote.
    let mut by_remote: BTreeMap<&str, Vec<(&str, &BranchInfo)>> = BTreeMap::new();
    for r in &tab.snap.remotes {
        by_remote.entry(r.as_str()).or_default();
    }
    for b in &tab.snap.remote_branches {
        // Fall back to the first slash for the branches of a removed remote.
        let (remote, short) = split_remote_branch(&b.name, &tab.snap.remotes)
            .or_else(|| b.name.split_once('/'))
            .unwrap_or(("", &b.name));
        by_remote.entry(remote).or_default().push((short, b));
    }
    for (remote, branches) in by_remote {
        egui::CollapsingHeader::new(format!("☁ {remote}"))
            .id_salt(("remote", remote))
            .default_open(true)
            .show(ui, |ui| {
                Tree::new(branches).show(ui, false, &mut |ui, node| {
                    if let Node::Item(label, b) = node {
                        remote_branch(ui, tab, remote, label, b, actions);
                    }
                });
            });
    }
}

/// `label`: name inside its folder.
fn remote_branch(
    ui: &mut Ui,
    tab: &RepoTab,
    remote: &str,
    label: &str,
    b: &BranchInfo,
    actions: &mut Vec<Action>,
) {
    let short = b
        .name
        .strip_prefix(remote)
        .map_or(b.name.as_str(), |n| n.trim_start_matches('/'));
    let selected = b.target.is_some() && tab.selected_commit == b.target;
    let r = ui.selectable_label(selected, label);
    let local_exists = tab.snap.local_branches.iter().any(|l| l.name == short);
    let checkout = if local_exists {
        Op::Checkout(short.to_owned())
    } else {
        Op::CheckoutRemote(b.name.clone())
    };
    if r.double_clicked() {
        actions.push(Action::Git(checkout.clone()));
    } else if r.clicked()
        && let Some(t) = b.target
    {
        actions.push(Action::SelectCommit(t));
    }
    r.context_menu(|ui| {
        if ui.button(t!("common.checkout")).clicked() {
            actions.push(Action::Git(checkout.clone()));
        }
        if ui.button(t!("sidebar.merge_into_current")).clicked() {
            actions.push(Action::Git(Op::Merge(b.name.clone())));
        }
        if ui.button(t!("common.copy_name")).clicked() {
            ui.ctx().copy_text(b.name.clone());
        }
        if tab.snap.remotes.iter().any(|r| r == remote) {
            ui.separator();
            if ui
                .button(t!("sidebar.delete_named", name = b.name))
                .clicked()
            {
                actions.push(Action::Dialog(Dialog::confirm(
                    &t!("confirm.delete_remote_branch_title"),
                    &t!(
                        "confirm.delete_remote_branch_text",
                        branch = short,
                        remote = remote
                    ),
                    Op::DeleteRemoteBranch {
                        remote: remote.to_owned(),
                        branch: short.to_owned(),
                    },
                )));
            }
        }
    });
}
