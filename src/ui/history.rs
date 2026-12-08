use eframe::egui::{
    self, Align, Key, Layout, Margin, Modifiers, RichText, Sense, Stroke, Ui,
    epaint::CubicBezierShape, pos2, vec2,
};
use egui_extras::{Column, TableBuilder};

use crate::app::{Action, RepoTab};
use crate::git::{CommitInfo, Op, ResetMode};
use crate::graph::{GraphRow, Pos};
use crate::ui::{Dialog, diff, widgets};

const ROW_H: f32 = 22.0;
const LANE_W: f32 = 14.0;
const MAX_GRAPH_LANES: usize = 16;

pub fn show(ui: &mut Ui, tab: &mut RepoTab, actions: &mut Vec<Action>) {
    if tab.selected_commit.is_some() {
        egui::Panel::bottom("commit-details")
            .resizable(true)
            .default_size(ui.available_height() * 0.45)
            .min_size(120.0)
            .show(ui, |ui| details(ui, tab, actions));
    }
    keyboard_navigation(ui, tab, actions);
    table(ui, tab, actions);
}

fn keyboard_navigation(ui: &mut Ui, tab: &mut RepoTab, actions: &mut Vec<Action>) {
    if ui.ctx().egui_wants_keyboard_input() || tab.snap.commits.is_empty() {
        return;
    }
    let (up, down) = ui.input_mut(|i| {
        (
            i.consume_key(Modifiers::NONE, Key::ArrowUp),
            i.consume_key(Modifiers::NONE, Key::ArrowDown),
        )
    });
    if !(up || down) {
        return;
    }
    let commits = &tab.snap.commits;
    let current = tab
        .selected_commit
        .and_then(|id| commits.iter().position(|c| c.id == id));
    let next = match (current, up) {
        (None, _) => 0,
        (Some(i), true) => i.saturating_sub(1),
        (Some(i), false) => (i + 1).min(commits.len() - 1),
    };
    tab.scroll_to_commit = true;
    actions.push(Action::SelectCommit(commits[next].id));
}

fn table(ui: &mut Ui, tab: &mut RepoTab, actions: &mut Vec<Action>) {
    let commits = &tab.snap.commits;
    if commits.is_empty() {
        ui.centered_and_justified(|ui| ui.weak("Aucun commit pour l'instant"));
        return;
    }
    let lanes = tab
        .graph
        .iter()
        .map(|r| r.width)
        .max()
        .unwrap_or(1)
        .min(MAX_GRAPH_LANES);
    let graph_w = (lanes as f32 * LANE_W + 8.0).max(40.0);
    let selected = tab
        .selected_commit
        .and_then(|id| commits.iter().position(|c| c.id == id));
    let head = tab.snap.head.clone().unwrap_or_else(|| "HEAD".into());

    let mut builder = TableBuilder::new(ui)
        .id_salt("history")
        .striped(true)
        .resizable(true)
        .sense(Sense::click())
        .cell_margin(Margin::symmetric(4, 0))
        .cell_layout(Layout::left_to_right(Align::Center))
        .column(Column::exact(graph_w))
        .column(Column::remainder().at_least(160.0).clip(true))
        .column(Column::initial(115.0).clip(true))
        .column(Column::initial(120.0).clip(true))
        .column(Column::initial(72.0).clip(true));
    if tab.scroll_to_commit {
        if let Some(i) = selected {
            builder = builder.scroll_to_row(i, None);
        }
        tab.scroll_to_commit = false;
    }
    builder
        .header(20.0, |mut h| {
            for title in ["", "Description", "Date", "Auteur", "Commit"] {
                h.col(|ui| {
                    ui.strong(title);
                });
            }
        })
        .body(|body| {
            body.rows(ROW_H, commits.len(), |mut row| {
                let i = row.index();
                let c = &commits[i];
                row.set_selected(selected == Some(i));
                row.col(|ui| paint_graph(ui, &tab.graph[i], c, tab.snap.head_oid == Some(c.id)));
                row.col(|ui| {
                    for r in &c.refs {
                        widgets::ref_badge(ui, r);
                    }
                    ui.add(egui::Label::new(&c.summary).truncate().selectable(false));
                });
                row.col(|ui| {
                    ui.add(egui::Label::new(widgets::format_time(c.time)).selectable(false));
                });
                row.col(|ui| {
                    ui.add(egui::Label::new(&c.author).truncate().selectable(false))
                        .on_hover_text(&c.email);
                });
                row.col(|ui| {
                    ui.add(
                        egui::Label::new(RichText::new(c.short_id()).monospace()).selectable(false),
                    );
                });
                let r = row.response();
                if r.clicked() {
                    actions.push(Action::SelectCommit(c.id));
                }
                r.context_menu(|ui| commit_menu(ui, c, &head, actions));
            });
        });
}

