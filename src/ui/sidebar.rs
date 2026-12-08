use std::collections::BTreeMap;

use eframe::egui::{self, RichText, Ui};

use crate::app::{Action, RepoTab, View};
use crate::git::{BranchInfo, Op};
use crate::ui::Dialog;

pub fn show(ui: &mut Ui, tab: &RepoTab, actions: &mut Vec<Action>) {
    egui::ScrollArea::vertical()
        .auto_shrink([false, false])
        .show(ui, |ui| {
            section_title(ui, "ESPACE DE TRAVAIL");
            let n = tab.snap.status.staged.len() + tab.snap.status.unstaged.len();
            let label = if n > 0 {
                format!("✏ Fichiers modifiés ({n})")
            } else {
                "✏ Fichiers modifiés".to_owned()
            };
            if ui
                .selectable_label(tab.view == View::Status, label)
                .clicked()
            {
                actions.push(Action::SelectView(View::Status));
            }
            if ui
                .selectable_label(tab.view == View::History, "🕘 Historique")
                .clicked()
            {
                actions.push(Action::SelectView(View::History));
            }
            ui.add_space(8.0);

            egui::CollapsingHeader::new(RichText::new("BRANCHES").small().strong())
                .default_open(true)
                .show(ui, |ui| {
                    for b in &tab.snap.local_branches {
                        local_branch(ui, tab, b, actions);
                    }
                });

            egui::CollapsingHeader::new(RichText::new("DISTANTS").small().strong())
                .default_open(true)
                .show(ui, |ui| remotes(ui, tab, actions));

            egui::CollapsingHeader::new(RichText::new("TAGS").small().strong())
                .default_open(false)
                .show(ui, |ui| {
                    for (name, id) in &tab.snap.tags {
                        let r = ui.selectable_label(
                            tab.selected_commit == Some(*id),
                            format!("🏷 {name}"),
                        );
                        if r.clicked() {
                            actions.push(Action::SelectCommit(*id));
                        }
                        r.context_menu(|ui| {
                            if ui.button("Checkout").clicked() {
                                actions.push(Action::Git(Op::CheckoutCommit(name.clone())));
                            }
                            if ui.button("Supprimer le tag…").clicked() {
                                actions.push(Action::Dialog(Dialog::confirm(
                                    "Supprimer le tag",
                                    &format!("Supprimer le tag local « {name} » ?"),
                                    Op::DeleteTag(name.clone()),
                                )));
                            }
                        });
                    }
                });

            egui::CollapsingHeader::new(RichText::new("REMISES").small().strong())
                .default_open(true)
                .show(ui, |ui| {
                    if tab.snap.stashes.is_empty() {
                        ui.weak("Aucune remise");
                    }
                    for s in &tab.snap.stashes {
                        let r = ui.selectable_label(false, format!("📥 {}", s.message));
                        r.context_menu(|ui| {
                            if ui.button("Appliquer").clicked() {
                                actions.push(Action::Git(Op::StashApply(s.index)));
                            }
                            if ui.button("Appliquer et supprimer (pop)").clicked() {
                                actions.push(Action::Git(Op::StashPop(s.index)));
                            }
                            if ui.button("Supprimer…").clicked() {
                                actions.push(Action::Dialog(Dialog::confirm(
                                    "Supprimer la remise",
                                    &format!("Supprimer définitivement « {} » ?", s.message),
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

fn local_branch(ui: &mut Ui, tab: &RepoTab, b: &BranchInfo, actions: &mut Vec<Action>) {
    let mut text = format!("⎇ {}", b.name);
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
        r = r.on_hover_text(format!("Suit {up}"));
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
            if ui.button("Checkout").clicked() {
                actions.push(Action::Git(Op::Checkout(b.name.clone())));
            }
            if ui
                .button(format!("Fusionner {} dans {current}", b.name))
                .clicked()
            {
                actions.push(Action::Git(Op::Merge(b.name.clone())));
            }
            if ui
                .button(format!("Rebaser {current} sur {}…", b.name))
                .clicked()
            {
                actions.push(Action::Dialog(Dialog::confirm(
                    "Rebase",
                    &format!("Rejouer les commits de {current} au-dessus de {} ?", b.name),
                    Op::Rebase(b.name.clone()),
                )));
            }
        } else if b.upstream.is_some() || !tab.snap.remotes.is_empty() {
            if ui.button("Pull").clicked() {
                actions.push(Action::Git(Op::Pull));
            }
            if ui.button("Push").clicked() {
                actions.push(Action::Git(Op::Push {
                    set_upstream: b.upstream.is_none(),
                    force: false,
                }));
            }
        }
        ui.separator();
        if ui.button("Nouvelle branche à partir d'ici…").clicked() {
            actions.push(Action::Dialog(Dialog::create_branch(Some(b.name.clone()))));
        }
        if ui.button("Copier le nom").clicked() {
            ui.ctx().copy_text(b.name.clone());
        }
        if !b.is_head {
            ui.separator();
            if ui.button("Supprimer…").clicked() {
                actions.push(Action::Dialog(Dialog::DeleteBranch {
                    name: b.name.clone(),
                    force: false,
                }));
            }
        }
    });
}

fn remotes(ui: &mut Ui, tab: &RepoTab, actions: &mut Vec<Action>) {
    if tab.snap.remotes.is_empty() {
        ui.weak("Aucun dépôt distant");
        return;
    }
    let mut by_remote: BTreeMap<&str, Vec<&BranchInfo>> = BTreeMap::new();
    for r in &tab.snap.remotes {
        by_remote.entry(r.as_str()).or_default();
    }
    for b in &tab.snap.remote_branches {
        let remote = b.name.split('/').next().unwrap_or("");
        by_remote.entry(remote).or_default().push(b);
    }
    for (remote, branches) in by_remote {
        egui::CollapsingHeader::new(format!("☁ {remote}"))
            .id_salt(("remote", remote))
            .default_open(true)
            .show(ui, |ui| {
                for b in branches {
                    let short = b
                        .name
                        .strip_prefix(&format!("{remote}/"))
                        .unwrap_or(&b.name);
                    let selected = b.target.is_some() && tab.selected_commit == b.target;
                    let r = ui.selectable_label(selected, short);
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
                        if ui.button("Checkout").clicked() {
                            actions.push(Action::Git(checkout.clone()));
                        }
                        if ui.button("Fusionner dans la branche courante").clicked() {
                            actions.push(Action::Git(Op::Merge(b.name.clone())));
                        }
                        if ui.button("Copier le nom").clicked() {
                            ui.ctx().copy_text(b.name.clone());
                        }
                    });
                }
            });
    }
}
