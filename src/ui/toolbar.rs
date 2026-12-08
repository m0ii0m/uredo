use eframe::egui::{self, Align, Button, Layout, RichText, Ui};

use crate::app::{Action, RepoTab, View};
use crate::git::Op;
use crate::ui::Dialog;

fn big(ui: &mut Ui, icon: &str, label: &str, enabled: bool) -> egui::Response {
    let text = RichText::new(format!("{icon}\n{label}"));
    ui.add_enabled(enabled, Button::new(text).min_size(egui::vec2(64.0, 42.0)))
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
        if big(ui, "✔", &format!("Commit{}", badge(n)), true).clicked() {
            actions.push(Action::SelectView(View::Status));
        }
        if big(
            ui,
            "⬇",
            &format!("Pull{}", badge(behind)),
            has_remote && !busy,
        )
        .on_hover_text("Récupérer et intégrer les modifications distantes")
        .clicked()
        {
            actions.push(Action::Git(Op::Pull));
        }
        let push = big(
            ui,
            "⬆",
            &format!("Push{}", badge(ahead)),
            has_remote && !busy && branch.is_some(),
        )
        .on_hover_text("Envoyer la branche courante");
        if push.clicked() {
            let set_upstream = branch.is_some_and(|b| b.upstream.is_none());
            actions.push(Action::Git(Op::Push {
                set_upstream,
                force: false,
            }));
        }
        push.context_menu(|ui| {
            if ui.button("Push forcé (--force-with-lease)…").clicked() {
                actions.push(Action::Dialog(Dialog::confirm(
                    "Push forcé",
                    "Réécrire la branche distante avec la branche locale ?\n\
                     Les commits distants absents en local seront perdus.",
                    Op::Push {
                        set_upstream: false,
                        force: true,
                    },
                )));
            }
        });
        if big(ui, "⟲", "Fetch", has_remote && !busy)
            .on_hover_text("Récupérer toutes les branches distantes")
            .clicked()
        {
            actions.push(Action::Git(Op::Fetch));
        }
        ui.separator();
        if big(ui, "⎇", "Branche", true).clicked() {
            actions.push(Action::Dialog(Dialog::create_branch(None)));
        }
        if big(ui, "📥", "Remiser", !tab.snap.status.is_clean()).clicked() {
            actions.push(Action::Dialog(Dialog::Stash {
                message: String::new(),
                include_untracked: true,
            }));
        }

        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            ui.add_space(4.0);
            if big(ui, "⟳", "Rafraîchir", true)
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
