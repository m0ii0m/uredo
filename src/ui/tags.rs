//! Tag menus, shared by the sidebar and the history.

use eframe::egui::{Button, Ui};
use rust_i18n::t;

use super::push::default_remote;
use crate::app::Action;
use crate::git::{Op, PushSpec, Snapshot};
use crate::ui::Dialog;

/// Context menu of a tag.
pub fn tag_menu(ui: &mut Ui, snap: &Snapshot, name: &str, actions: &mut Vec<Action>) {
    if ui.button(t!("common.checkout")).clicked() {
        actions.push(Action::Git(Op::CheckoutCommit(name.to_owned())));
    }
    let remote = remote_item(ui, &snap.remotes, true, &t!("tags.push"), |remote| {
        t!("tags.push_to", remote = remote).into_owned()
    });
    if let Some(remote) = remote {
        actions.push(Action::Git(Op::PushTag {
            remote,
            name: name.to_owned(),
        }));
    }
    ui.separator();
    if ui.button(t!("tags.delete")).clicked() {
        actions.push(Action::Dialog(Dialog::delete_tag(name, &snap.remotes)));
    }
}

/// Context menu of the TAGS section.
pub fn section_menu(ui: &mut Ui, snap: &Snapshot, actions: &mut Vec<Action>) {
    let new_tag = ui.add_enabled(snap.head_oid.is_some(), Button::new(t!("tags.new")));
    if new_tag.clicked()
        && let Some(head) = snap.head_oid
    {
        actions.push(Action::NewTag(head.to_string()));
    }
    let any = !snap.tags.is_empty();
    let remote = remote_item(ui, &snap.remotes, any, &t!("tags.push_all"), |remote| {
        t!("tags.push_all_to", remote = remote).into_owned()
    });
    if let Some(remote) = remote {
        actions.push(Action::Git(Op::Push(PushSpec {
            remote,
            branches: Vec::new(),
            tags: true,
            force: false,
        })));
    }
}

/// Menu item acting on a remote: a button when there is only one, else a
/// submenu with the default remote first. Returns the remote clicked.
fn remote_item(
    ui: &mut Ui,
    remotes: &[String],
    enabled: bool,
    label: &str,
    label_to: impl Fn(&str) -> String,
) -> Option<String> {
    let default = default_remote(remotes, None);
    match (default, remotes.len()) {
        (Some(default), 2..) if enabled => {
            let mut picked = None;
            ui.menu_button(label, |ui| {
                let others = remotes.iter().filter(|r| **r != default);
                for remote in std::iter::once(&default).chain(others) {
                    if ui.button(remote.as_str()).clicked() {
                        picked = Some(remote.clone());
                    }
                }
            });
            picked
        }
        (Some(default), 1) => ui
            .add_enabled(enabled, Button::new(label_to(&default)))
            .clicked()
            .then_some(default),
        _ => {
            ui.add_enabled(false, Button::new(label));
            None
        }
    }
}
