use std::path::PathBuf;

use eframe::egui::{self, Align, Key, Layout, RichText, Ui};

use crate::app::Action;
use crate::git::Op;

pub enum Dialog {
    CreateBranch {
        /// Start point (branch name or commit id); `None` means HEAD.
        at: Option<String>,
        name: String,
        checkout: bool,
    },
    DeleteBranch {
        name: String,
        force: bool,
    },
    CreateTag {
        at: String,
        name: String,
        message: String,
    },
    Stash {
        message: String,
        include_untracked: bool,
    },
    Clone {
        url: String,
        parent: String,
        name: String,
        /// The name was edited by hand: stop deriving it from the URL.
        name_edited: bool,
    },
    Confirm {
        title: String,
        text: String,
        op: Op,
    },
    Error {
        title: String,
        text: String,
    },
    About,
}

impl Dialog {
    pub fn create_branch(at: Option<String>) -> Self {
        Dialog::CreateBranch {
            at,
            name: String::new(),
            checkout: true,
        }
    }

    pub fn confirm(title: &str, text: &str, op: Op) -> Self {
        Dialog::Confirm {
            title: title.to_owned(),
            text: text.to_owned(),
            op,
        }
    }

    pub fn clone_repo() -> Self {
        let parent = std::env::var_os("HOME")
            .map(PathBuf::from)
            .unwrap_or_default()
            .display()
            .to_string();
        Dialog::Clone {
            url: String::new(),
            parent,
            name: String::new(),
            name_edited: false,
        }
    }
}

trait Autofocus {
    fn autofocus(self);
}

impl Autofocus for egui::Response {
    /// Gives the keyboard focus to this widget when nothing else has it,
    /// i.e. when the dialog opens.
    fn autofocus(self) {
        if self.ctx.memory(|m| m.focused().is_none()) {
            self.request_focus();
        }
    }
}

/// Outcome of the buttons row.
#[derive(PartialEq)]
enum Choice {
    None,
    Ok,
    Cancel,
}

/// `enter_submits` must be false while the user types in a multi-line field.
fn buttons(ui: &mut Ui, ok_label: &str, ok_enabled: bool, enter_submits: bool) -> Choice {
    ui.add_space(8.0);
    let mut choice = Choice::None;
    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
        if ui
            .add_enabled(
                ok_enabled,
                egui::Button::new(RichText::new(ok_label).strong()),
            )
            .clicked()
        {
            choice = Choice::Ok;
        }
        if ui.button("Annuler").clicked() {
            choice = Choice::Cancel;
        }
    });
    if ok_enabled && enter_submits && ui.input(|i| i.key_pressed(Key::Enter)) {
        choice = Choice::Ok;
    }
    choice
}

fn valid_ref_name(name: &str) -> bool {
    !name.is_empty() && git2::Reference::is_valid_name(&format!("refs/heads/{name}"))
}

