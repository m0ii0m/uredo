use std::path::{Path, PathBuf};

use eframe::egui::{self, Align, Key, Layout, RichText, Ui};
use rust_i18n::t;

use super::push::{self, PushDialog, default_remote};
use crate::app::Action;
use crate::git::{BranchInfo, Op, Repo};
use crate::picker::Pick;
use crate::ssh;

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
        /// `(remote, branch)` that can be deleted too.
        upstream: Option<(String, String)>,
        delete_upstream: bool,
        /// Deleting both branches loses no commit of theirs.
        merged: bool,
    },
    CreateTag {
        at: String,
        name: String,
        message: String,
        push: RemoteChoice,
    },
    DeleteTag {
        name: String,
        on_remote: RemoteChoice,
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
    Push(PushDialog),
    Confirm {
        title: String,
        text: String,
        op: Op,
    },
    Error {
        title: String,
        text: String,
    },
    Settings {
        /// Private SSH key, as typed.
        key: String,
        /// New passphrase to save in the keyring; empty keeps the saved one.
        passphrase: String,
        /// Key whose passphrase is in the keyring, as given to ssh.
        saved_key: Option<String>,
        /// A repository is open: its remote can be contacted.
        can_test: bool,
        testing: bool,
        /// Outcome of the connection test: (success, text).
        test_result: Option<(bool, String)>,
    },
    About,
}

/// A checkbox extending an operation to a remote, with the choice of the
/// remote when there are several.
pub struct RemoteChoice {
    checked: bool,
    remotes: Vec<String>,
    remote: Option<String>,
}

impl RemoteChoice {
    fn new(remotes: &[String], checked: bool) -> Self {
        Self {
            checked,
            remotes: remotes.to_vec(),
            remote: default_remote(remotes, None),
        }
    }

    /// Draws nothing when the repository has no remote.
    fn show(&mut self, ui: &mut Ui, label: impl Fn(&str) -> String) {
        let Some(remote) = &mut self.remote else {
            return;
        };
        ui.horizontal(|ui| {
            ui.checkbox(&mut self.checked, label(remote));
            if self.remotes.len() > 1 {
                egui::ComboBox::from_id_salt("remote-choice")
                    .selected_text(remote.as_str())
                    .show_ui(ui, |ui| {
                        for r in &self.remotes {
                            ui.selectable_value(remote, r.clone(), r.as_str());
                        }
                    });
            }
        });
    }

    /// The remote, if the box is checked.
    fn chosen(&self) -> Option<String> {
        self.remote.clone().filter(|_| self.checked)
    }
}

impl Dialog {
    /// `merged`: see [`Repo::merged_into_head`].
    pub fn delete_branch(branch: &BranchInfo, merged: bool) -> Self {
        Dialog::DeleteBranch {
            name: branch.name.clone(),
            force: false,
            // Without a remote-tracking branch, it is already gone.
            upstream: branch
                .upstream_ref
                .clone()
                .filter(|_| branch.upstream.is_some()),
            delete_upstream: false,
            merged,
        }
    }

    pub fn create_tag(at: String, remotes: &[String], push: bool) -> Self {
        Dialog::CreateTag {
            at,
            name: String::new(),
            message: String::new(),
            push: RemoteChoice::new(remotes, push),
        }
    }

    pub fn delete_tag(name: &str, remotes: &[String]) -> Self {
        Dialog::DeleteTag {
            name: name.to_owned(),
            on_remote: RemoteChoice::new(remotes, false),
        }
    }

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