fn paint_graph(ui: &mut Ui, row: &GraphRow, c: &CommitInfo, is_head: bool) {
    let rect = ui.max_rect();
    let painter = ui.painter();
    let x = |lane: usize| rect.left() + LANE_W * (lane as f32 + 0.5);
    let y = |p: Pos| match p {
        Pos::Top => rect.top(),
        Pos::Center => rect.center().y,
        Pos::Bottom => rect.bottom(),
    };
    for s in &row.segments {
        if s.from.0 >= MAX_GRAPH_LANES || s.to.0 >= MAX_GRAPH_LANES {
            continue;
        }
        let stroke = Stroke::new(2.0, widgets::lane_color(s.color));
        let a = pos2(x(s.from.0), y(s.from.1));
        let b = pos2(x(s.to.0), y(s.to.1));
        if a.x == b.x {
            painter.line_segment([a, b], stroke);
        } else {
            let mid = (a.y + b.y) / 2.0;
            painter.add(CubicBezierShape::from_points_stroke(
                [a, pos2(a.x, mid), pos2(b.x, mid), b],
                false,
                egui::Color32::TRANSPARENT,
                stroke,
            ));
        }
    }
    if row.lane < MAX_GRAPH_LANES {
        let center = pos2(x(row.lane), rect.center().y);
        let color = widgets::lane_color(row.lane);
        if is_head {
            painter.circle(
                center,
                5.0,
                ui.visuals().extreme_bg_color,
                Stroke::new(2.5, color),
            );
        } else if c.parents.len() > 1 {
            painter.circle(
                center,
                3.5,
                color,
                Stroke::new(1.5, ui.visuals().extreme_bg_color),
            );
        } else {
            painter.circle_filled(center, 4.5, color);
        }
    }
    // Reserve the cell so egui knows it is used.
    ui.allocate_exact_size(vec2(rect.width(), 0.0), Sense::hover());
}

fn commit_menu(ui: &mut Ui, c: &CommitInfo, head: &str, actions: &mut Vec<Action>) {
    let id = c.id.to_string();
    let short = c.short_id();
    if ui.button("Checkout de ce commit (HEAD détachée)").clicked() {
        actions.push(Action::Git(Op::CheckoutCommit(id.clone())));
    }
    if ui.button("Nouvelle branche ici…").clicked() {
        actions.push(Action::Dialog(Dialog::create_branch(Some(id.clone()))));
    }
    if ui.button("Nouveau tag ici…").clicked() {
        actions.push(Action::Dialog(Dialog::CreateTag {
            at: id.clone(),
            name: String::new(),
            message: String::new(),
        }));
    }
    ui.separator();
    if ui.button(format!("Fusionner dans {head}")).clicked() {
        actions.push(Action::Git(Op::Merge(id.clone())));
    }
    if ui
        .button(format!("Rebaser {head} sur ce commit…"))
        .clicked()
    {
        actions.push(Action::Dialog(Dialog::confirm(
            "Rebase",
            &format!("Rejouer les commits de {head} au-dessus de {short} ?"),
            Op::Rebase(id.clone()),
        )));
    }
    if ui.button("Cherry-pick").clicked() {
        actions.push(Action::Git(Op::CherryPick(id.clone())));
    }
    if ui.button("Inverser ce commit (revert)").clicked() {
        actions.push(Action::Git(Op::Revert(id.clone())));
    }
    ui.menu_button(format!("Réinitialiser {head} ici"), |ui| {
        let entries = [
            (ResetMode::Soft, "Soft — garder les modifications indexées"),
            (
                ResetMode::Mixed,
                "Mixed — garder les modifications non indexées",
            ),
            (ResetMode::Hard, "Hard — tout abandonner…"),
        ];
        for (mode, label) in entries {
            if ui.button(label).clicked() {
                let op = Op::Reset {
                    target: id.clone(),
                    mode,
                };
                actions.push(if mode == ResetMode::Hard {
                    Action::Dialog(Dialog::confirm(
                        "Reset hard",
                        &format!(
                            "Déplacer {head} sur {short} et ABANDONNER toutes les modifications \
                             locales non commitées ?"
                        ),
                        op,
                    ))
                } else {
                    Action::Git(op)
                });
            }
        }
    });
    ui.separator();
    if ui.button("Copier le SHA").clicked() {
        ui.ctx().copy_text(id.clone());
    }
    if ui.button("Copier le message").clicked() {
        ui.ctx().copy_text(c.message.clone());
    }
}