/// Draws the dialog. Returns `false` once it must be closed.
pub fn show(ctx: &egui::Context, dialog: &mut Dialog, actions: &mut Vec<Action>) -> bool {
    let mut open = true;
    let modal = egui::Modal::new(egui::Id::unique("uredo-dialog")).show(ctx, |ui| {
        ui.set_width(420.0);
        let choice = match dialog {
            Dialog::CreateBranch { at, name, checkout } => {
                ui.heading("Nouvelle branche");
                ui.add_space(6.0);
                if let Some(at) = at {
                    ui.label(format!("À partir de : {}", &at[..at.len().min(40)]));
                } else {
                    ui.label("À partir du commit courant (HEAD)");
                }
                ui.add(
                    egui::TextEdit::singleline(name)
                        .hint_text("nom-de-la-branche")
                        .desired_width(f32::INFINITY),
                )
                .autofocus();
                ui.checkbox(checkout, "Basculer sur la nouvelle branche");
                let ok = buttons(ui, "Créer", valid_ref_name(name.trim()), true);
                if ok == Choice::Ok {
                    actions.push(Action::Git(Op::CreateBranch {
                        name: name.trim().to_owned(),
                        at: at.clone(),
                        checkout: *checkout,
                    }));
                }
                ok
            }
            Dialog::DeleteBranch { name, force } => {
                ui.heading("Supprimer la branche");
                ui.add_space(6.0);
                ui.label(format!("Supprimer la branche locale « {name} » ?"));
                ui.checkbox(force, "Forcer (même si elle n'est pas fusionnée)");
                let ok = buttons(ui, "Supprimer", true, false);
                if ok == Choice::Ok {
                    actions.push(Action::Git(Op::DeleteBranch {
                        name: name.clone(),
                        force: *force,
                    }));
                }
                ok
            }
            Dialog::CreateTag { at, name, message } => {
                ui.heading("Nouveau tag");
                ui.add_space(6.0);
                ui.label(format!("Sur le commit {}", &at[..at.len().min(10)]));
                ui.add(
                    egui::TextEdit::singleline(name)
                        .hint_text("v1.0.0")
                        .desired_width(f32::INFINITY),
                )
                .autofocus();
                let typing_message = ui
                    .add(
                        egui::TextEdit::multiline(message)
                            .hint_text("Message (optionnel : crée un tag annoté)")
                            .desired_rows(3)
                            .desired_width(f32::INFINITY),
                    )
                    .has_focus();
                let valid = !name.trim().is_empty()
                    && git2::Reference::is_valid_name(&format!("refs/tags/{}", name.trim()));
                let ok = buttons(ui, "Créer", valid, !typing_message);
                if ok == Choice::Ok {
                    let m = message.trim();
                    actions.push(Action::Git(Op::CreateTag {
                        name: name.trim().to_owned(),
                        at: at.clone(),
                        message: (!m.is_empty()).then(|| m.to_owned()),
                    }));
                }
                ok
            }
            Dialog::Stash {
                message,
                include_untracked,
            } => {
                ui.heading("Remiser les modifications");
                ui.add_space(6.0);
                ui.add(
                    egui::TextEdit::singleline(message)
                        .hint_text("Description (optionnelle)")
                        .desired_width(f32::INFINITY),
                )
                .autofocus();
                ui.checkbox(include_untracked, "Inclure les fichiers non suivis");
                let ok = buttons(ui, "Remiser", true, true);
                if ok == Choice::Ok {
                    actions.push(Action::Git(Op::StashPush {
                        message: message.trim().to_owned(),
                        include_untracked: *include_untracked,
                    }));
                }
                ok
            }
            Dialog::Clone {
                url,
                parent,
                name,
                name_edited,
            } => {
                ui.heading("Cloner un dépôt");
                ui.add_space(6.0);
                ui.label("URL source");
                let r = ui.add(
                    egui::TextEdit::singleline(url)
                        .hint_text("https://… ou git@…")
                        .desired_width(f32::INFINITY),
                );
                if r.changed() && !*name_edited {
                    *name = repo_name_from_url(url);
                }
                ui.label("Dossier parent");
                ui.horizontal(|ui| {
                    ui.add(egui::TextEdit::singleline(parent).desired_width(320.0));
                    if ui.button("…").clicked()
                        && let Some(p) = rfd::FileDialog::new().pick_folder()
                    {
                        *parent = p.display().to_string();
                    }
                });
                ui.label("Nom du dossier");
                if ui
                    .add(egui::TextEdit::singleline(name).desired_width(f32::INFINITY))
                    .changed()
                {
                    *name_edited = true;
                }
                let dest = PathBuf::from(parent.trim()).join(name.trim());
                let valid = !url.trim().is_empty() && !name.trim().is_empty() && !dest.exists();
                if dest.exists() && !name.trim().is_empty() {
                    ui.colored_label(ui.visuals().error_fg_color, "Ce dossier existe déjà.");
                }
                let ok = buttons(ui, "Cloner", valid, true);
                if ok == Choice::Ok {
                    actions.push(Action::Git(Op::Clone {
                        url: url.trim().to_owned(),
                        dest,
                    }));
                }
                ok
            }
            Dialog::Confirm { title, text, op } => {
                ui.heading(title.as_str());
                ui.add_space(6.0);
                ui.label(text.as_str());
                let ok = buttons(ui, "Confirmer", true, false);
                if ok == Choice::Ok {
                    actions.push(Action::Git(op.clone()));
                }
                ok
            }
            Dialog::About => {
                ui.vertical_centered(|ui| {
                    ui.heading(RichText::new("uredo").strong());
                    ui.label(format!("Version {}", env!("CARGO_PKG_VERSION")));
                    ui.add_space(6.0);
                    ui.label("Un client Git graphique, libre et écrit en Rust.");
                    ui.label("Licence GPL-3.0-or-later");
                    ui.hyperlink(env!("CARGO_PKG_REPOSITORY"));
                });
                ui.add_space(8.0);
                let mut c = Choice::None;
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if ui.button("Fermer").clicked() {
                        c = Choice::Cancel;
                    }
                });
                if ui.input(|i| i.key_pressed(Key::Enter)) {
                    c = Choice::Cancel;
                }
                c
            }
            Dialog::Error { title, text } => {
                ui.heading(RichText::new(title.as_str()).color(ui.visuals().error_fg_color));
                ui.add_space(6.0);
                egui::ScrollArea::vertical()
                    .max_height(300.0)
                    .show(ui, |ui| {
                        ui.add(
                            egui::Label::new(RichText::new(text.as_str()).monospace())
                                .selectable(true),
                        );
                    });
                ui.add_space(8.0);
                let mut c = Choice::None;
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if ui.button("Fermer").clicked() {
                        c = Choice::Cancel;
                    }
                    if ui.button("Copier").clicked() {
                        ui.ctx().copy_text(text.clone());
                    }
                });
                if ui.input(|i| i.key_pressed(Key::Enter)) {
                    c = Choice::Cancel;
                }
                c
            }
        };
        if choice != Choice::None {
            open = false;
        }
    });
    if modal.should_close() {
        open = false;
    }
    open
}

fn repo_name_from_url(url: &str) -> String {
    url.trim()
        .trim_end_matches('/')
        .rsplit(['/', ':'])
        .next()
        .unwrap_or("")
        .trim_end_matches(".git")
        .to_owned()
}

#[cfg(test)]
mod tests {
    use super::repo_name_from_url;

    #[test]
    fn derives_folder_name_from_url() {
        assert_eq!(repo_name_from_url("https://github.com/a/b.git"), "b");
        assert_eq!(repo_name_from_url("git@github.com:a/uredo.git"), "uredo");
        assert_eq!(repo_name_from_url("git@host:proj"), "proj");
        assert_eq!(repo_name_from_url("https://example.org/x/y/"), "y");
    }
}
