use std::path::PathBuf;

use eframe::egui::{self, RichText, Ui};
use rust_i18n::t;

use crate::app::Action;
use crate::picker::Pick;
use crate::ui::Dialog;

pub fn show(ui: &mut Ui, recent: &[PathBuf], actions: &mut Vec<Action>) {
    ui.vertical_centered(|ui| {
        ui.add_space(ui.available_height() * 0.15);
        ui.heading(RichText::new("uredo").size(40.0).strong());
        ui.weak(t!("common.version", version = env!("CARGO_PKG_VERSION")));
        ui.add_space(4.0);
        ui.label(t!("common.tagline"));
        ui.add_space(24.0);
        ui.horizontal(|ui| {
            // Center the three buttons.
            let w = 3.0 * 170.0 + 2.0 * ui.spacing().item_spacing.x;
            ui.add_space(((ui.available_width() - w) / 2.0).max(0.0));
            let size = egui::vec2(170.0, 36.0);
            if ui
                .add(egui::Button::new(format!("📂 {}", t!("common.open_repo"))).min_size(size))
                .clicked()
            {
                actions.push(Action::Pick(Pick::OpenRepo));
            }
            if ui
                .add(egui::Button::new(format!("⬇ {}", t!("welcome.clone"))).min_size(size))
                .clicked()
            {
                actions.push(Action::Dialog(Dialog::clone_repo()));
            }
            if ui
                .add(egui::Button::new(format!("✨ {}", t!("common.create_repo"))).min_size(size))
                .clicked()
            {
                actions.push(Action::Pick(Pick::InitRepo));
            }
        });
        if !recent.is_empty() {
            ui.add_space(32.0);
            ui.strong(t!("welcome.recent"));
            ui.add_space(8.0);
            for p in recent {
                let name = p
                    .file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_default();
                let r = ui
                    .link(RichText::new(name).size(15.0))
                    .on_hover_text(p.display().to_string());
                if r.clicked() {
                    actions.push(Action::OpenRepo(p.clone()));
                }
                ui.weak(p.display().to_string());
                ui.add_space(4.0);
            }
        }
    });
}