fn details(ui: &mut Ui, tab: &RepoTab, actions: &mut Vec<Action>) {
    let Some(c) = tab
        .selected_commit
        .and_then(|id| tab.snap.commits.iter().find(|c| c.id == id))
    else {
        return;
    };
    egui::Panel::left("commit-files")
        .resizable(true)
        .default_size((ui.available_width() * 0.35).clamp(200.0, 420.0))
        .min_size(200.0)
        .show(ui, |ui| {
            egui::ScrollArea::vertical()
                .id_salt("commit-meta")
                .max_height(ui.available_height() * 0.45)
                .auto_shrink([false, true])
                .show(ui, |ui| {
                    egui::Grid::new("commit-meta-grid")
                        .num_columns(2)
                        .spacing([8.0, 2.0])
                        .show(ui, |ui| {
                            ui.weak("Commit");
                            ui.add(egui::Label::new(
                                RichText::new(c.id.to_string()).monospace(),
                            ));
                            ui.end_row();
                            ui.weak("Auteur");
                            ui.label(format!("{} <{}>", c.author, c.email));
                            ui.end_row();
                            ui.weak("Date");
                            ui.label(widgets::format_time(c.time));
                            ui.end_row();
                            if !c.parents.is_empty() {
                                ui.weak("Parents");
                                ui.horizontal(|ui| {
                                    for p in &c.parents {
                                        if ui
                                            .link(RichText::new(&p.to_string()[..8]).monospace())
                                            .clicked()
                                        {
                                            actions.push(Action::SelectCommit(*p));
                                        }
                                    }
                                });
                                ui.end_row();
                            }
                        });
                    ui.add_space(4.0);
                    ui.add(egui::Label::new(c.message.trim_end()).wrap());
                });
            ui.separator();
            egui::ScrollArea::vertical()
                .id_salt("commit-files-list")
                .auto_shrink([false, false])
                .show(ui, |ui| {
                    for (i, (f, _)) in tab.commit_files.iter().enumerate() {
                        ui.horizontal(|ui| {
                            widgets::state_badge(ui, f.state);
                            let label = match &f.old_path {
                                Some(old) => format!("{old} → {}", f.path),
                                None => f.path.clone(),
                            };
                            let r = ui.add(
                                egui::Button::selectable(
                                    tab.selected_commit_file == Some(i),
                                    label,
                                )
                                .truncate(),
                            );
                            if r.clicked() {
                                actions.push(Action::SelectCommitFile(i));
                            }
                            r.context_menu(|ui| {
                                if ui.button("Copier le chemin").clicked() {
                                    ui.ctx().copy_text(f.path.clone());
                                }
                            });
                        });
                    }
                });
        });
    let file = tab
        .selected_commit_file
        .and_then(|i| tab.commit_files.get(i));
    diff::show(ui, file.map(|(f, _)| f.path.as_str()), file.map(|(_, d)| d));
}
