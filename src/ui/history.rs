use eframe::egui::{
    self, Align, CursorIcon, HighlightState, Key, Layout, Margin, Modifiers, Rect, RichText, Sense,
    Stroke, Ui, epaint::CubicBezierShape, pos2, vec2,
};
use egui_extras::{Column, TableBuilder};
use rust_i18n::t;

use crate::app::{Action, RepoTab};
use crate::git::{CommitInfo, Op, RefKind, ResetMode, Snapshot};
use crate::graph::{GraphRow, Pos};
use crate::ui::{Dialog, diff, tags, widgets};

const ROW_H: f32 = 22.0;
const LANE_W: f32 = 14.0;
const MAX_GRAPH_LANES: usize = 16;
/// Height always left to the commit table above the details.
const MIN_TABLE_H: f32 = 120.0;
const MIN_DETAILS_H: f32 = 120.0;
const MIN_FILES_W: f32 = 200.0;
const MIN_DESCRIPTION_W: f32 = 160.0;
const MIN_COLUMN_W: f32 = 40.0;
const CELL_MARGIN: i8 = 4;
/// Widths of the date, author and commit columns. The description takes the remaining space.
type ColumnWidths = [f32; 3];
const DEFAULT_WIDTHS: ColumnWidths = [115.0, 120.0, 72.0];