    pub fn settings(ssh_key: Option<&Path>, can_test: bool) -> Self {
        let key = ssh_key
            .map(|k| k.to_string_lossy().into_owned())
            .unwrap_or_default();
        let saved_key =
            (!key.is_empty() && ssh::saved_passphrase(&key).is_some()).then(|| key.clone());
        Dialog::Settings {
            key,
            passphrase: String::new(),
            saved_key,
            can_test,
            testing: false,
            test_result: None,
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
pub(super) enum Choice {
    None,
    Ok,
    Cancel,
}

/// `enter_submits` must be false while the user types in a multi-line field.
pub(super) fn buttons(
    ui: &mut Ui,
    ok_label: &str,
    ok_enabled: bool,
    enter_submits: bool,
) -> Choice {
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
        if ui.button(t!("common.cancel")).clicked() {
            choice = Choice::Cancel;
        }
    });
    if ok_enabled && enter_submits && ui.input(|i| i.key_pressed(Key::Enter)) {
        choice = Choice::Ok;
    }
    choice
}

pub(super) fn valid_ref_name(name: &str) -> bool {
    !name.is_empty() && git2::Reference::is_valid_name(&format!("refs/heads/{name}"))
}

/// Draws the dialog. `repo` is the repository of the current tab, if any.
/// Returns `false` once it must be closed.
pub fn show(
    ctx: &egui::Context,
    dialog: &mut Dialog,
    repo: Option<&Repo>,
    actions: &mut Vec<Action>,
) -> bool {
    let mut open = true;
    let modal = egui::Modal::new(egui::Id::unique("uredo-dialog")).show(ctx, |ui| {
        ui.set_width(if matches!(dialog, Dialog::Push(_)) {
            680.0
        } else {
            420.0
        });
        let choice = match dialog {
            Dialog::CreateBranch { at, name, checkout } => {
                ui.heading(t!("dialog.new_branch"));
                ui.add_space(6.0);
                if let Some(at) = at {
                    ui.label(t!("dialog.from", start = &at[..at.len().min(40)]));
                } else {
                    ui.label(t!("dialog.from_head"));
                }
                ui.add(
                    egui::TextEdit::singleline(name)
                        .hint_text(t!("dialog.branch_hint"))
                        .desired_width(f32::INFINITY),
                )
                .autofocus();
                ui.checkbox(checkout, t!("dialog.switch_to_branch"));
                let ok = buttons(ui, &t!("common.create"), valid_ref_name(name.trim()), true);
                if ok == Choice::Ok {
                    actions.push(Action::Git(Op::CreateBranch {
                        name: name.trim().to_owned(),
                        at: at.clone(),
                        checkout: *checkout,
                    }));
                }
                ok
            }
            Dialog::DeleteBranch {
                name,
                force,
                upstream,
                delete_upstream,
                merged,
            } => {
                ui.heading(t!("dialog.delete_branch"));
                ui.add_space(6.0);
                ui.label(t!("dialog.delete_branch_text", name = name));
                ui.checkbox(force, t!("dialog.force_delete"));
                if let Some((remote, branch)) = upstream {
                    let name = format!("{remote}/{branch}");
                    ui.checkbox(delete_upstream, t!("dialog.also_delete", name = name));
                }
                // `git branch -d` accepts a branch merged into its upstream
                // only: deleting the upstream as well would lose its commits.
                let unsafe_delete = *delete_upstream && !*merged;
                if unsafe_delete {
                    ui.colored_label(
                        ui.visuals().warn_fg_color,
                        t!("dialog.delete_both_unmerged"),
                    );
                }
                let allowed = !unsafe_delete || *force;
                let ok = buttons(ui, &t!("common.delete"), allowed, false);
                if ok == Choice::Ok {
                    actions.push(Action::Git(Op::DeleteBranch {
                        name: name.clone(),
                        force: *force,
                        upstream: upstream.clone().filter(|_| *delete_upstream),
                    }));
                }
                ok
            }
            Dialog::DeleteTag { name, on_remote } => {
                ui.heading(t!("dialog.delete_tag"));
                ui.add_space(6.0);
                ui.label(t!("dialog.delete_tag_text", name = name));
                on_remote.show(ui, |remote| {
                    t!("dialog.also_delete_on", remote = remote).into_owned()
                });
                let ok = buttons(ui, &t!("common.delete"), true, false);
                if ok == Choice::Ok {
                    actions.push(Action::Git(Op::DeleteTag {
                        name: name.clone(),
                        remote: on_remote.chosen(),
                    }));
                }
                ok
            }
            Dialog::CreateTag {
                at,
                name,
                message,
                push,
            } => {
                ui.heading(t!("dialog.new_tag"));
                ui.add_space(6.0);
                ui.label(t!("dialog.tag_at", commit = &at[..at.len().min(10)]));
                ui.add(
                    egui::TextEdit::singleline(name)
                        .hint_text("v1.0.0")
                        .desired_width(f32::INFINITY),
                )
                .autofocus();
                let typing_message = ui
                    .add(
                        egui::TextEdit::multiline(message)
                            .hint_text(t!("dialog.tag_message_hint"))
                            .desired_rows(3)
                            .desired_width(f32::INFINITY),
                    )
                    .has_focus();
                push.show(ui, |remote| {
                    t!("dialog.push_tag", remote = remote).into_owned()
                });
                let valid = !name.trim().is_empty()
                    && git2::Reference::is_valid_name(&format!("refs/tags/{}", name.trim()));
                let ok = buttons(ui, &t!("common.create"), valid, !typing_message);
                if ok == Choice::Ok {
                    let m = message.trim();
                    actions.push(Action::Git(Op::CreateTag {
                        name: name.trim().to_owned(),
                        at: at.clone(),
                        message: (!m.is_empty()).then(|| m.to_owned()),
                        push: push.chosen(),
                    }));
                }
                ok
            }
            Dialog::Stash {
                message,
                include_untracked,
            } => {
                ui.heading(t!("dialog.stash_title"));
                ui.add_space(6.0);
                ui.add(
                    egui::TextEdit::singleline(message)
                        .hint_text(t!("dialog.stash_hint"))
                        .desired_width(f32::INFINITY),
                )
                .autofocus();
                ui.checkbox(include_untracked, t!("dialog.include_untracked"));
                let ok = buttons(ui, &t!("common.stash"), true, true);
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
                ui.heading(t!("dialog.clone_title"));
                ui.add_space(6.0);
                ui.label(t!("dialog.source_url"));
                let r = ui.add(
                    egui::TextEdit::singleline(url)
                        .hint_text(t!("dialog.url_hint"))
                        .desired_width(f32::INFINITY),
                );
                if r.changed() && !*name_edited {
                    *name = repo_name_from_url(url);
                }
                ui.label(t!("dialog.parent_folder"));
                ui.horizontal(|ui| {
                    ui.add(egui::TextEdit::singleline(parent).desired_width(320.0));
                    if ui.button("…").clicked() {
                        actions.push(Action::Pick(Pick::CloneParent));
                    }
                });
                ui.label(t!("dialog.folder_name"));
                if ui
                    .add(egui::TextEdit::singleline(name).desired_width(f32::INFINITY))
                    .changed()
                {
                    *name_edited = true;
                }
                let dest = PathBuf::from(parent.trim()).join(name.trim());
                let valid = !url.trim().is_empty() && !name.trim().is_empty() && !dest.exists();
                if dest.exists() && !name.trim().is_empty() {
                    ui.colored_label(ui.visuals().error_fg_color, t!("dialog.folder_exists"));
                }
                let ok = buttons(ui, &t!("dialog.clone"), valid, true);
                if ok == Choice::Ok {
                    actions.push(Action::Git(Op::Clone {
                        url: url.trim().to_owned(),
                        dest,
                    }));
                }
                ok
            }
            Dialog::Push(d) => push::show(ui, d, repo, actions),
            Dialog::Confirm { title, text, op } => {
                ui.heading(title.as_str());
                ui.add_space(6.0);
                ui.label(text.as_str());
                let ok = buttons(ui, &t!("common.confirm"), true, false);
                if ok == Choice::Ok {
                    actions.push(Action::Git(op.clone()));
                }
                ok
            }
            Dialog::Settings {
                key,
                passphrase,
                saved_key,
                can_test,
                testing,
                test_result,
            } => settings(
                ui,
                key,
                passphrase,
                saved_key,
                *can_test,
                testing,
                test_result,
                actions,
            ),
            Dialog::About => {
                ui.vertical_centered(|ui| {
                    ui.heading(RichText::new("uredo").strong());
                    ui.label(t!("common.version", version = env!("CARGO_PKG_VERSION")));
                    ui.add_space(6.0);
                    ui.label(t!("common.tagline"));
                    ui.label(t!("dialog.license"));
                    ui.hyperlink(env!("CARGO_PKG_REPOSITORY"));
                });
                ui.add_space(8.0);
                let mut c = Choice::None;
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if ui.button(t!("common.close")).clicked() {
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
                    if ui.button(t!("common.close")).clicked() {
                        c = Choice::Cancel;
                    }
                    if ui.button(t!("common.copy")).clicked() {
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

/// The private key typed in the settings, `~` expanded; `None` if empty.
fn settings_key(key: &str) -> Option<PathBuf> {
    let key = key.trim();
    (!key.is_empty()).then(|| ssh::expand_home(key))
}

#[allow(clippy::too_many_arguments)]
fn settings(
    ui: &mut Ui,
    key: &mut String,
    passphrase: &mut String,
    saved_key: &mut Option<String>,
    can_test: bool,
    testing: &mut bool,
    test_result: &mut Option<(bool, String)>,
    actions: &mut Vec<Action>,
) -> Choice {
    ui.heading(t!("settings.title"));
    ui.add_space(6.0);
    ui.strong(t!("settings.ssh"));
    ui.separator();

    ui.label(t!("settings.private_key"));
    ui.horizontal(|ui| {
        ui.add(
            egui::TextEdit::singleline(key)
                .hint_text("~/.ssh/id_ed25519")
                .desired_width(ui.available_width() - 30.0),
        );
        if ui.button("…").clicked() {
            actions.push(Action::Pick(Pick::SshKey));
        }
    });
    ui.weak(t!("settings.private_key_help"));

    let key_path = settings_key(key);
    let key_str = key_path.as_ref().map(|p| p.to_string_lossy().into_owned());
    let saved = key_str.is_some() && *saved_key == key_str;
    ui.add_space(6.0);
    ui.label(t!("settings.passphrase"));
    let hint = if saved {
        t!("settings.passphrase_saved")
    } else {
        t!("settings.passphrase_hint")
    };
    ui.add_enabled(
        key_path.is_some(),
        egui::TextEdit::singleline(passphrase)
            .password(true)
            .hint_text(hint)
            .desired_width(f32::INFINITY),
    );
    ui.weak(t!("settings.passphrase_help"));

    let save = |passphrase: &mut String, saved_key: &mut Option<String>| {
        let action = Action::SaveSettings {
            ssh_key: key_path.clone(),
            passphrase: (key_path.is_some() && !passphrase.is_empty()).then(|| passphrase.clone()),
        };
        if key_path.is_some() && !passphrase.is_empty() {
            *saved_key = key_str.clone();
            passphrase.clear();
        }
        action
    };

    ui.add_space(6.0);
    ui.horizontal(|ui| {
        if ui
            .add_enabled(saved, egui::Button::new(t!("settings.forget")))
            .clicked()
            && let Some(k) = saved_key.take()
        {
            actions.push(Action::ForgetPassphrase(k));
        }
        let test = ui
            .add_enabled(
                can_test && !*testing,
                egui::Button::new(t!("settings.test")),
            )
            .on_hover_text(t!("settings.test_hint"))
            .on_disabled_hover_text(t!("settings.test_unavailable"));
        if test.clicked() {
            actions.push(save(passphrase, saved_key));
            actions.push(Action::Git(Op::TestConnection));
            *testing = true;
            *test_result = None;
        }
        if *testing {
            ui.add(egui::Spinner::new());
        }
    });
    if let Some((ok, text)) = test_result {
        let color = if *ok {
            ui.visuals().text_color()
        } else {
            ui.visuals().error_fg_color
        };
        egui::ScrollArea::vertical()
            .max_height(120.0)
            .show(ui, |ui| {
                ui.add(
                    egui::Label::new(RichText::new(text.as_str()).monospace().color(color))
                        .selectable(true),
                );
            });
    }

    let choice = buttons(ui, &t!("common.save"), true, true);
    if choice == Choice::Ok {
        actions.push(save(passphrase, saved_key));
    }
    choice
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
