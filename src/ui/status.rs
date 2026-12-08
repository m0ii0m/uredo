use eframe::egui::{self, Align, Key, Layout, Modifiers, RichText, Ui};

use crate::app::{Action, RepoTab};
use crate::git::{FileEntry, FileState, Op};
use crate::ui::{Dialog, diff, widgets};

pub fn show(ui: &mut Ui, tab: &mut RepoTab, actions: &mut Vec<Action>) {
    egui::Panel::bottom("commit-box")
        .resizable(true)
        .default_size(150.0)
        .min_size(110.0)
        .show(ui, |ui| commit_box(ui, tab, actions));

    let files_w = (ui.available_width() * 0.38).clamp(220.0, 480.0);
    egui::Panel::left("wd-files")
        .resizable(true)
        .default_size(files_w)
        .min_size(200.0)
        .show(ui, |ui| {
            let unborn = tab.snap.head_oid.is_none();
            let half = (ui.available_height() / 2.0 - 40.0).max(60.0);

            let staged = &tab.snap.status.staged;
            ui.horizontal(|ui| {
                ui.strong(format!("Indexés ({})", staged.len()));
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if ui
                        .add_enabled(
                            !staged.is_empty(),
                            egui::Button::new("Tout désindexer").small(),
                        )
                        .clicked()
                    {
                        actions.push(Action::Git(Op::UnstageAll { unborn }));
                    }
                });
            });
            egui::ScrollArea::vertical()
                .id_salt("staged")
                .max_height(half)
                .auto_shrink([false, true])
                .show(ui, |ui| {
                    if staged.is_empty() {
                        ui.weak("Aucun fichier indexé");
                    }
                    for f in staged {
                        file_row(ui, tab, f, true, actions);
                    }
                });
            ui.separator();

            let unstaged = &tab.snap.status.unstaged;
            ui.horizontal(|ui| {
                ui.strong(format!("Non indexés ({})", unstaged.len()));
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if ui
                        .add_enabled(
                            !unstaged.is_empty(),
                            egui::Button::new("Tout indexer").small(),
                        )
                        .clicked()
                    {
                        actions.push(Action::Git(Op::StageAll));
                    }
                });
            });
            egui::ScrollArea::vertical()
                .id_salt("unstaged")
                .auto_shrink([false, false])
                .show(ui, |ui| {
                    if unstaged.is_empty() {
                        ui.weak("Copie de travail propre");
                    }
                    for f in unstaged {
                        file_row(ui, tab, f, false, actions);
                    }
                });
        });

    let title = tab.selected_wd.as_ref().map(|(staged, path)| {
        if *staged {
            format!("{path}  (indexé)")
        } else {
            path.clone()
        }
    });
    diff::show(ui, title.as_deref(), tab.wd_diff.as_ref());
}

fn file_row(ui: &mut Ui, tab: &RepoTab, f: &FileEntry, staged: bool, actions: &mut Vec<Action>) {
    let unborn = tab.snap.head_oid.is_none();
    let toggle = || {
        if staged {
            Op::Unstage {
                paths: vec![f.path.clone()],
                unborn,
            }
        } else {
            Op::Stage(vec![f.path.clone()])
        }
    };
    ui.horizontal(|ui| {
        let (icon, hint) = if staged {
            ("➖", "Désindexer")
        } else {
            ("➕", "Indexer")
        };
        if ui.small_button(icon).on_hover_text(hint).clicked() {
            actions.push(Action::Git(toggle()));
        }
        widgets::state_badge(ui, f.state);
        let selected = tab
            .selected_wd
            .as_ref()
            .is_some_and(|(s, p)| *s == staged && *p == f.path);
        let label = match &f.old_path {
            Some(old) => format!("{old} → {}", f.path),
            None => f.path.clone(),
        };
        let r = ui
            .add(egui::Button::selectable(selected, label).truncate())
            .on_hover_text(&f.path);
        if r.double_clicked() {
            actions.push(Action::Git(toggle()));
        } else if r.clicked() {
            actions.push(Action::SelectWorkdirFile {
                staged,
                path: f.path.clone(),
            });
        }
        r.context_menu(|ui| {
            if ui
                .button(if staged { "Désindexer" } else { "Indexer" })
                .clicked()
            {
                actions.push(Action::Git(toggle()));
            }
            if !staged {
                ui.separator();
                if f.state == FileState::Untracked {
                    if ui.button("Supprimer le fichier…").clicked() {
                        actions.push(Action::Dialog(Dialog::confirm(
                            "Supprimer le fichier",
                            &format!("Supprimer définitivement « {} » ?", f.path),
                            Op::DeleteUntracked(vec![f.path.clone()]),
                        )));
                    }
                } else if f.state != FileState::Conflicted
                    && ui.button("Annuler les modifications…").clicked()
                {
                    actions.push(Action::Dialog(Dialog::confirm(
                        "Annuler les modifications",
                        &format!(
                            "Les modifications non indexées de « {} » seront perdues.",
                            f.path
                        ),
                        Op::Discard(vec![f.path.clone()]),
                    )));
                }
            }
            ui.separator();
            if ui.button("Copier le chemin").clicked() {
                ui.ctx().copy_text(f.path.clone());
            }
        });
    });
}

fn commit_box(ui: &mut Ui, tab: &mut RepoTab, actions: &mut Vec<Action>) {
    ui.add_space(4.0);
    let can_commit = !tab.commit_msg.trim().is_empty()
        && (!tab.snap.status.staged.is_empty() || tab.amend || tab.snap.ongoing.is_some());

    // Keep the bottom row visible, give the rest to the message.
    let row_h = ui.spacing().interact_size.y + 8.0;
    egui::ScrollArea::vertical()
        .id_salt("commit-msg")
        .max_height((ui.available_height() - row_h).max(40.0))
        .show(ui, |ui| {
            ui.add_sized(
                [
                    ui.available_width(),
                    (ui.available_height() - 4.0).max(40.0),
                ],
                egui::TextEdit::multiline(&mut tab.commit_msg)
                    .hint_text("Message de commit (Ctrl+Entrée pour valider)")
                    .font(egui::TextStyle::Monospace),
            );
        });

    let submit_shortcut =
        ui.input_mut(|i| i.consume_key(Modifiers::COMMAND, Key::Enter)) && can_commit;
    ui.horizontal(|ui| {
        let was_amend = tab.amend;
        ui.checkbox(&mut tab.amend, "Modifier le dernier commit");
        if tab.amend
            && !was_amend
            && tab.commit_msg.trim().is_empty()
            && let Some(m) = tab.head_message()
        {
            tab.commit_msg = m.trim_end().to_owned();
        }
        if !tab.snap.remotes.is_empty() {
            ui.checkbox(&mut tab.push_after, "Pousser immédiatement");
        }
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            let btn = egui::Button::new(RichText::new("Valider").strong());
            if ui.add_enabled(can_commit, btn).clicked() || submit_shortcut {
                actions.push(Action::Git(Op::Commit {
                    message: tab.commit_msg.trim().to_owned() + "\n",
                    amend: tab.amend,
                    push: tab
                        .push_after
                        .then(|| tab.current_branch().is_some_and(|b| b.upstream.is_none())),
                }));
            }
        });
    });
}