pub fn show(ui: &mut Ui, tab: &mut RepoTab, actions: &mut Vec<Action>) {
    if tab.selected_commit.is_some() {
        egui::Panel::bottom("commit-details")
            .resizable(true)
            .default_size(ui.available_height() * 0.45)
            .min_size(MIN_DETAILS_H)
            .max_size((ui.available_height() - MIN_TABLE_H).max(MIN_DETAILS_H))
            .show(ui, |ui| {
                widgets::panel_contents(ui, |ui| details(ui, tab, actions));
            });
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
        ui.centered_and_justified(|ui| ui.weak(t!("history.no_commits")));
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

    let widths_id = ui.scope_id().with("history-columns");
    let widths: ColumnWidths = ui
        .data_mut(|d| d.get_persisted(widths_id))
        .unwrap_or(DEFAULT_WIDTHS);

    let mut builder = TableBuilder::new(ui)
        .id_salt("history")
        .striped(true)
        // The default, 200, makes a short table overflow on the details.
        .min_scrolled_height(0.0)
        .sense(Sense::click())
        .cell_margin(Margin::symmetric(CELL_MARGIN, 0))
        .cell_layout(Layout::left_to_right(Align::Center))
        .column(Column::exact(graph_w))
        .column(Column::remainder().at_least(MIN_DESCRIPTION_W).clip(true));
    for w in widths {
        builder = builder.column(Column::exact(w));
    }
    if tab.scroll_to_commit {
        if let Some(i) = selected {
            builder = builder.scroll_to_row(i, None);
        }
        tab.scroll_to_commit = false;
    }
    let mut header = Vec::with_capacity(5);
    let body = builder
        .header(20.0, |mut h| {
            let titles = [
                String::new(),
                t!("history.description").into_owned(),
                t!("history.date").into_owned(),
                t!("history.author").into_owned(),
                t!("history.commit").into_owned(),
            ];
            for title in titles {
                h.col(|ui| {
                    // The response of a cell has its rectangle of the previous frame.
                    header.push(ui.max_rect());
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
                        let badge = widgets::ref_badge(ui, r);
                        // Tags have their own menu, on top of the commit's one.
                        if r.kind == RefKind::Tag {
                            let badge = badge.interact(Sense::click());
                            if badge.clicked() {
                                actions.push(Action::SelectCommit(c.id));
                            }
                            badge.context_menu(|ui| {
                                tags::tag_menu(ui, &tab.snap, &r.name, actions);
                            });
                        }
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
                r.context_menu(|ui| commit_menu(ui, &tab.snap, c, &head, actions));
            });
        });
    let bottom = body.inner_rect.bottom();
    if let Some(widths) = column_handles(ui, &header, bottom, widths) {
        ui.data_mut(|d| d.insert_persisted(widths_id, widths));
    }
}

/// Draws the lines between the columns, and returns the new widths when one is dragged.
/// `header`: inside of the header cells, without their margins.
///
/// The handles of `egui_extras` only suit a table whose columns keep their width: with them, the
/// description would not follow the width of the window.
fn column_handles(
    ui: &Ui,
    header: &[Rect],
    bottom: f32,
    widths: ColumnWidths,
) -> Option<ColumnWidths> {
    let mut new_widths = None;
    let idle = ui.visuals().table_resize_stroke();
    for (i, cell) in header.iter().enumerate().skip(1) {
        let x = cell.left() - f32::from(CELL_MARGIN);
        let line = Rect::from_x_y_ranges(x..=x, cell.top()..=bottom);
        // The graph is as wide as its lanes: nothing to resize on its right.
        let Some(column) = i.checked_sub(2) else {
            ui.painter().vline(x, line.y_range(), idle);
            continue;
        };
        let id = ui.scope_id().with(("history-column", column));
        let grab = line.expand2(vec2(ui.style().interaction.resize_grab_radius_side, 0.0));
        let r = ui
            .interact(grab, id, Sense::click_and_drag())
            .on_hover_and_drag_cursor(CursorIcon::ResizeColumn);
        if r.double_clicked() {
            new_widths = Some(DEFAULT_WIDTHS);
        } else if r.dragged()
            && let Some(pointer) = r.interact_pointer_pos()
        {
            let description = header[1].width();
            new_widths = Some(move_column_edge(widths, description, column, pointer.x - x));
        }
        let state = HighlightState::new(r.hovered(), r.is_pointer_button_down_on());
        let stroke = ui.resize_line_stroke(id, state, idle);
        ui.painter().vline(x, line.y_range(), stroke);
    }
    new_widths
}

/// Moves the left edge of a column by `dx`: only the two columns around it change.
fn move_column_edge(
    mut widths: ColumnWidths,
    description: f32,
    column: usize,
    dx: f32,
) -> ColumnWidths {
    let room_left = match column {
        0 => description - MIN_DESCRIPTION_W,
        _ => widths[column - 1] - MIN_COLUMN_W,
    };
    let room_right = widths[column] - MIN_COLUMN_W;
    let dx = dx.clamp(-room_left.max(0.0), room_right.max(0.0));
    if column > 0 {
        widths[column - 1] += dx;
    }
    widths[column] -= dx;
    widths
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

fn commit_menu(
    ui: &mut Ui,
    snap: &Snapshot,
    c: &CommitInfo,
    head: &str,
    actions: &mut Vec<Action>,
) {
    let id = c.id.to_string();
    let short = c.short_id();
    if ui.button(t!("history.checkout_detached")).clicked() {
        actions.push(Action::Git(Op::CheckoutCommit(id.clone())));
    }
    if ui.button(t!("history.new_branch")).clicked() {
        actions.push(Action::Dialog(Dialog::new_branch(snap, Some(id.clone()))));
    }
    if ui.button(t!("history.new_tag")).clicked() {
        actions.push(Action::NewTag(id.clone()));
    }
    ui.separator();
    if ui.button(t!("history.merge_into", head = head)).clicked() {
        actions.push(Action::Git(Op::Merge(id.clone())));
    }
    if ui.button(t!("history.rebase_onto", head = head)).clicked() {
        actions.push(Action::Dialog(Dialog::confirm(
            &t!("confirm.rebase_title"),
            &t!("confirm.rebase_text", current = head, target = short),
            Op::Rebase(id.clone()),
        )));
    }
    if ui.button(t!("common.cherry_pick")).clicked() {
        actions.push(Action::Git(Op::CherryPick(id.clone())));
    }
    if ui.button(t!("history.revert")).clicked() {
        actions.push(Action::Git(Op::Revert(id.clone())));
    }
    ui.menu_button(t!("history.reset", head = head), |ui| {
        let entries = [
            (ResetMode::Soft, t!("history.reset_soft")),
            (ResetMode::Mixed, t!("history.reset_mixed")),
            (ResetMode::Hard, t!("history.reset_hard")),
        ];
        for (mode, label) in entries {
            if ui.button(label).clicked() {
                let op = Op::Reset {
                    target: id.clone(),
                    mode,
                };
                actions.push(if mode == ResetMode::Hard {
                    Action::Dialog(Dialog::confirm(
                        &t!("confirm.reset_hard_title"),
                        &t!("confirm.reset_hard_text", head = head, commit = short),
                        op,
                    ))
                } else {
                    Action::Git(op)
                });
            }
        }
    });
    ui.separator();
    if ui.button(t!("history.copy_sha")).clicked() {
        ui.ctx().copy_text(id.clone());
    }
    if ui.button(t!("history.copy_message")).clicked() {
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
        .min_size(MIN_FILES_W)
        .max_size((ui.available_width() - diff::MIN_WIDTH).max(MIN_FILES_W))
        .show(ui, |ui| {
            widgets::panel_contents(ui, |ui| {
                egui::ScrollArea::vertical()
                    .id_salt("commit-meta")
                    .max_height(ui.available_height() * 0.45)
                    .auto_shrink([false, true])
                    .show(ui, |ui| {
                        egui::Grid::new("commit-meta-grid")
                            .num_columns(2)
                            .spacing([8.0, 2.0])
                            .show(ui, |ui| {
                                ui.weak(t!("history.commit"));
                                let id = RichText::new(c.id.to_string()).monospace();
                                ui.add(egui::Label::new(id).truncate());
                                ui.end_row();
                                ui.weak(t!("history.author"));
                                let author = format!("{} <{}>", c.author, c.email);
                                ui.add(egui::Label::new(author).truncate());
                                ui.end_row();
                                ui.weak(t!("history.date"));
                                ui.label(widgets::format_time(c.time));
                                ui.end_row();
                                if !c.parents.is_empty() {
                                    ui.weak(t!("history.parents"));
                                    ui.horizontal(|ui| {
                                        for p in &c.parents {
                                            if ui
                                                .link(
                                                    RichText::new(&p.to_string()[..8]).monospace(),
                                                )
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
                                    if ui.button(t!("common.copy_path")).clicked() {
                                        ui.ctx().copy_text(f.path.clone());
                                    }
                                });
                            });
                        }
                    });
            });
        });
    let file = tab
        .selected_commit_file
        .and_then(|i| tab.commit_files.get(i));
    diff::show(
        ui,
        file.map(|(f, _)| f.path.as_str()),
        file.map(|(_, d)| d),
        None,
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn column_edge_resizes_its_two_neighbors() {
        let w = [100.0, 100.0, 100.0];
        // The description takes or gives the difference.
        assert_eq!(move_column_edge(w, 500.0, 0, -30.0), [130.0, 100.0, 100.0]);
        assert_eq!(move_column_edge(w, 500.0, 1, 30.0), [130.0, 70.0, 100.0]);
        assert_eq!(move_column_edge(w, 500.0, 2, -30.0), [100.0, 70.0, 130.0]);
    }

    #[test]
    fn column_edge_stops_at_the_minimum_widths() {
        let w = [100.0, 100.0, 100.0];
        assert_eq!(move_column_edge(w, 200.0, 0, -900.0), [140.0, 100.0, 100.0]);
        assert_eq!(move_column_edge(w, 500.0, 1, 900.0), [160.0, 40.0, 100.0]);
        assert_eq!(move_column_edge(w, 500.0, 2, -900.0), [100.0, 40.0, 160.0]);
        // Already too narrow: nothing moves.
        assert_eq!(move_column_edge(w, 100.0, 0, -10.0), w);
    }
}
