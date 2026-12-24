use eframe::egui::{self, Align, Button, Layout, RichText, Ui, containers::menu::MenuButton};
use rust_i18n::t;

use crate::app::{Action, RepoTab, View};
use crate::git::Op;
use crate::ui::push::{self, PushDialog};
use crate::ui::{Dialog, flow};

fn big_button(icon: &str, label: &str) -> Button<'static> {
    let text = RichText::new(format!("{icon}\n{label}"));
    Button::new(text).min_size(egui::vec2(64.0, 42.0))
}

fn big(ui: &mut Ui, icon: &str, label: &str, enabled: bool) -> egui::Response {
    ui.add_enabled(enabled, big_button(icon, label))
}

pub fn show(ui: &mut Ui, tab: &RepoTab, busy: bool, actions: &mut Vec<Action>) {
    let has_remote = !tab.snap.remotes.is_empty();
    let branch = tab.current_branch();
    let (ahead, behind) = branch.map_or((0, 0), |b| (b.ahead, b.behind));
    let badge = |n: usize| {
        if n > 0 {
            format!(" ({n})")
        } else {
            String::new()
        }
    };

    ui.horizontal(|ui| {
        ui.add_space(4.0);
        let n = tab.snap.status.staged.len() + tab.snap.status.unstaged.len();
        if big(
            ui,
            "✔",
            &format!("{}{}", t!("common.commit"), badge(n)),
            true,
        )
        .clicked()
        {
            actions.push(Action::SelectView(View::Status));
        }
        if big(
            ui,
            "⬇",
            &format!("{}{}", t!("common.pull"), badge(behind)),
            has_remote && !busy,
        )
        .on_hover_text(t!("toolbar.pull_hint"))
        .clicked()
        {
            actions.push(Action::Git(Op::Pull));
        }
        let push = big(
            ui,
            "⬆",
            &format!("{}{}", t!("common.push"), badge(ahead)),
            has_remote && !busy && !tab.snap.local_branches.is_empty(),
        )
        .on_hover_text(t!("toolbar.push_hint"));
        if push.clicked() {
            actions.push(Action::Dialog(Dialog::Push(PushDialog::new(
                &tab.snap,
                tab.snap.head.as_deref(),
            ))));
        }
        push.context_menu(|ui| {
            let spec = push::current_branch_spec(&tab.snap, true);
            if ui
                .add_enabled(spec.is_some(), Button::new(t!("toolbar.force_push")))
                .clicked()
                && let Some(spec) = spec
            {
                actions.push(Action::Dialog(Dialog::confirm(
                    &t!("confirm.force_push_title"),
                    &t!("confirm.force_push_text", what = spec.summary()),
                    Op::Push(spec),
                )));
            }
        });
        if big(ui, "⟲", &t!("common.fetch"), has_remote && !busy)
            .on_hover_text(t!("toolbar.fetch_hint"))
            .clicked()
        {
            actions.push(Action::Git(Op::Fetch));
        }
        ui.separator();
        if big(ui, "⎇", &t!("toolbar.branch"), true).clicked() {
            actions.push(Action::Dialog(Dialog::new_branch(&tab.snap, None)));
        }
        MenuButton::from_button(big_button("⚑", &t!("toolbar.flow")))
            .ui(ui, |ui| flow::menu(ui, tab, actions))
            .0
            .on_hover_text(t!("toolbar.flow_hint"));
        if big(ui, "📥", &t!("common.stash"), !tab.snap.status.is_clean()).clicked() {
            actions.push(Action::Dialog(Dialog::Stash {
                message: String::new(),
                include_untracked: true,
            }));
        }

        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            ui.add_space(4.0);
            if big(ui, "⟳", &t!("toolbar.refresh"), true)
                .on_hover_text("F5")
                .clicked()
            {
                actions.push(Action::Refresh);
            }
            ui.vertical(|ui| {
                ui.strong(tab.repo.name());
                ui.weak(tab.repo.workdir().display().to_string());
            });
        });
    });
}
