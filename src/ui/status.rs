use eframe::egui::{self, Align, Key, Layout, Modifiers, RichText, Ui};
use rust_i18n::t;

use crate::app::{Action, RepoTab};
use crate::git::{FileEntry, FileState, Op};
use crate::ui::{Dialog, diff, push, widgets};

/// Height always left to the files and their diff above the commit box.
const MIN_FILES_H: f32 = 160.0;
const MIN_COMMIT_BOX_H: f32 = 110.0;
const MIN_FILES_W: f32 = 200.0;

pub fn show(ui: &mut Ui, tab: &mut RepoTab, busy: bool, actions: &mut Vec<Action>) {
    egui::Panel::bottom("commit-box")
        .resizable(true)
        .default_size(150.0)
        .min_size(MIN_COMMIT_BOX_H)
        .max_size((ui.available_height() - MIN_FILES_H).max(MIN_COMMIT_BOX_H))
        .show(ui, |ui| {
            widgets::panel_contents(ui, |ui| commit_box(ui, tab, actions));
        });

    let files_w = (ui.available_width() * 0.38).clamp(220.0, 480.0);
    egui::Panel::left("wd-files")
        .resizable(true)
        .default_size(files_w)
        .min_size(MIN_FILES_W)
        .max_size((ui.available_width() - diff::MIN_WIDTH).max(MIN_FILES_W))
        .show(ui, |ui| {
            widgets::panel_contents(ui, |ui| {
                let unborn = tab.snap.head_oid.is_none();
                let half = (ui.available_height() / 2.0 - 40.0).max(60.0);

                let staged = &tab.snap.status.staged;
                ui.horizontal(|ui| {
                    ui.strong(t!("workdir.staged", count = staged.len()));
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if ui
                            .add_enabled(
                                !staged.is_empty(),
                                egui::Button::new(t!("workdir.unstage_all")).small(),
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
                            ui.weak(t!("workdir.no_staged"));
                        }
                        for f in staged {
                            file_row(ui, tab, f, true, actions);
                        }
                    });
                ui.separator();

                let unstaged = &tab.snap.status.unstaged;
                ui.horizontal(|ui| {
                    ui.strong(t!("workdir.unstaged", count = unstaged.len()));
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if ui
                            .add_enabled(
                                !unstaged.is_empty(),
                                egui::Button::new(t!("workdir.stage_all")).small(),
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
                            ui.weak(t!("workdir.clean"));
                        }
                        for f in unstaged {
                            file_row(ui, tab, f, false, actions);
                        }
                    });
            });
        });

    let title = tab.selected_wd.as_ref().map(|(staged, path)| {
        if *staged {
            t!("workdir.staged_file", path = path).into_owned()
        } else {
            path.clone()
        }
    });
    let staging = tab.selected_wd.as_ref().map(|(staged, _)| diff::Staging {
        staged: *staged,
        enabled: !busy,
        selection: &mut tab.wd_lines,
        actions,
    });
    diff::show(ui, title.as_deref(), tab.wd_diff.as_ref(), staging);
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
            ("➖", t!("workdir.unstage"))
        } else {
            ("➕", t!("workdir.stage"))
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
                .button(if staged {
                    t!("workdir.unstage")
                } else {
                    t!("workdir.stage")
                })
                .clicked()
            {
                actions.push(Action::Git(toggle()));
            }
            if !staged {
                ui.separator();
                if f.state == FileState::Untracked {
                    if ui.button(t!("workdir.delete_file")).clicked() {
                        actions.push(Action::Dialog(Dialog::confirm(
                            &t!("confirm.delete_file_title"),
                            &t!("confirm.delete_forever", name = f.path),
                            Op::DeleteUntracked(vec![f.path.clone()]),
                        )));
                    }
                } else if f.state != FileState::Conflicted
                    && ui.button(t!("workdir.discard")).clicked()
                {
                    actions.push(Action::Dialog(Dialog::confirm(
                        &t!("confirm.discard_title"),
                        &t!("confirm.discard_text", path = f.path),
                        Op::Discard(vec![f.path.clone()]),
                    )));
                }
            }
            ui.separator();
            if ui.button(t!("common.copy_path")).clicked() {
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
                    .hint_text(t!("workdir.message_hint"))
                    .font(egui::TextStyle::Monospace),
            );
        });

    let submit_shortcut =
        ui.input_mut(|i| i.consume_key(Modifiers::COMMAND, Key::Enter)) && can_commit;
    ui.horizontal(|ui| {
        let was_amend = tab.amend;
        ui.checkbox(&mut tab.amend, t!("workdir.amend"));
        if tab.amend
            && !was_amend
            && tab.commit_msg.trim().is_empty()
            && let Some(m) = tab.head_message()
        {
            tab.commit_msg = m.trim_end().to_owned();
        }
        if !tab.snap.remotes.is_empty() {
            ui.checkbox(&mut tab.push_after, t!("workdir.push_now"));
        }
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            let btn = egui::Button::new(RichText::new(t!("workdir.commit")).strong());
            if ui.add_enabled(can_commit, btn).clicked() || submit_shortcut {
                actions.push(Action::Git(Op::Commit {
                    message: tab.commit_msg.trim().to_owned() + "\n",
                    amend: tab.amend,
                    push: tab
                        .push_after
                        .then(|| push::current_branch_spec(&tab.snap, false))
                        .flatten(),
                }));
            }
        });
    });
}
